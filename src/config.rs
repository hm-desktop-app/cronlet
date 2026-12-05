//! config.toml 的模型、解析与行级改写。

use serde::Deserialize;
use std::fs;
use std::path::Path;

pub const DEFAULT_TEMPLATE: &str = r##"# ==============================================================
# Cronlet 任务配置
#
# 每个 [[tasks]] 定义一个任务，可以写多组。
#
#   name        任务名（唯一，日志里用它标识）
#               只允许 A-Z a-z 0-9 _ -，长度 1-128
#   enabled     是否启用
#   command     完整命令行，交给 cmd 执行；相对路径以 exe 目录为当前目录
#               例：pwsh -File ./scripts/login.ps1
#                   python -X utf8 ./scripts/check.py
#   cron        6 段 cron：秒 分 时 日 月 周（本地时区），周字段 1 = 周日
#   jitter      0..jitter 秒随机延迟；会被限制在下一次触发之前
#   timeout     秒；0 表示不限制，超时杀进程树
#   overlap     上次未结束时的策略：skip | kill | queue
#   cwd         工作目录；空则用 exe 目录
# ==============================================================

# 可选：是否随登录启动（默认 false）。程序启动时按这个值写/删
# HKCU\Software\Microsoft\Windows\CurrentVersion\Run，托盘菜单里的
# "开机启动"改的也是这一项。
# autostart = false

# 可选：托盘菜单顶部最多列出多少个待触发任务（默认 10）
# upcoming = 10

# 可选：哪些退出码要弹通知。两个列表都按"退出码"筛选，notify_if_not 优先；
# notify_if 非空时只认它里面的退出码，否则其余退出码都算要弹。
# 只有退出码与上一次不同才真的弹——连续同样的失败只提醒一次。
# 例如只对 1、2 弹：notify_if = [1, 2]
# notify_if = []
# notify_if_not = [0]


[[tasks]]
name = "example"
enabled = false
command = 'pwsh -File ./scripts/example.ps1'   # 也可以直接写一条命令，例如 'echo hello'
cron = "0 */5 * * * *"              # 秒 分 时 日 月 周（本地时区）
jitter = 10                         # 0..jitter 秒随机延迟，不会推过下一次触发
timeout = 60                        # 秒，0 表示不限制
overlap = "skip"                    # skip | kill | queue
cwd = ""                            # 工作目录，空则用 exe 目录"##;

const TOP_KEYS: [&str; 5] = [
    "autostart",
    "upcoming",
    "notify_if",
    "notify_if_not",
    "tasks",
];
const TASK_KEYS: [&str; 10] = [
    "name",
    "enabled",
    "command",
    "cron",
    "jitter",
    "timeout",
    "overlap",
    "cwd",
    "notify_if",
    "notify_if_not",
];

#[derive(Debug, Clone, Deserialize)]
pub struct RunnerConfig {
    /// 是否随登录启动。这是唯一的事实来源：启动时按它写/删 Run 键。
    #[serde(default)]
    pub autostart: bool,
    /// 托盘菜单顶部最多列出多少个待触发任务。
    #[serde(default = "default_upcoming")]
    pub upcoming: i32,
    /// 哪些退出码要弹通知；空表示不按退出码挑选。
    #[serde(default)]
    pub notify_if: Vec<i32>,
    /// 哪些退出码不弹通知；优先于 notify_if。
    #[serde(default = "default_notify_if_not")]
    pub notify_if_not: Vec<i32>,
    #[serde(default)]
    pub tasks: Vec<TaskConfig>,
}

