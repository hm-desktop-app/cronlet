//! 任务进程的启动与输出泵。
//!
//! 整条 command 原样交给 cmd.exe：/s /c 只剥掉外面这一对引号，命令内部的引号
//! （例如带空格的路径）保持原样，重定向与管道因此按 shell 语义解释。

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;

use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::assembler::LineAssembler;
use crate::log::{Log, MAX_LINE_BYTES};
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

pub struct Pumps {
    pub done: Arc<AtomicUsize>,
    pub threads: Vec<JoinHandle<()>>,
}

/// 接管子进程的两路输出，各自一个读线程。
pub fn pump(child: &mut Child, log: Arc<Log>, task: &str) -> Pumps {
    let done = Arc::new(AtomicUsize::new(0));
    let mut threads = Vec::with_capacity(2);

    if let Some(reader) = child.stdout.take() {
        threads.push(spawn_pump(
            reader,
            log.clone(),
            task.to_string(),
            "stdout",
            done.clone(),
        ));
    }
    if let Some(reader) = child.stderr.take() {
        threads.push(spawn_pump(
            reader,
            log,
            task.to_string(),
            "stderr",
            done.clone(),
        ));
    }

    Pumps { done, threads }
}

fn spawn_pump<R: Read + Send + 'static>(
    mut reader: R,
    log: Arc<Log>,
    task: String,
    stream: &'static str,
    done: Arc<AtomicUsize>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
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

        if let Some(tail) = assembler.flush() {
            log.task_output(&task, stream, &tail);
        }

        done.fetch_add(1, Ordering::SeqCst);
    })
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
