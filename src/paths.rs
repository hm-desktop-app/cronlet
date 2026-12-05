//! 程序用到的目录。命令里的相对路径以 exe 目录为当前目录。

use std::path::{Path, PathBuf};

/// exe 所在目录。
pub fn base_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn scripts_dir(base: &Path) -> PathBuf {
    base.join("scripts")
}

pub fn logs_dir(base: &Path) -> PathBuf {
    base.join("logs")
}
