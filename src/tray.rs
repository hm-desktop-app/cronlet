//! 托盘外壳与原生菜单。
//!
//! 纯 Win32：一个隐藏窗口 + Shell_NotifyIcon + TrackPopupMenu。
//! 菜单在每次弹出前重建，因此"待触发"列表总是最新的。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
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
    actions: Vec<Action>,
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
            actions: Vec::new(),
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
    let Some(state) = state_mut(hwnd) else { return };

    let (menu, actions) = build_menu(state);
    state.actions = actions;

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
        if let Some(action) = state.actions.get(index).cloned() {
            execute(hwnd, state, action);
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

unsafe fn execute(hwnd: HWND, state: &mut TrayState, action: Action) {
    match action {
        Action::RunNow(task) => {
            let result = state.scheduler.run_now(&task);
            let kind = if result.started {
                NIIF_INFO
            } else {
                NIIF_WARNING
            };
            balloon(state, "Cronlet", &result.message, kind);
        }
        Action::ToggleAutostart => {
            let enabled = !state.autostart;

            match config::set_autostart(&state.config_path, enabled) {
                Ok(()) => {
                    state.autostart = enabled;

                    match autostart::sync(enabled) {
                        Ok(()) => {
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
                    }
                }
                Err(error) => {
                    balloon(
                        state,
                        "Cronlet",
                        &format!("保存开机启动设置失败：{error}"),
                        NIIF_ERROR,
                    );
                }
            }
        }
        Action::OpenConfig => {
            if let Err(error) = config::ensure_exists(&state.config_path) {
                balloon(
                    state,
                    "Cronlet",
                    &format!("打开配置失败：{error}"),
                    NIIF_ERROR,
                );
                return;
            }
            open_path(&state.config_path);
        }
        Action::OpenScripts => {
            let path = &state.scripts_dir;
            let _ = std::fs::create_dir_all(path);
            open_path(path);
        }
        Action::OpenLogs => {
            let path = &state.logs_dir;
            let _ = std::fs::create_dir_all(path);
            open_path(path);
        }
        Action::Reload => {
            reload_async(hwnd, state);
        }
        Action::Exit => {
            state.scheduler.stop();
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

fn reload_async(hwnd: HWND, state: &TrayState) {
    let scheduler = state.scheduler.clone();
    let log = state.log.clone();
    let messages = state.messages.clone();
    let config_path = state.config_path.clone();
    let hwnd = hwnd as isize;

    thread::spawn(move || {
        let outcome = config::load_or_create(&config_path)
            .and_then(|new_config| validate::validate(&new_config).map(|_| new_config))
            .and_then(|new_config| {
                let autostart = new_config.autostart;
                let enabled = new_config.tasks.iter().filter(|task| task.enabled).count();
                scheduler.reload(new_config).map(|_| (autostart, enabled))
            });

        let queue = {
            let mut queue = messages
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            match outcome {
                Ok((autostart, enabled)) => {
                    log.event("config-reload", &[("tasks", Value::from(enabled as i64))]);
                    queue.push_back(UiMessage::Autostart(autostart));

                    // 配置是 Run 键的唯一事实来源，重载同样要把它修正回来
                    if let Err(error) = autostart::sync(autostart) {
                        log.event("autostart-sync-failed", &[("message", Value::Str(&error))]);
                        queue.push_back(UiMessage::Balloon(Balloon {
                            title: "Cronlet".to_string(),
                            message: format!("同步开机启动失败：{error}"),
                            kind: NIIF_ERROR,
                        }));
                    }
                }
                Err(error) => {
                    log.event("config-error", &[("message", Value::Str(&error))]);
                    queue.push_back(UiMessage::Balloon(Balloon {
                        title: "Cronlet".to_string(),
                        message: format!("配置错误: {error}"),
                        kind: NIIF_ERROR,
                    }));
                }
            }

            queue.len()
        };

        if queue > 0 {
            unsafe {
                PostMessageW(hwnd as HWND, WM_UI_MESSAGE, 0, 0);
            }
        }
    });
}

unsafe fn drain_messages(hwnd: HWND) {
    let Some(state) = state_mut(hwnd) else { return };

    let items: Vec<UiMessage> = {
        let mut queue = state
            .messages
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.drain(..).collect()
    };

    for item in items {
        match item {
            UiMessage::Autostart(value) => state.autostart = value,
            UiMessage::Balloon(balloon) => show_balloon(state, &balloon),
        }
    }
}

unsafe fn balloon(state: &TrayState, title: &str, message: &str, kind: u32) {
    show_balloon(
        state,
        &Balloon {
            title: title.to_string(),
            message: message.to_string(),
            kind,
        },
    );
}

unsafe fn show_balloon(state: &TrayState, balloon: &Balloon) {
    let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = state.hwnd;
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