impl Default for RunnerConfig {
    fn default() -> Self {
        RunnerConfig {
            autostart: false,
            upcoming: default_upcoming(),
            notify_if: Vec::new(),
            notify_if_not: default_notify_if_not(),
            tasks: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct TaskConfig {
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 要执行的完整命令行（交给 cmd）。相对路径以 exe 目录为当前目录。
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub cron: String,
    #[serde(default)]
    pub jitter: i32,
    #[serde(default)]
    pub timeout: i32,
    #[serde(default = "default_overlap")]
    pub overlap: String,
    #[serde(default)]
    pub cwd: Option<String>,
    /// 覆盖顶层的 notify_if；None 表示沿用顶层。
    #[serde(default)]
    pub notify_if: Option<Vec<i32>>,
    /// 覆盖顶层的 notify_if_not；None 表示沿用顶层。
    #[serde(default)]
    pub notify_if_not: Option<Vec<i32>>,
}

fn default_upcoming() -> i32 {
    10
}

fn default_notify_if_not() -> Vec<i32> {
    vec![0]
}

fn default_true() -> bool {
    true
}

fn default_overlap() -> String {
    "skip".to_string()
}

/// 配置文件路径：exe 目录 / config.toml
pub fn config_path(base: &Path) -> std::path::PathBuf {
    base.join("config.toml")
}

/// 配置文件不存在时写一份模板。
pub fn ensure_exists(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }

    fs::write(path, DEFAULT_TEMPLATE).map_err(|e| format!("写入配置模板失败: {e}"))
}

/// 配置不存在时写一份模板，再解析。
pub fn load_or_create(path: &Path) -> Result<RunnerConfig, String> {
    ensure_exists(path)?;
    let text = read_config_text(path)?;
    parse(&text)
}

fn read_config_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|e| format!("读取配置失败: {e}"))?;
    let text = decode(&bytes)?;

    // 记事本可能写 BOM，TOML 解析器不接受
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

/// 按 BOM 分派编码。.NET 的 File.ReadAllText 认得 UTF-16，记事本"另存为 Unicode"
/// 写出来的就是它，所以这里也要认。
fn decode(bytes: &[u8]) -> Result<String, String> {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => from_utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => from_utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8(bytes.to_vec())
            .map_err(|_| "配置文件不是 UTF-8 或带 BOM 的 UTF-16 编码".to_string()),
    }
}

fn from_utf16(rest: &[u8], unit: fn([u8; 2]) -> u16) -> Result<String, String> {
    if !rest.len().is_multiple_of(2) {
        return Err("配置文件不是 UTF-8 或带 BOM 的 UTF-16 编码".to_string());
    }

    let units: Vec<u16> = rest
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| unit(*pair))
        .collect();
    String::from_utf16(&units).map_err(|_| "配置文件含无效的 UTF-16 序列".to_string())
}

pub fn parse(text: &str) -> Result<RunnerConfig, String> {
    let value: toml::Value = toml::from_str(text).map_err(|e| format!("配置解析失败: {e}"))?;

    let table = value
        .as_table()
        .ok_or_else(|| "配置解析失败: 顶层不是表".to_string())?;
    reject_unknown_keys(table, &TOP_KEYS, None)?;

    if let Some(tasks) = table.get("tasks").and_then(|t| t.as_array()) {
        for task in tasks {
            let Some(task_table) = task.as_table() else {
                return Err("配置解析失败: tasks 的元素不是表".to_string());
            };
            let label = task_table
                .get("name")
                .and_then(|n| n.as_str())
                .filter(|n| !n.trim().is_empty());
            reject_unknown_keys(task_table, &TASK_KEYS, label)?;
        }
    }

    toml::from_str::<RunnerConfig>(text).map_err(|e| format!("配置解析失败: {e}"))
}

/// Toml 默认忽略未知键，拼错的字段会静默生效（tasks 写成 task 就变成零任务）。
fn reject_unknown_keys(
    table: &toml::Table,
    allowed: &[&str],
    task_name: Option<&str>,
) -> Result<(), String> {
    let mut unknown: Vec<&str> = table
        .keys()
        .map(|k| k.as_str())
        .filter(|k| !allowed.contains(k))
        .collect();

    if unknown.is_empty() {
        return Ok(());
    }

    unknown.sort_unstable();
    let keys = unknown.join(", ");

    Err(match task_name {
        None => format!("顶层有未知的键: {keys}（检查拼写，例如表名应为 [[tasks]]）"),
        Some(name) => format!("任务 {name}: 有未知字段: {keys}"),
    })
}

