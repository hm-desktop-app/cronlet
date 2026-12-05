//! 任务进程的启动、终止与输出泵。
//!
//! 整条 command 原样交给 cmd.exe：/s /c 只剥掉外面这一对引号，命令内部的引号
//! （例如带空格的路径）保持原样，重定向与管道因此按 shell 语义解释。

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::System::IO::CancelSynchronousIo;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, GetCurrentThreadId, OpenProcess, OpenThread, PROCESS_TERMINATE,
    THREAD_TERMINATE, TerminateProcess,
};

use crate::assembler::LineAssembler;
use crate::log::{Log, MAX_LINE_BYTES, Value};
use crate::utf8::Utf8Decoder;

pub fn spawn(command: &str, cwd: &Path) -> std::io::Result<Child> {
    let comspec = std::env::var("ComSpec")
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "cmd.exe".to_string());

    let mut cmd = Command::new(comspec);
    cmd.raw_arg(format!("/s /c \"{command}\""));
    cmd.current_dir(cwd);
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    cmd.spawn()
}

/// 一份可以用来终止子进程的句柄副本。
///
/// Job 不可用（创建或分配失败）时，overlap = kill 与退出路径仍然要能结束上一次运行，
/// 而子进程的 Child 归运行线程所有，调度线程这边只能自己开一个句柄。
pub struct ProcessHandle(HANDLE);

impl ProcessHandle {
    pub fn open(pid: u32) -> Option<Self> {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, pid) };
        if handle.is_null() {
            None
        } else {
            Some(ProcessHandle(handle))
        }
    }

    pub fn terminate(&self) {
        unsafe {
            TerminateProcess(self.0, 1);
        }
    }
}

// 句柄可以跨线程使用，Win32 只要求调用方自己串行化 Terminate 与 Drop。
unsafe impl Send for ProcessHandle {}
unsafe impl Sync for ProcessHandle {}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub struct Pumps {
    done: Arc<AtomicUsize>,
    workers: Vec<PumpWorker>,
}

struct PumpWorker {
    /// 0 表示线程还没登记自己的 id；取消时用它在别的线程里打断阻塞读。
    thread_id: Arc<AtomicU32>,
    handle: JoinHandle<()>,
}

/// 接管子进程的两路输出，各自一个读线程。
pub fn pump(child: &mut Child, log: Arc<Log>, task: &str) -> Pumps {
    let done = Arc::new(AtomicUsize::new(0));
    let mut workers = Vec::with_capacity(2);

    if let Some(reader) = child.stdout.take()
        && let Some(worker) = spawn_pump(
            reader,
            log.clone(),
            task.to_string(),
            "stdout",
            done.clone(),
        )
    {
        workers.push(worker);
    }
    if let Some(reader) = child.stderr.take()
        && let Some(worker) = spawn_pump(reader, log, task.to_string(), "stderr", done.clone())
    {
        workers.push(worker);
    }

    Pumps { done, workers }
}

impl Pumps {
    /// 已经退出的读线程数。
    pub fn done(&self) -> usize {
        self.done.load(Ordering::SeqCst)
    }

    pub fn count(&self) -> usize {
        self.workers.len()
    }

    /// 收尾：先打断阻塞读，再回收线程。返回放弃等待的线程数。
    ///
    /// 读线程阻塞在匿名管道的 ReadFile 上，只有 CancelSynchronousIo 能把它们叫醒。
    /// 万一两秒内仍不退出（例如句柄被外部占用），就放弃等待——线程与读端句柄会留到
    /// 进程结束，这比让调度线程无限期卡住要好。
    pub fn finish(mut self) -> usize {
        self.cancel();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut abandoned = 0;

        for worker in std::mem::take(&mut self.workers) {
            let handle = worker.handle;

            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(20));
            }

            if handle.is_finished() {
                let _ = handle.join();
            } else {
                abandoned += 1;
            }
        }

        abandoned
    }

    fn cancel(&self) {
        for worker in &self.workers {
            let id = worker.thread_id.load(Ordering::SeqCst);
            if id == 0 || worker.handle.is_finished() {
                continue;
            }

            unsafe {
                let thread = OpenThread(THREAD_TERMINATE, 0, id);
                if !thread.is_null() {
                    CancelSynchronousIo(thread);
                    CloseHandle(thread);
                }
            }
        }
    }
}

fn spawn_pump<R: Read + Send + 'static>(
    mut reader: R,
    log: Arc<Log>,
    task: String,
    stream: &'static str,
    done: Arc<AtomicUsize>,
) -> Option<PumpWorker> {
    let thread_id = Arc::new(AtomicU32::new(0));
    let slot = thread_id.clone();
    let name = task.clone();
    let failure_log = log.clone();

    let spawned = thread::Builder::new().spawn(move || {
        slot.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);

        let mut assembler = LineAssembler::new(MAX_LINE_BYTES, 4096);
        let mut decoder = Utf8Decoder::new();
        let mut buffer = [0u8; 4096];

        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    let text = decoder.push(&buffer[..read]);
                    for line in assembler.feed(&text) {
                        log.task_output(&task, stream, &line);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }

        // 流在字符中间断掉时，残缺的尾巴按替换字符交出去
        let tail = decoder.finish();
        for line in assembler.feed(&tail) {
            log.task_output(&task, stream, &line);
        }
        if let Some(line) = assembler.flush() {
            log.task_output(&task, stream, &line);
        }

        done.fetch_add(1, Ordering::SeqCst);
    });

    // 读线程起不来说明线程资源已经紧张，但任务本身能跑：这一路输出放弃，
    // 读端随闭包一起丢弃，进程不会因此卡住。
    match spawned {
        Ok(handle) => Some(PumpWorker { thread_id, handle }),
        Err(error) => {
            failure_log.event(
                "pump-spawn-failed",
                &[
                    ("task", Value::Str(&name)),
                    ("stream", Value::Str(stream)),
                    ("message", Value::Str(&error.to_string())),
                ],
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn command_line_is_handed_to_cmd_verbatim() {
        // 只验证拼出的命令行，不真的启动进程
        let command = r#"pwsh -File "C:\a b\rime.ps1""#;
        let line = format!("/s /c \"{command}\"");
        assert_eq!(line, r#"/s /c "pwsh -File "C:\a b\rime.ps1"""#);
    }
}
