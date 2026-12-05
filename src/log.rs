//! JSONL 日志：每行一个 JSON，首字段固定为 RFC3339 带时区的 ts。
//!
//! - logs/runner.jsonl      Runner 自身事件
//! - logs/task-<name>.jsonl 每个任务的 stdout/stderr
//!
//! 每次写入时打开、写完即关闭；按高低水位轮转：超过 4MB 时裁剪到最近 2MB。
//! 单条输出超过 MAX_LINE_BYTES 会截断，避免一条巨行把窗口挤满、让轮转把历史清掉。

use chrono::{Local, SecondsFormat};
use std::borrow::Cow;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 单条输出保留的最大 UTF-8 字节数（不含截断标记）。
pub const MAX_LINE_BYTES: usize = 8 * 1024;

pub const TRUNCATED_SUFFIX: &str = "…[truncated]";

const HIGH_WATERMARK: u64 = 4 * 1024 * 1024;
const LOW_WATERMARK: u64 = HIGH_WATERMARK / 2;

const ERROR_FILE: &str = "log-error.txt";

/// 同一句错误在窗口内只写一次：日志写不进去时，任务的每条输出都会重试一次写入。
const ERROR_REPEAT_WINDOW: Duration = Duration::from_secs(60);

/// 一条事件的字段值。只支持本程序用到的类型，避免引入序列化框架。
pub enum Value<'a> {
    Str(&'a str),
    Bool(bool),
    Int(i64),
}

impl<'a> From<&'a str> for Value<'a> {
    fn from(value: &'a str) -> Self {
        Value::Str(value)
    }
}

impl From<bool> for Value<'_> {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

impl From<i64> for Value<'_> {
    fn from(value: i64) -> Self {
        Value::Int(value)
    }
}

impl From<i32> for Value<'_> {
    fn from(value: i32) -> Self {
        Value::Int(value as i64)
    }
}

impl From<u64> for Value<'_> {
    fn from(value: u64) -> Self {
        Value::Int(value as i64)
    }
}

pub struct Log {
    dir: PathBuf,
    gate: Mutex<()>,
    last_error: Mutex<Option<(String, Instant)>>,
}

