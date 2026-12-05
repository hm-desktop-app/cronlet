//! 配置校验。命令本身交给 cmd 执行，这里不预检任务能不能跑起来。

use crate::config::{RunnerConfig, TaskConfig};
use crate::cron_expr;
use chrono::Utc;
use std::path::Path;

/// timeout 上限：计时器能表达的延迟约 49.7 天，这里留足余量取 30 天。
pub const MAX_TIMEOUT_SECONDS: i32 = 30 * 24 * 60 * 60;

/// 任务名同时是日志文件名的组成部分，因此限制长度。
pub const MAX_NAME_LENGTH: usize = 128;

pub fn validate(config: &RunnerConfig) -> Result<(), String> {
    if config.upcoming < 1 {
        return Err("upcoming 必须大于 0".to_string());
    }

    let mut names: Vec<&str> = Vec::new();

    for task in &config.tasks {
        validate_task(task, &mut names)?;
    }

    Ok(())
}

fn validate_task<'a>(task: &'a TaskConfig, names: &mut Vec<&'a str>) -> Result<(), String> {
    let label = if task.name.trim().is_empty() {
        "(未命名)".to_string()
    } else {
        task.name.clone()
    };

    if task.name.trim().is_empty() {
        return Err("存在没有 name 的任务".to_string());
    }

    if !is_valid_name(&task.name) {
        return Err(format!(
            "任务 {label}: name 只能包含 A-Z、a-z、0-9、下划线和短横线，长度 1-{MAX_NAME_LENGTH}"
        ));
    }

    if names
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&task.name))
    {
        return Err(format!("任务名称重复: {}", task.name));
    }
    names.push(task.name.as_str());

    if task.command.trim().is_empty() {
        return Err(format!("任务 {label}: command 不能为空"));
    }

    if task.jitter < 0 {
        return Err(format!("任务 {label}: jitter 不能为负"));
    }

    if task.timeout < 0 {
        return Err(format!("任务 {label}: timeout 不能为负"));
    }

    if task.timeout > MAX_TIMEOUT_SECONDS {
        return Err(format!(
            "任务 {label}: timeout 不能超过 {MAX_TIMEOUT_SECONDS}s（30 天）"
        ));
    }

    if !matches!(task.overlap.as_str(), "skip" | "kill" | "queue") {
        return Err(format!("任务 {label}: overlap 只能是 skip / kill / queue"));
    }

    if let Some(cwd) = &task.cwd
        && !cwd.trim().is_empty()
        && !Path::new(cwd).is_dir()
    {
        return Err(format!("任务 {label}: 工作目录不存在: {cwd}"));
    }

    let schedule =
        cron_expr::parse(&task.cron).map_err(|error| format!("任务 {label}: {error}"))?;

    // 语法合法但永远不触发的表达式（例如 2 月 31 日）在这里就拦掉
    if task.enabled && cron_expr::next_after(&schedule, Utc::now()).is_none() {
        return Err(format!("任务 {label}: cron 永远不会触发 ({})", task.cron));
    }

    Ok(())
}

/// 任务名直接拼进日志文件名，所以只允许不会引入路径语义的字符。
fn is_valid_name(name: &str) -> bool {
    let count = name.chars().count();
    if count == 0 || count > MAX_NAME_LENGTH {
        return false;
    }

    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{RunnerConfig, TaskConfig};

    fn task(name: &str, cron: &str) -> TaskConfig {
        TaskConfig {
            name: name.to_string(),
            enabled: true,
            command: "echo hi".to_string(),
            cron: cron.to_string(),
            jitter: 0,
            timeout: 0,
            overlap: "skip".to_string(),
            cwd: None,
            notify_if: None,
            notify_if_not: None,
        }
    }

    fn config(tasks: Vec<TaskConfig>) -> RunnerConfig {
        RunnerConfig {
            tasks,
            ..RunnerConfig::default()
        }
    }

    #[test]
    fn accepts_a_valid_task() {
        assert!(validate(&config(vec![task("a-1", "0 */5 * * * *")])).is_ok());
    }

    #[test]
    fn rejects_upcoming_below_one() {
        let mut cfg = config(vec![]);
        cfg.upcoming = 0;
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn rejects_missing_name() {
        assert!(validate(&config(vec![task("  ", "0 */5 * * * *")])).is_err());
    }

    #[test]
    fn rejects_bad_name_characters() {
        assert!(validate(&config(vec![task("a b", "0 */5 * * * *")])).is_err());
        assert!(validate(&config(vec![task("a/b", "0 */5 * * * *")])).is_err());
    }

    #[test]
    fn rejects_duplicate_names_case_insensitively() {
        let err = validate(&config(vec![
            task("Abc", "0 * * * * *"),
            task("abc", "0 * * * * *"),
        ]))
        .unwrap_err();
        assert!(err.contains("重复"));
    }

    #[test]
    fn rejects_empty_command() {
        let mut t = task("a", "0 * * * * *");
        t.command = "  ".to_string();
        assert!(validate(&config(vec![t])).is_err());
    }

    #[test]
    fn rejects_negative_jitter_and_timeout() {
        let mut t = task("a", "0 * * * * *");
        t.jitter = -1;
        assert!(validate(&config(vec![t])).is_err());

        let mut t = task("a", "0 * * * * *");
        t.timeout = -1;
        assert!(validate(&config(vec![t])).is_err());
    }

    #[test]
    fn rejects_timeout_over_thirty_days() {
        let mut t = task("a", "0 * * * * *");
        t.timeout = MAX_TIMEOUT_SECONDS + 1;
        assert!(validate(&config(vec![t])).is_err());

        let mut t = task("a", "0 * * * * *");
        t.timeout = MAX_TIMEOUT_SECONDS;
        assert!(validate(&config(vec![t])).is_ok());
    }

    #[test]
    fn rejects_unknown_overlap() {
        let mut t = task("a", "0 * * * * *");
        t.overlap = "restart".to_string();
        assert!(validate(&config(vec![t])).is_err());
    }

    #[test]
    fn rejects_missing_cwd() {
        let mut t = task("a", "0 * * * * *");
        t.cwd = Some("S:\\definitely\\missing\\dir".to_string());
        assert!(validate(&config(vec![t])).is_err());
    }

    #[test]
    fn rejects_bad_cron() {
        assert!(validate(&config(vec![task("a", "not a cron")])).is_err());
    }

    #[test]
    fn rejects_impossible_cron_when_enabled() {
        assert!(validate(&config(vec![task("a", "0 0 0 31 2 *")])).is_err());

        let mut t = task("a", "0 0 0 31 2 *");
        t.enabled = false;
        assert!(validate(&config(vec![t])).is_ok());
    }
}
