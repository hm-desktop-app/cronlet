//! 托盘外壳与原生菜单。
//!
//! 纯 Win32：一个隐藏窗口 + Shell_NotifyIcon + TrackPopupMenu。
//! 菜单在每次弹出前重建，因此"待触发"列表总是最新的。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;

use chrono::{DateTime, Local, Utc};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_ERROR, NIIF_INFO, NIIF_WARNING, NIM_ADD,
    NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

use crate::icon::{self, IconHandle};
use crate::log::{Log, Value};
use crate::scheduler::Scheduler;
use crate::{autostart, config, validate};

const WM_TRAY: u32 = WM_APP + 1;
/// 后台线程投递 UiMessage 后用它唤醒 UI 线程。
pub const WM_UI_MESSAGE: u32 = WM_APP + 2;
const TRAY_ICON_ID: u32 = 1;
const MENU_ID_BASE: usize = 1;

/// explorer.exe 重启后广播的消息 id，运行期由 RegisterWindowMessageW 决定。
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

pub struct Balloon {
    pub title: String,
    pub message: String,
    pub kind: u32,
}

/// 后台线程产出的、需要在 UI 线程生效的消息。
pub enum UiMessage {
    Balloon(Balloon),
    Autostart(bool),
}

#[derive(Clone)]
enum Action {
    RunNow(String),
    ToggleAutostart,
    OpenConfig,
    OpenScripts,
    OpenLogs,
    Reload,
    Exit,
}

pub struct TrayState {
    pub log: Arc<Log>,
    pub scheduler: Arc<Scheduler>,
    pub config_path: PathBuf,
    pub scripts_dir: PathBuf,
    pub logs_dir: PathBuf,
    pub version: String,
    pub autostart: bool,
    pub messages: Arc<Mutex<VecDeque<UiMessage>>>,
    pub hwnd: HWND,
    pub icon: IconHandle,
    projection: Arc<Projection>,
}

/// 配置文件与它的投影（菜单勾选、Run 键）的提交点。
///
/// 重载读到的只是配置文件的快照，它还要等运行中的任务结束（最多 30 秒）。这段时间里
/// 托盘可能改过开机启动：提交时若拿旧快照投影，就会把新值盖回菜单和注册表。
/// 两边都在这里串行提交，重载提交时重新读磁盘上的值。
#[derive(Default)]
struct Projection {
    gate: Mutex<()>,
    reloading: AtomicBool,
}

impl Projection {
    fn gate(&self) -> MutexGuard<'_, ()> {
        self.gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// 重载线程收尾时复位标记：线程 panic 也不能让"只许一个重载"永久锁死。
struct ReloadFlag(Arc<Projection>);

impl Drop for ReloadFlag {
    fn drop(&mut self) {
        self.0.reloading.store(false, Ordering::SeqCst);
    }
}

impl TrayState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        log: Arc<Log>,
        scheduler: Arc<Scheduler>,
        config_path: PathBuf,
        scripts_dir: PathBuf,
        logs_dir: PathBuf,
        version: String,
        autostart: bool,
        messages: Arc<Mutex<VecDeque<UiMessage>>>,
    ) -> Self {
        let icon_handle = icon::load().unwrap_or(std::ptr::null_mut());
        if icon_handle.is_null() {
            log.event("tray-icon-missing", &[]);
        }

        TrayState {
            log,
            scheduler,
            config_path,
            scripts_dir,
            logs_dir,
            version,
            autostart,
            messages,
            hwnd: std::ptr::null_mut(),
            icon: icon_handle,
            projection: Arc::new(Projection::default()),
        }
    }
}

impl Drop for TrayState {
    fn drop(&mut self) {
        unsafe {
            icon::release(self.icon);
        }
    }
}

