//! 托盘/headless 入口。

// 托盘程序不能带控制台窗口；debug 构建保留它，方便看 panic 输出。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::UI::Shell::{NIIF_INFO, NIIF_WARNING};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_OK, MessageBoxW, PostMessageW, WM_APP,
};

use cronlet::config::{self, RunnerConfig};
use cronlet::log::{self, Log, Value};
use cronlet::scheduler::{Notification, Scheduler};
use cronlet::tray::{Balloon, TrayState, UiMessage};
use cronlet::{autostart, paths, single_instance, tray, validate};

fn main() {
    let headless = std::env::args().any(|argument| argument.eq_ignore_ascii_case("--headless"))
        || !user_interactive();

    std::process::exit(run(headless));
}

/// 当前进程是不是挂在一个可见的窗口站上（计划任务、服务里没有交互桌面）。
fn user_interactive() -> bool {
    use windows_sys::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
    };

    // USEROBJECTFLAGS.dwFlags 的可见位，winuser.h 里的 WSF_VISIBLE
    const WSF_VISIBLE: u32 = 0x0001;

    unsafe {
        let station = GetProcessWindowStation();
        if station.is_null() {
            return true;
        }

        let mut flags: USEROBJECTFLAGS = std::mem::zeroed();
        let mut needed = 0u32;

        let ok = GetUserObjectInformationW(
            station,
            UOI_FLAGS as _,
            std::ptr::addr_of_mut!(flags).cast(),
            std::mem::size_of::<USEROBJECTFLAGS>() as u32,
            &mut needed,
        );

        // 取不到窗口站信息时按交互式处理：与 .NET 的 Environment.UserInteractive 一致
        ok == 0 || (flags.dwFlags & WSF_VISIBLE) != 0
    }
}

fn run(headless: bool) -> i32 {
    let base = paths::base_dir();
    let logs = paths::logs_dir(&base);

    let instance_lock = match single_instance::InstanceLock::acquire(&base.join("cronlet.lock")) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            // 已有实例在跑：不算启动失败，退出码保持 0。活动日志归持锁实例独占，
            // 拒绝启动的记录另写一个文件，不跟它争追加与轮转。
            log::record_standalone(
                &logs,
                "instance-exit",
                &[
                    ("reason", Value::Str("already-running")),
                    ("headless", Value::Bool(headless)),
                ],
            );
            return 0;
        }
        Err(error) => {
            log::record_standalone(&logs, "lock-error", &[("message", Value::Str(&error))]);
            return 1;
        }
    };

    let log = Arc::new(Log::new(logs));

    let config_path = config::config_path(&base);
    let runner_config: RunnerConfig =
        match config::load_or_create(&config_path).and_then(|config| {
            validate::validate(&config)?;
            Ok(config)
        }) {
            Ok(config) => config,
            Err(error) => {
                log.event("config-error", &[("message", Value::Str(&error))]);
                if !headless {
                    message_box("配置错误", &error);
                }
                return 2;
            }
        };

    // 注册表只是 config.autostart 的投影：程序换目录后，这里会把旧路径纠正过来
    if let Err(error) = autostart::sync(runner_config.autostart) {
        log.event("autostart-sync-failed", &[("message", Value::Str(&error))]);
    }

    let enabled = runner_config
        .tasks
        .iter()
        .filter(|task| task.enabled)
        .count();
    let scheduler: Arc<Scheduler> =
        Scheduler::new(runner_config.clone(), log.clone(), base.clone());
    scheduler.start();

    log.event(
        "start",
        &[
            ("headless", Value::Bool(headless)),
            ("tasks", Value::from(enabled as i64)),
        ],
    );

    if headless {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    let messages: Arc<Mutex<VecDeque<UiMessage>>> = Arc::new(Mutex::new(VecDeque::new()));
    let hwnd_cell = Arc::new(AtomicIsize::new(0));

    {
        let messages = messages.clone();
        let hwnd_cell = hwnd_cell.clone();

        scheduler.set_notification_sink(Arc::new(move |notification: Notification| {
            let message = if notification.timed_out {
                format!("{} 超时（exit={}）", notification.task, notification.exit)
            } else {
                format!("{} exit={}", notification.task, notification.exit)
            };
            let kind = if notification.exit == 0 {
                NIIF_INFO
            } else {
                NIIF_WARNING
            };

            messages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push_back(UiMessage::Balloon(Balloon {
                    title: "Cronlet".to_string(),
                    message,
                    kind,
                }));

            let hwnd = hwnd_cell.load(Ordering::SeqCst);
            if hwnd != 0 {
                unsafe {
                    PostMessageW(hwnd as _, WM_APP + 2, 0, 0);
                }
            }
        }));
    }

    let state = TrayState::new(
        log.clone(),
        scheduler.clone(),
        config_path,
        paths::scripts_dir(&base),
        paths::logs_dir(&base),
        env!("CARGO_PKG_VERSION").to_string(),
        runner_config.autostart,
        messages,
    );

    let code = tray::run(state, hwnd_cell);
    scheduler.stop();
    drop(instance_lock);
    code
}

fn message_box(title: &str, text: &str) {
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
