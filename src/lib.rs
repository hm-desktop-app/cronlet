//! Cronlet 的 Rust 实现。
//!
//! Windows 平台模块里几乎每个函数体都是 Win32 调用，unsafe 边界在模块注释里说明，
//! 因此关掉"unsafe fn 内仍需 unsafe 块"这条 lint。

#![allow(unsafe_op_in_unsafe_fn)]

pub mod assembler;
pub mod autostart;
pub mod config;
pub mod cron_expr;
pub mod icon;
pub mod job;
pub mod log;
pub mod paths;
pub mod process;
pub mod scheduler;
pub mod single_instance;
pub mod tray;
pub mod utf8;
pub mod validate;
