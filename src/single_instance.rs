//! 跨会话单实例：文件独占锁。
//!
//! 不用命名互斥量：Local\ 前缀的互斥量按会话隔离，会漏掉 Session 0 的后台实例。

use std::path::Path;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_SHARING_VIOLATION, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_ALWAYS,
};

pub struct InstanceLock {
    handle: HANDLE,
}

unsafe impl Send for InstanceLock {}
unsafe impl Sync for InstanceLock {}

impl InstanceLock {
    /// 拿到锁返回 Some；锁确实被另一个实例占用时返回 None；其他错误向上抛。
    pub fn acquire(path: &Path) -> Result<Option<Self>, String> {
        let wide = to_wide(&path.to_string_lossy());

        unsafe {
            let handle = CreateFileW(
                wide.as_ptr(),
                FILE_GENERIC_READ | FILE_GENERIC_WRITE,
                0, // 不共享：第二个实例打开时会拿到 ERROR_SHARING_VIOLATION
                std::ptr::null(),
                OPEN_ALWAYS,
                FILE_ATTRIBUTE_NORMAL,
                std::ptr::null_mut(),
            );

            if handle == INVALID_HANDLE_VALUE {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_SHARING_VIOLATION as i32) {
                    return Ok(None);
                }
                return Err(format!("打开锁文件失败: {error}"));
            }

            Ok(Some(InstanceLock { handle }))
        }
    }
}

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}

fn to_wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}