/// 只改顶层 autostart 那一行，其余内容和注释原样保留。
pub fn set_autostart(path: &Path, enabled: bool) -> Result<(), String> {
    let text = read_config_text(path)?;
    let updated = set_autostart_text(&text, enabled);

    // 写回是按行改原文：落盘前确认结果仍可解析、且这一项确实是目标值。
    // 定位不到键时会追加一行，那样要么出现重复键、要么值没变，都能在这里拦下。
    let parsed =
        parse(&updated).map_err(|error| format!("改写开机启动设置后配置无法解析: {error}"))?;
    if parsed.autostart != enabled {
        return Err("未找到可改写的顶层 autostart 键，配置未改动".to_string());
    }

    // 先写临时文件再替换：中途失败时原配置仍然完整
    let temp = path.with_extension("toml.tmp");
    fs::write(&temp, updated).map_err(|e| format!("写入配置失败: {e}"))?;
    fs::rename(&temp, path).map_err(|e| format!("替换配置失败: {e}"))
}

/// 把文本里顶层的 autostart 改成给定值；没有这一行就插到第一个表定义之前。
/// 只认行首，注释里出现的 autostart 字面量不受影响。
pub fn set_autostart_text(text: &str, enabled: bool) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let value = format!("autostart = {}", if enabled { "true" } else { "false" });

    let table_start = text
        .split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .find(|(_, line)| line.trim_start().starts_with('['))
        .map(|(start, _)| start)
        .unwrap_or(text.len());

    let head = &text[..table_start];
    let rest = &text[table_start..];

    let mut out = String::with_capacity(text.len() + 32);
    let mut replaced = false;

    for line in head.split_inclusive('\n') {
        match autostart_indent(line) {
            Some(indent) if !replaced => {
                out.push_str(indent);
                out.push_str(&value);
                out.push_str(newline);
                replaced = true;
            }
            _ => out.push_str(line),
        }
    }

    if !replaced {
        if !out.is_empty() && !out.ends_with(newline) {
            out.push_str(newline);
        }
        out.push_str(&value);
        out.push_str(newline);
    }

    out.push_str(rest);
    out
}

/// 判断一行是不是顶层 autostart 键，是则返回缩进。
fn autostart_indent(line: &str) -> Option<&str> {
    let body = line.trim_end_matches(['\r', '\n']);
    let trimmed = body.trim_start_matches([' ', '\t']);
    if !is_autostart_key(trimmed) {
        return None;
    }

    Some(&body[..body.len() - trimmed.len()])
}