pub fn run(mut state: TrayState, hwnd_cell: Arc<AtomicIsize>) -> i32 {
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let class_name = wide("CronletTrayWindow");
        let taskbar_message = wide("TaskbarCreated");

        TASKBAR_CREATED.store(
            RegisterWindowMessageW(taskbar_message.as_ptr()),
            Ordering::SeqCst,
        );

        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            lpszClassName: class_name.as_ptr(),
            ..std::mem::zeroed()
        };

        RegisterClassW(&window_class);

        let window_title = wide("Cronlet");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null_mut(),
        );

        if hwnd.is_null() {
            return 1;
        }

        let icon_handle = state.icon;

        state.hwnd = hwnd;
        let boxed = Box::into_raw(Box::new(state));
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, boxed as isize);

        add_icon(hwnd);

        hwnd_cell.store(hwnd as isize, Ordering::SeqCst);

        let mut message: MSG = std::mem::zeroed();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }

        Shell_NotifyIconW(NIM_DELETE, &base_nid(hwnd, icon_handle));
        0
    }
}

/// 注册托盘图标。explorer.exe 重启后图标会被清掉，收到 TaskbarCreated 时要再调一次。
unsafe fn add_icon(hwnd: HWND) {
    let Some(state) = state_mut(hwnd) else { return };

    let mut nid = base_nid(hwnd, state.icon);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    copy_wide(&mut nid.szTip, &format!("Cronlet {}", state.version));
    Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_TRAY => {
            let event = (lparam as u32) & 0xFFFF;
            if event == WM_RBUTTONUP || event == WM_LBUTTONUP || event == WM_CONTEXTMENU {
                show_menu(hwnd);
            }
            0
        }
        WM_UI_MESSAGE => {
            drain_messages(hwnd);
            0
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            let pointer = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            if pointer != 0 {
                drop(Box::from_raw(pointer as *mut TrayState));
            }
            PostQuitMessage(0);
            0
        }
        other if other != 0 && other == TASKBAR_CREATED.load(Ordering::SeqCst) => {
            add_icon(hwnd);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn state_mut(hwnd: HWND) -> Option<&'static mut TrayState> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut TrayState;
    pointer.as_mut()
}

unsafe fn show_menu(hwnd: HWND) {
    // 只借用窗口状态取出菜单内容：TrackPopupMenu 会跑模态消息循环，期间重载完成时
    // WM_UI_MESSAGE 会再次借用同一份状态，引用不能跨过这条边界。
    let (menu, actions) = match state_mut(hwnd) {
        Some(state) => build_menu(state),
        None => return,
    };

    let mut point: POINT = std::mem::zeroed();
    GetCursorPos(&mut point);

    // 不先抢前台的话，点菜单外面关不掉这个弹出菜单
    SetForegroundWindow(hwnd);

    let command = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_LEFTALIGN,
        point.x,
        point.y,
        0,
        hwnd,
        std::ptr::null(),
    );

    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(menu);

    if command != 0 {
        let index = command as usize - MENU_ID_BASE;
        if let Some(action) = actions.get(index).cloned() {
            execute(hwnd, action);
        }
    }
}

unsafe fn build_menu(state: &TrayState) -> (HMENU, Vec<Action>) {
    let menu = CreatePopupMenu();
    let mut actions = Vec::new();
    let mut next_id = MENU_ID_BASE;

    for item in state.scheduler.upcoming() {
        let text = format!("▶ {}  {}", format_when(item.when), item.task);
        append_menu(menu, &text, next_id, false);
        actions.push(Action::RunNow(item.task));
        next_id += 1;
    }

    if !actions.is_empty() {
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    }

    append_menu(menu, "开机启动", next_id, state.autostart);
    actions.push(Action::ToggleAutostart);
    next_id += 1;

    append_menu(menu, "打开配置文件", next_id, false);
    actions.push(Action::OpenConfig);
    next_id += 1;

    append_menu(menu, "打开脚本目录", next_id, false);
    actions.push(Action::OpenScripts);
    next_id += 1;

    append_menu(menu, "打开日志目录", next_id, false);
    actions.push(Action::OpenLogs);
    next_id += 1;

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    append_menu(menu, "重载配置", next_id, false);
    actions.push(Action::Reload);
    next_id += 1;

    AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    append_menu(menu, "退出", next_id, false);
    actions.push(Action::Exit);

    (menu, actions)
}

unsafe fn append_menu(menu: HMENU, text: &str, id: usize, checked: bool) {
    let wide_text = wide(text);
    let flags = MF_STRING | if checked { MF_CHECKED } else { 0 };
    AppendMenuW(menu, flags, id, wide_text.as_ptr());
}

