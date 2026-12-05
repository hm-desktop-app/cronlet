//! 开机启动：config.autostart 是唯一事实来源，Run 键只是它的投影。
//!
//! 程序启动时按配置写/删 HKCU\Software\Microsoft\Windows\CurrentVersion\Run 下的
//! Cronlet 值，因此程序目录被移动后下一次启动就能把旧路径纠正过来。

use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Cronlet";

/// Run 键里现在是不是当前 exe 的路径。
pub fn is_enabled() -> Result<bool, String> {
    let key = match RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_READ) {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(format!("读取开机启动设置失败: {error}")),
    };

    match key.get_value::<String, _>(VALUE_NAME) {
        Ok(value) => Ok(value.trim().eq_ignore_ascii_case(&command_line()?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!("读取开机启动设置失败: {error}")),
    }
}

/// 让注册表与配置一致。
///
/// 开启时值已经是当前 exe 就不动，避免每次启动都写注册表；关闭时一律删除——
/// "值存在但指向别处"也必须清掉，否则下次登录还会拉起旧路径。
pub fn sync(enabled: bool) -> Result<(), String> {
    if enabled && is_enabled()? {
        return Ok(());
    }

    set(enabled)
}

pub fn set(enabled: bool) -> Result<(), String> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_WRITE)
        .map_err(|error| format!("打开 Run 键失败: {error}"))?;

    if enabled {
        key.set_value(VALUE_NAME, &command_line()?)
            .map_err(|error| format!("写入开机启动设置失败: {error}"))
    } else {
        match key.delete_value(VALUE_NAME) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("删除开机启动设置失败: {error}")),
        }
    }
}

fn command_line() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|error| format!("取 exe 路径失败: {error}"))?;
    Ok(format!("\"{}\"", exe.display()))
}
