//! 从 exe 自身的图标资源里取 HICON；取不到时退回内嵌的 runner.ico。

use std::ffi::c_void;
use windows_sys::Win32::UI::Shell::ExtractIconExW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, DestroyIcon, LR_DEFAULTCOLOR,
};

pub type IconHandle = *mut c_void;

pub fn extract() -> Option<IconHandle> {
    let exe = std::env::current_exe().ok()?;
    let wide: Vec<u16> = exe
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut large: IconHandle = std::ptr::null_mut();
    let mut small: IconHandle = std::ptr::null_mut();

    let count = unsafe { ExtractIconExW(wide.as_ptr(), 0, &mut large, &mut small, 1) };
    if count == 0 {
        return None;
    }

    // 只要 32x32 的那份，16x16 的用完就释放
    if !small.is_null() {
        unsafe {
            DestroyIcon(small);
        }
    }

    if large.is_null() { None } else { Some(large) }
}

/// 从内嵌的 ICO 里挑一个不小于 32x32 的图像直接建 HICON。
pub fn embedded() -> Option<IconHandle> {
    let bytes = include_bytes!("../assets/runner.ico");
    if bytes.len() < 6 {
        return None;
    }

    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(i32, usize, usize)> = None;

    for index in 0..count {
        let entry = 6 + index * 16;
        if entry + 16 > bytes.len() {
            break;
        }

        let width = bytes[entry] as i32;
        let height = bytes[entry + 1] as i32;
        let size = u32::from_le_bytes([
            bytes[entry + 8],
            bytes[entry + 9],
            bytes[entry + 10],
            bytes[entry + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            bytes[entry + 12],
            bytes[entry + 13],
            bytes[entry + 14],
            bytes[entry + 15],
        ]) as usize;

        if offset + size > bytes.len() {
            continue;
        }

        // 优先精确 32x32，其次更大的，最后才是更小的
        let score = match (width, height) {
            (32, 32) => 0,
            (w, h) if w >= 32 && h >= 32 => 1,
            _ => 2,
        };

        if best.is_none_or(|(current, _, _)| score < current) {
            best = Some((score, offset, size));
        }
    }

    let (_, offset, size) = best?;
    let data = &bytes[offset..offset + size];
    let handle = unsafe {
        CreateIconFromResourceEx(
            data.as_ptr(),
            data.len() as u32,
            1,
            0x0003_0000,
            0,
            0,
            LR_DEFAULTCOLOR,
        )
    };

    if handle.is_null() { None } else { Some(handle) }
}

pub fn load() -> Option<IconHandle> {
    extract().or_else(embedded)
}

/// 释放图标句柄。
///
/// # Safety
///
/// 传入的必须是 load/extract 返回、还没有释放过的句柄。
pub unsafe fn release(icon: IconHandle) {
    if !icon.is_null() {
        unsafe {
            DestroyIcon(icon);
        }
    }
}
