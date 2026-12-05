//! 端到端：调度线程按 cron 派发真实命令，输出落到 JSONL。

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cronlet::config::{RunnerConfig, TaskConfig};
use cronlet::log::Log;
use cronlet::scheduler::Scheduler;

fn task(name: &str, command: &str, cron: &str) -> TaskConfig {
    TaskConfig {
        name: name.to_string(),
        enabled: true,
        command: command.to_string(),
        cron: cron.to_string(),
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

fn scratch(tag: &str) -> std::path::PathBuf {
    let base = std::env::temp_dir().join(format!("cronlet-it-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    base
}

#[test]
fn run_now_starts_the_task_and_writes_its_output() {
    let base = scratch("runnow");
    let config = RunnerConfig {
        tasks: vec![task("hello", "echo hello", "0 * * * * *")],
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
fn scheduler_fires_on_the_cron_schedule() {
    let base = scratch("schedule");
    let config = RunnerConfig {
        // 每秒触发，测试不用等整分钟
        tasks: vec![task("tick", "echo tick", "*/1 * * * * *")],
        ..RunnerConfig::default()
    };

    let log = Arc::new(Log::new(base.join("logs")));
    let scheduler = Scheduler::new(config, log, base.clone());
    scheduler.start();

    let found = wait_for(
        &base.join("logs").join("task-tick.jsonl"),
        "\"line\":\"tick\"",
    );
    scheduler.stop();

    assert!(found, "调度没有按 cron 触发");

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn run_now_reports_an_unknown_task() {
    let base = scratch("unknown");
    let config = RunnerConfig {
        tasks: vec![task("hello", "echo hello", "0 * * * * *")],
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

/// 跑一次必然超时的任务，返回 task-end 那一行。
fn timeout_exit(tag: &str, command: &str) -> String {
    let base = scratch(tag);
    // 一年才触发一次，测试期间只会有 run_now 这一次运行
    let mut slow = task("slow", command, "0 0 0 1 1 *");
    slow.timeout = 1;

    let config = RunnerConfig {
        tasks: vec![slow],
        ..RunnerConfig::default()
    };
    let log = Arc::new(Log::new(base.join("logs")));
    let scheduler = Scheduler::new(config, log, base.clone());

    let result = scheduler.run_now("slow");
    assert!(result.started, "{}", result.message);

    let runner = base.join("logs").join("runner.jsonl");
    let found = wait_for(&runner, "\"event\":\"task-end\"");
    scheduler.stop();

    let text = std::fs::read_to_string(&runner).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&base);
    assert!(found, "没有等到 task-end");

    text.lines()
        .find(|line| line.contains("\"event\":\"task-end\""))
        .unwrap_or_default()
        .to_string()
}

#[test]
fn a_launcher_that_exits_early_still_reports_the_timeout() {
    // 外层 cmd 立刻以 0 退出，ping 继续占着 stdout：超时不能沿用那个 0
    let ended = timeout_exit("timeout-launcher", "start /b ping -n 5 127.0.0.1");

    assert!(ended.contains("\"timeout\":true"), "{ended}");
    assert!(ended.contains("\"exit\":-1"), "{ended}");
}

#[test]
fn a_launcher_still_running_times_out_as_minus_one() {
    let ended = timeout_exit("timeout-running", "ping -n 5 127.0.0.1");

    assert!(ended.contains("\"timeout\":true"), "{ended}");
    assert!(ended.contains("\"exit\":-1"), "{ended}");
}
