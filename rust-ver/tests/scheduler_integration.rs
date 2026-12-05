//! 端到端跑一次真实任务：调度、启动 cmd、输出落盘。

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

#[test]
fn runs_a_task_and_writes_its_output() {
    let base = std::env::temp_dir().join(format!("cronlet-it-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    let config = RunnerConfig {
        // 6 段表达式的秒字段，1 秒触发一次，测试不用等整分钟
        tasks: vec![task("hello", "echo hello", "*/1 * * * * *")],
        ..RunnerConfig::default()
    };

    let log = Arc::new(Log::new(base.join("logs")));
    let scheduler = Scheduler::new(config, log, base.clone());
    scheduler.start();

    let output = base.join("logs").join("task-hello.jsonl");
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut found = false;

    while Instant::now() < deadline {
        if std::fs::read_to_string(&output).is_ok_and(|text| text.contains("\"line\":\"hello\"")) {
            found = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    scheduler.stop();
    let _ = std::fs::remove_dir_all(&base);

    assert!(found, "任务输出没有落盘");
}