impl Log {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Log {
            dir: dir.into(),
            gate: Mutex::new(()),
            last_error: Mutex::new(None),
        }
    }

    pub fn event(&self, name: &str, fields: &[(&str, Value<'_>)]) {
        let line = build_line(name, fields);
        if let Err(error) = self.append_record("runner.jsonl", &line) {
            self.write_error(&error.to_string());
        }
    }

    /// 写一行任务输出。truncate_line 是全程序唯一的截断点。
    pub fn task_output(&self, task: &str, stream: &str, line: &str) {
        let text = truncate_line(line);
        let line = build_line(
            "task-output",
            &[
                ("task", Value::Str(task)),
                ("stream", Value::Str(stream)),
                ("line", Value::Str(&text)),
            ],
        );

        if let Err(error) = self.append_record(&task_file_name(task), &line) {
            self.write_error(&error.to_string());
        }
    }

    /// 正文与换行拼成一次写入：分两次写时，另一个写者可能把两行正文挤进同一行。
    fn append_record(&self, file: &str, line: &str) -> std::io::Result<()> {
        let _guard = self
            .gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(file);
        rotate_if_needed(&path);

        let mut record = Vec::with_capacity(line.len() + 1);
        record.extend_from_slice(line.as_bytes());
        record.push(b'\n');

        let mut output = OpenOptions::new().create(true).append(true).open(&path)?;
        output.write_all(&record)
    }

    /// 错误日志同受水位与重复抑制两条约束：故障处理路径不能自己把磁盘写满。
    fn write_error(&self, message: &str) {
        let mut last = self
            .last_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if let Some((previous, at)) = last.as_ref()
            && previous == message
            && at.elapsed() < ERROR_REPEAT_WINDOW
        {
            return;
        }

        let line = format!(
            "{} {message}",
            Local::now().to_rfc3339_opts(SecondsFormat::Secs, false)
        );
        let _ = self.append_record(ERROR_FILE, &line);
        *last = Some((message.to_string(), Instant::now()));
    }
}

/// 不持有单实例锁的实例写自己的启动记录。
///
/// 活动日志（含轮转）归持锁实例独占：两个进程同时追加会拆行，同时轮转还会争用
/// 同一个临时文件，所以这条路径换成一个独立文件，也不参与水位。
pub fn record_standalone(dir: &Path, name: &str, fields: &[(&str, Value<'_>)]) {
    let line = build_line(name, fields);
    let mut record = Vec::with_capacity(line.len() + 1);
    record.extend_from_slice(line.as_bytes());
    record.push(b'\n');

    let _ = fs::create_dir_all(dir);
    let _ = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("instance.jsonl"))
        .and_then(|mut file| file.write_all(&record));
}

/// 单条输出超过上限时截断。上限按 UTF-8 字节计，截断点落在完整字符边界上。
///
/// 没超上限时返回借用，高输出任务不必为每条短行多一次分配。
pub fn truncate_line(line: &str) -> Cow<'_, str> {
    if line.len() <= MAX_LINE_BYTES {
        return Cow::Borrowed(line);
    }

    let mut cut = 0;
    for (index, character) in line.char_indices() {
        let end = index + character.len_utf8();
        if end > MAX_LINE_BYTES {
            break;
        }
        cut = end;
    }

    let mut result = String::with_capacity(cut + TRUNCATED_SUFFIX.len());
    result.push_str(&line[..cut]);
    result.push_str(TRUNCATED_SUFFIX);
    Cow::Owned(result)
}

/// 任务名已被校验限制为字母、数字、下划线和短横线，可以直接拼进文件名。
pub fn task_file_name(name: &str) -> String {
    format!("task-{name}.jsonl")
}

fn build_line(name: &str, fields: &[(&str, Value<'_>)]) -> String {
    let mut out = String::with_capacity(256);
    out.push_str("{\"ts\":");
    append_string(
        &mut out,
        &Local::now().to_rfc3339_opts(SecondsFormat::Millis, false),
    );
    out.push_str(",\"event\":");
    append_string(&mut out, name);

    for (key, value) in fields {
        out.push(',');
        append_string(&mut out, key);
        out.push(':');
        append_value(&mut out, value);
    }

    out.push('}');
    out
}

fn append_value(out: &mut String, value: &Value<'_>) {
    match value {
        Value::Str(text) => append_string(out, text),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Int(number) => out.push_str(&number.to_string()),
    }
}

fn append_string(out: &mut String, value: &str) {
    out.push('"');

    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }

    out.push('"');
}

/// 超过高水位时把文件裁剪到最近的低水位长度（只保留完整记录，避免切坏 JSON）。
fn rotate_if_needed(path: &Path) {
    let Ok(metadata) = fs::metadata(path) else {
        return;
    };

    if metadata.len() <= HIGH_WATERMARK {
        return;
    }

    let temp = temp_path(path);
    let result = (|| -> std::io::Result<()> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let window_start = length.saturating_sub(LOW_WATERMARK);
        let has_sentinel = window_start > 0;

        // 多读一个字节作为哨兵，用来判断窗口是否正好落在行首
        let read_from = if has_sentinel { window_start - 1 } else { 0 };
        let mut window = vec![0u8; (length - read_from) as usize];
        file.seek(SeekFrom::Start(read_from))?;
        file.read_exact(&mut window)?;

        let (offset, count) = rotate_range(&window, has_sentinel);

        // 先写临时文件再替换：截断与写回之间被强制结束时，原日志仍然完整
        let mut output = File::create(&temp)?;
        output.write_all(&window[offset..offset + count])?;
        drop(output);

        fs::rename(&temp, path)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".rotating");
    PathBuf::from(name)
}

/// 从低水位窗口里找出完整记录的区间。
///
/// has_sentinel 为 true 时 window 的首字节是"窗口前一个字节"：它是换行说明窗口正好
/// 从行首开始，此时第一行本身是完整记录，不能丢弃；否则窗口从记录中间开始，要跳过
/// 那段残行。末尾同样只保留完整行。
pub fn rotate_range(window: &[u8], has_sentinel: bool) -> (usize, usize) {
    let mut offset = 0;

    if has_sentinel {
        if window.is_empty() {
            return (0, 0);
        }

        if window[0] == b'\n' {
            offset = 1; // 哨兵是换行：窗口首字节即新记录的开始
        } else {
            match window[1..].iter().position(|byte| *byte == b'\n') {
                Some(index) => offset = index + 2,
                None => return (0, 0),
            }
        }
    }

    match window.iter().rposition(|byte| *byte == b'\n') {
        Some(last) if last >= offset => (offset, last + 1 - offset),
        _ => (0, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tail(window: &[u8], has_sentinel: bool) -> String {
        let (offset, count) = rotate_range(window, has_sentinel);
        String::from_utf8(window[offset..offset + count].to_vec()).unwrap()
    }

    #[test]
    fn keeps_only_complete_records() {
        assert_eq!(
            tail(b"tail-of-big-line\nfull1\nfull2\n", true),
            "full1\nfull2\n"
        );
    }

    #[test]
    fn drops_trailing_partial_record() {
        assert_eq!(tail(b"cut\nfull1\nhal", true), "full1\n");
    }

    #[test]
    fn record_longer_than_window_yields_nothing() {
        let mut window = b"x".repeat(64);
        window.push(b'\n');
        assert_eq!(tail(&window, true), "");
    }

    #[test]
    fn window_without_newline_yields_nothing() {
        assert_eq!(tail(b"no newline at all", true), "");
    }

    #[test]
    fn window_starting_on_a_record_boundary_keeps_the_first_record() {
        assert_eq!(tail(b"\nfull1\nfull2\n", true), "full1\nfull2\n");
    }

    #[test]
    fn window_from_file_start_keeps_every_complete_record() {
        assert_eq!(tail(b"full1\nfull2\n", false), "full1\nfull2\n");
    }

    #[test]
    fn short_line_is_not_touched() {
        assert!(matches!(truncate_line("hi"), Cow::Borrowed("hi")));
    }

    #[test]
    fn long_line_is_truncated_at_the_byte_limit() {
        let text = "a".repeat(MAX_LINE_BYTES + 100);
        let result = truncate_line(&text);
        assert_eq!(
            result.as_ref(),
            format!("{}{}", "a".repeat(MAX_LINE_BYTES), TRUNCATED_SUFFIX)
        );
    }

    #[test]
    fn multi_byte_characters_are_cut_on_a_character_boundary() {
        // 每个 3 字节，总计 12000
        let text = "作".repeat(4000);
        let result = truncate_line(&text);

        assert!(result.ends_with(TRUNCATED_SUFFIX));
        let body = &result[..result.len() - TRUNCATED_SUFFIX.len()];
        assert!(body.len() <= MAX_LINE_BYTES);
        assert!(body.chars().all(|c| c == '作'));
    }

    #[test]
    fn json_escapes_control_characters() {
        let mut out = String::new();
        append_string(&mut out, "a\"b\\c\nd\te\u{1}");
        assert_eq!(out, "\"a\\\"b\\\\c\\nd\\te\\u0001\"");
    }

    #[test]
    fn event_line_has_ts_and_event_first() {
        let line = build_line(
            "start",
            &[("headless", Value::Bool(true)), ("tasks", Value::Int(2))],
        );
        assert!(line.starts_with("{\"ts\":\"20"));
        assert!(line.contains(",\"event\":\"start\",\"headless\":true,\"tasks\":2}"));
    }

    #[test]
    fn rotation_trips_at_four_mebibytes_and_keeps_two() {
        let dir = std::env::temp_dir().join(format!("cronlet-log-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 先造一份略超 4MiB 的合法 JSONL
        let mut content = String::new();
        let mut index = 0u32;
        while (content.len() as u64) < HIGH_WATERMARK + 1024 {
            content.push_str(&format!(
                "{{\"ts\":\"2026-01-01T00:00:00.000+08:00\",\"event\":\"pad\",\"i\":{index}}}\n"
            ));
            index += 1;
        }
        fs::write(dir.join("runner.jsonl"), &content).unwrap();

        let log = Log::new(&dir);
        log.event("start", &[]);

        let size = fs::metadata(dir.join("runner.jsonl")).unwrap().len();
        assert!(
            size <= LOW_WATERMARK + 256,
            "轮转后应接近低水位，实际 {size}"
        );

        // 首行必须是完整记录，末行是这次写入的事件
        let text = fs::read_to_string(dir.join("runner.jsonl")).unwrap();
        assert!(text.starts_with('{'));
        assert!(
            text.lines()
                .all(|line| line.starts_with('{') && line.ends_with('}'))
        );
        assert!(text.contains("\"event\":\"start\""));

        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn standalone_records_do_not_touch_the_active_log() {
        let dir = std::env::temp_dir().join(format!("cronlet-standalone-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        for _ in 0..2 {
            record_standalone(
                &dir,
                "instance-exit",
                &[("reason", Value::Str("already-running"))],
            );
        }

        let text = fs::read_to_string(dir.join("instance.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(!dir.join("runner.jsonl").exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn identical_errors_are_recorded_once() {
        let dir = std::env::temp_dir().join(format!("cronlet-errors-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        // 用同名目录占住 runner.jsonl：追加一定失败，走错误日志这条路径
        fs::create_dir_all(dir.join("runner.jsonl")).unwrap();

        let log = Log::new(&dir);
        log.event("start", &[]);
        log.event("start", &[]);

        let text = fs::read_to_string(dir.join(ERROR_FILE)).unwrap_or_default();
        assert_eq!(text.lines().count(), 1, "{text}");

        let _ = fs::remove_dir_all(&dir);
    }
}