unsafe fn execute(hwnd: HWND, action: Action) {
    match action {
        Action::RunNow(name) => {
            // 启动确认最多等 1 秒，期间不持有窗口状态引用
            let scheduler = match state_mut(hwnd) {
                Some(state) => state.scheduler.clone(),
                None => return,
            };
            let result = scheduler.run_now(&name);

            if let Some(state) = state_mut(hwnd) {
                let kind = if result.started {
                    NIIF_INFO
                } else {
                    NIIF_WARNING
                };
                balloon(state, "Cronlet", &result.message, kind);
            }
        }
        Action::ToggleAutostart => {
            let (enabled, projection, config_path) = match state_mut(hwnd) {
                Some(state) => (
                    !state.autostart,
                    state.projection.clone(),
                    state.config_path.clone(),
                ),
                None => return,
            };

            // 与重载提交串行：否则重载等待结束后会用旧快照把这次写入盖回去
            let _gate = projection.gate();

            match config::set_autostart(&config_path, enabled) {
                Ok(()) => match autostart::sync(enabled) {
                    Ok(()) => {
                        let Some(state) = state_mut(hwnd) else { return };
                        state.autostart = enabled;
                        state
                            .log
                            .event("autostart", &[("enabled", Value::Bool(enabled))]);
                        let text = if enabled {
                            "开机启动已开启"
                        } else {
                            "开机启动已关闭"
                        };
                        balloon(state, "Cronlet", text, NIIF_INFO);
                    }
                    Err(error) => {
                        let Some(state) = state_mut(hwnd) else { return };
                        state.autostart = enabled;
                        state
                            .log
                            .event("autostart-sync-failed", &[("message", Value::Str(&error))]);
                        balloon(
                            state,
                            "Cronlet",
                            &format!("同步开机启动失败：{error}"),
                            NIIF_ERROR,
                        );
                    }
                },
                Err(error) => {
                    if let Some(state) = state_mut(hwnd) {
                        balloon(
                            state,
                            "Cronlet",
                            &format!("保存开机启动设置失败：{error}"),
                            NIIF_ERROR,
                        );
                    }
                }
            }
        }
        Action::OpenConfig => {
            let Some(path) = state_mut(hwnd).map(|state| state.config_path.clone()) else {
                return;
            };

            if let Err(error) = config::ensure_exists(&path) {
                if let Some(state) = state_mut(hwnd) {
                    balloon(
                        state,
                        "Cronlet",
                        &format!("打开配置失败：{error}"),
                        NIIF_ERROR,
                    );
                }
                return;
            }
            open_path(&path);
        }
        Action::OpenScripts => {
            if let Some(path) = state_mut(hwnd).map(|state| state.scripts_dir.clone()) {
                let _ = std::fs::create_dir_all(&path);
                open_path(&path);
            }
        }
        Action::OpenLogs => {
            if let Some(path) = state_mut(hwnd).map(|state| state.logs_dir.clone()) {
                let _ = std::fs::create_dir_all(&path);
                open_path(&path);
            }
        }
        Action::Reload => reload_async(hwnd),
        Action::Exit => {
            if let Some(state) = state_mut(hwnd) {
                state.scheduler.stop();
            }
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

fn reload_async(hwnd: HWND) {
    let (projection, scheduler, log, messages, config_path) = match unsafe { state_mut(hwnd) } {
        Some(state) => (
            state.projection.clone(),
            state.scheduler.clone(),
            state.log.clone(),
            state.messages.clone(),
            state.config_path.clone(),
        ),
        None => return,
    };

    // 同一时刻只跑一个重载：两个重载各拿一份快照，后提交的那份未必更新
    if projection.reloading.swap(true, Ordering::SeqCst) {
        if let Some(state) = unsafe { state_mut(hwnd) } {
            unsafe { balloon(state, "Cronlet", "配置正在重载，未执行", NIIF_WARNING) };
        }
        return;
    }

    let target = hwnd as isize;
    let worker = projection.clone();

    let spawned = thread::Builder::new().spawn(move || {
        let _flag = ReloadFlag(worker.clone());

        let outcome = config::load_or_create(&config_path)
            .and_then(|new_config| validate::validate(&new_config).map(|_| new_config))
            .and_then(|new_config| {
                let enabled = new_config.tasks.iter().filter(|task| task.enabled).count();
                scheduler.reload(new_config).map(|_| enabled)
            });

        // 提交阶段：重载期间托盘可能改过开机启动，以磁盘上的值为准，快照里的值已经过时
        let commit = match outcome {
            Ok(enabled) => {
                let _gate = worker.gate();
                log.event("config-reload", &[("tasks", Value::from(enabled as i64))]);

                match config::load_or_create(&config_path).map(|current| current.autostart) {
                    Ok(autostart) => {
                        // 配置是 Run 键的唯一事实来源，重载同样要把它修正回来
                        if let Err(error) = autostart::sync(autostart) {
                            log.event("autostart-sync-failed", &[("message", Value::Str(&error))]);
                            vec![
                                UiMessage::Autostart(autostart),
                                UiMessage::Balloon(Balloon {
                                    title: "Cronlet".to_string(),
                                    message: format!("同步开机启动失败：{error}"),
                                    kind: NIIF_ERROR,
                                }),
                            ]
                        } else {
                            vec![UiMessage::Autostart(autostart)]
                        }
                    }
                    Err(error) => {
                        // 配置文件在重载期间被改坏了：不拿旧值去覆盖现有投影
                        log.event("autostart-sync-skipped", &[("message", Value::Str(&error))]);
                        Vec::new()
                    }
                }
            }
            Err(error) => {
                log.event("config-error", &[("message", Value::Str(&error))]);
                vec![UiMessage::Balloon(Balloon {
                    title: "Cronlet".to_string(),
                    message: format!("配置错误: {error}"),
                    kind: NIIF_ERROR,
                })]
            }
        };

        let queued = {
            let mut queue = messages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.extend(commit);
            queue.len()
        };

        if queued > 0 {
            unsafe {
                PostMessageW(target as HWND, WM_UI_MESSAGE, 0, 0);
            }
        }
    });

    // 线程都建不起来时放开标记，否则"正在重载"会一直挂在那里
    if spawned.is_err() {
        projection.reloading.store(false, Ordering::SeqCst);
        if let Some(state) = unsafe { state_mut(hwnd) } {
            unsafe { balloon(state, "Cronlet", "创建重载线程失败", NIIF_ERROR) };
        }
    }
}

unsafe fn drain_messages(hwnd: HWND) {
    let items: Vec<UiMessage> = {
        let Some(state) = state_mut(hwnd) else { return };
        let mut queue = state
            .messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.drain(..).collect()
    };

    for item in items {
        match item {
            UiMessage::Autostart(value) => {
                if let Some(state) = state_mut(hwnd) {
                    state.autostart = value;
                }
            }
            UiMessage::Balloon(balloon) => show_balloon(hwnd, &balloon),
        }
    }
}

unsafe fn balloon(state: &TrayState, title: &str, message: &str, kind: u32) {
    show_balloon(
        state.hwnd,
        &Balloon {
            title: title.to_string(),
            message: message.to_string(),
            kind,
        },
    );
}

unsafe fn show_balloon(hwnd: HWND, balloon: &Balloon) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = balloon.kind;
    copy_wide(&mut nid.szInfoTitle, &balloon.title);
    copy_wide(&mut nid.szInfo, &balloon.message);
    Shell_NotifyIconW(NIM_MODIFY, &nid);
}

fn base_nid(hwnd: HWND, icon: IconHandle) -> NOTIFYICONDATAW {
    let mut nid: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = TRAY_ICON_ID;
    nid.hIcon = icon;
    nid
}

fn copy_wide(target: &mut [u16], text: &str) {
    target.fill(0);
    let encoded: Vec<u16> = text
        .encode_utf16()
        .take(target.len().saturating_sub(1))
        .collect();
    target[..encoded.len()].copy_from_slice(&encoded);
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn format_when(when: DateTime<Utc>) -> String {
    let local = when.with_timezone(&Local);

    if local.date_naive() == Local::now().date_naive() {
        local.format("%H:%M:%S").to_string()
    } else {
        local.format("%m-%d %H:%M:%S").to_string()
    }
}

unsafe fn open_path(path: &std::path::Path) {
    let operation = wide("open");
    let file: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    ShellExecuteW(
        std::ptr::null_mut(),
        operation.as_ptr(),
        file.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        SW_SHOWNORMAL,
    );
}