/// 行首是不是完整的 autostart 键：裸键与带引号的键等价，`autostart_x` 这类不算。
fn is_autostart_key(text: &str) -> bool {
    for form in ["autostart", "\"autostart\"", "'autostart'"] {
        if let Some(rest) = text.strip_prefix(form)
            && rest.trim_start_matches([' ', '\t']).starts_with('=')
        {
            return true;
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_template_deserializes() {
        let config = parse(DEFAULT_TEMPLATE).unwrap();
        assert!(!config.autostart);
        assert_eq!(config.upcoming, 10);
        assert_eq!(config.notify_if_not, vec![0]);
        assert_eq!(config.tasks.len(), 1);
        assert_eq!(config.tasks[0].name, "example");
        assert!(!config.tasks[0].enabled);
        assert_eq!(config.tasks[0].overlap, "skip");
    }

    #[test]
    fn autostart_is_read_from_the_file() {
        let config = parse(
            "autostart = true\n[[tasks]]\nname = \"a\"\ncommand = \"x\"\ncron = \"0 * * * * *\"\n",
        )
        .unwrap();
        assert!(config.autostart);
    }

    #[test]
    fn unknown_top_level_key_is_rejected() {
        let err = parse("autostrat = true\n").unwrap_err();
        assert!(err.contains("顶层有未知的键") && err.contains("autostrat"));
    }

    #[test]
    fn unknown_task_key_is_rejected() {
        let err = parse("[[tasks]]\nname = \"a\"\nenabeld = false\n").unwrap_err();
        assert!(err.contains("enabeld"));
    }

    #[test]
    fn task_lists_override_top_level() {
        let config = parse(
            "notify_if = [1]\nnotify_if_not = [2]\n[[tasks]]\nname = \"a\"\nnotify_if = []\n",
        )
        .unwrap();
        assert_eq!(config.tasks[0].notify_if, Some(vec![]));
        assert_eq!(config.tasks[0].notify_if_not, None);
    }

    #[test]
    fn set_autostart_text_replaces_the_existing_line() {
        let updated = set_autostart_text("autostart = false\n[[tasks]]\n", true);
        assert_eq!(updated, "autostart = true\n[[tasks]]\n");
    }

    #[test]
    fn set_autostart_text_keeps_indentation() {
        let updated = set_autostart_text("  autostart = false\n[[tasks]]\n", true);
        assert_eq!(updated, "  autostart = true\n[[tasks]]\n");
    }

    #[test]
    fn set_autostart_text_inserts_before_the_first_table() {
        let updated = set_autostart_text("# 头部注释\n\n[[tasks]]\nname = \"a\"\n", true);
        assert_eq!(
            updated,
            "# 头部注释\n\nautostart = true\n[[tasks]]\nname = \"a\"\n"
        );
    }

    #[test]
    fn set_autostart_text_appends_when_there_is_no_table() {
        let updated = set_autostart_text("upcoming = 5", false);
        assert_eq!(updated, "upcoming = 5\nautostart = false\n");
    }

    #[test]
    fn set_autostart_text_ignores_commented_lines() {
        let updated = set_autostart_text("# autostart = false\n\n[[tasks]]\n", true);
        assert!(updated.contains("# autostart = false"));
        assert!(updated.contains("\nautostart = true\n[[tasks]]\n"));
    }

    #[test]
    fn set_autostart_text_keeps_crlf() {
        let updated = set_autostart_text("autostart = false\r\n[[tasks]]\r\n", true);
        assert_eq!(updated, "autostart = true\r\n[[tasks]]\r\n");
    }

    #[test]
    fn set_autostart_text_is_idempotent() {
        let once = set_autostart_text("[[tasks]]\n", true);
        let twice = set_autostart_text(&once, true);
        assert_eq!(once, twice);
    }

    #[test]
    fn set_autostart_text_matches_quoted_keys() {
        assert_eq!(
            set_autostart_text("\"autostart\" = false\n[[tasks]]\n", true),
            "autostart = true\n[[tasks]]\n"
        );
        assert_eq!(
            set_autostart_text("'autostart'= true\n[[tasks]]\n", false),
            "autostart = false\n[[tasks]]\n"
        );
    }

    #[test]
    fn set_autostart_text_ignores_longer_keys() {
        let updated = set_autostart_text("autostart_extra = 1\n[[tasks]]\n", true);
        assert_eq!(
            updated,
            "autostart_extra = 1\nautostart = true\n[[tasks]]\n"
        );
    }

    #[test]
    fn set_autostart_keeps_the_file_parseable_for_every_key_form() {
        let dir = std::env::temp_dir().join(format!("cronlet-config-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");

        for key in ["autostart", "\"autostart\"", "'autostart'"] {
            fs::write(
                &path,
                format!("{key} = false\n[[tasks]]\nname = \"a\"\ncommand = \"x\"\n"),
            )
            .unwrap();

            set_autostart(&path, true).unwrap();

            let config = parse(&read_config_text(&path).unwrap()).unwrap();
            assert!(config.autostart, "{key} 写回后没有生效");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn template_ends_without_a_trailing_newline() {
        // 与 .NET 版写出的模板逐字节一致
        assert!(!DEFAULT_TEMPLATE.ends_with('\n'));
    }

    #[test]
    fn decodes_utf16_with_bom() {
        let text = "autostart = true\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }

        assert_eq!(decode(&bytes).unwrap(), text);
    }

    #[test]
    fn rejects_bytes_that_are_neither_utf8_nor_utf16() {
        assert!(decode(&[0xFF]).is_err());
        assert!(decode(&[0xFF, 0xFE, 0x41]).is_err());
    }
}
