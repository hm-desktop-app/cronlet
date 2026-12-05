//! 一次任务运行对应的 Job 对象：KILL_ON_JOB_CLOSE + 可显式终止。
//!
//! 每次运行新建一个，超时、overlap = kill 和停止路径都用它终止整组进程；
//! 运行结束时 Drop，句柄关闭会连带结束仍留在 Job 里的后代。

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};

pub struct ChildJob {
    handle: HANDLE,
}

// 句柄可以跨线程使用，Win32 只要求调用方自己串行化 Terminate 与 Drop。
unsafe impl Send for ChildJob {}
unsafe impl Sync for ChildJob {}

impl ChildJob {
    pub fn create() -> Result<Self, String> {
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(format!(
                    "CreateJobObject failed: {}",
                    std::io::Error::last_os_error()
                ));
            }

            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            let ok = SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );

            if ok == 0 {
                let error = std::io::Error::last_os_error();
                CloseHandle(handle);
                return Err(format!("SetInformationJobObject failed: {error}"));
            }

            Ok(ChildJob { handle })
        }
    }

    /// 把进程加入 Job；失败返回原因。
    ///
    /// # Safety
    ///
    /// process 必须是仍然有效的、由本进程持有的进程句柄。
    pub unsafe fn assign(&self, process: HANDLE) -> Result<(), String> {
        unsafe {
            if AssignProcessToJobObject(self.handle, process) == 0 {
                Err(format!(
                    "AssignProcessToJobObject failed: {}",
                    std::io::Error::last_os_error()
                ))
            } else {
                Ok(())
            }
        }
    }

    /// 终止 Job 里的所有进程（包括已经脱离父进程的后代）。
    pub fn terminate(&self) {
        unsafe {
            TerminateJobObject(self.handle, 1);
        }
    }
}

impl Drop for ChildJob {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.handle);
        }
    }
}
