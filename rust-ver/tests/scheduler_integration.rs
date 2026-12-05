//! 端到端跑一次真实任务：启动 cmd、输出落盘、日志收尾。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cronlet::config::{RunnerConfig, TaskConfig};
use cronlet::log::Log;
use cronlet::scheduler::Scheduler;

fn task(name: &str, command: &str) -> TaskConfig {
    TaskConfig {
        name: name.to_string(),
        enabled: true,
        command: command.to_string(),
        // 计划触发用不到：这里只验证运行路径，cron 时间由单元测试覆盖
        cron: "* * * * *".to_string(),
        jitter: 0,
        timeout: 10,
        overlap: "skip".to_string(),
        cwd: None,
        notify_if: None,
        notify_if_not: None,
    }
}

fn wait_for(path: &Path, needle: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(15);

    while Instant::now() < deadline {
        if std::fs::read_to_string(path).is_ok_and(|text| text.contains(needle)) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    false
}

#[test]
fn run_now_starts_the_task_and_writes_its_output() {
    let base = std::env::temp_dir().join(format!("cronlet-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let config = RunnerConfig {
        tasks: vec![task("hello", "echo hello")],
        ..RunnerConfig::default()
    };

    let log = Arc::new(Log::new(base.join("logs")));
    let scheduler = Scheduler::new(config, log, base.clone());

    let result = scheduler.run_now("hello");
    assert!(result.started, "{}", result.message);

    let logs = base.join("logs");
    let found = wait_for(&logs.join("task-hello.jsonl"), "\"line\":\"hello\"");
    let ended = wait_for(&logs.join("runner.jsonl"), "\"event\":\"task-end\"");

    scheduler.stop();

    assert!(found, "任务输出没有落盘");
    assert!(ended, "没有等到 task-end");

    let runner = std::fs::read_to_string(logs.join("runner.jsonl")).unwrap();
    assert!(runner.contains("\"event\":\"run-now\",\"task\":\"hello\",\"started\":true}"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn run_now_reports_an_unknown_task() {
    let base = std::env::temp_dir().join(format!("cronlet-it-unknown-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let config = RunnerConfig {
        tasks: vec![task("hello", "echo hello")],
        ..RunnerConfig::default()
    };

    let log = Arc::new(Log::new(base.join("logs")));
    let scheduler = Scheduler::new(config, log, base.clone());

    let result = scheduler.run_now("missing");
    scheduler.stop();

    assert!(!result.started);
    assert!(result.message.contains("不存在"));

    let _ = std::fs::remove_dir_all(&base);
}
