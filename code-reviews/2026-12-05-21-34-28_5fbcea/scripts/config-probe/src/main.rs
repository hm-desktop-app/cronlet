//! 用 cronlet 库本身校验 config.toml：与 main.rs 的启动路径相同，
//! 但不启动调度器、不碰注册表、不派发任务。
use cronlet::config;
use cronlet::cron_expr;
use std::path::Path;
use std::time::Instant;

fn main() {
    let path = std::env::args().nth(1).expect("usage: config-probe <config.toml>");
    let started = Instant::now();
    let outcome = config::load_or_create(Path::new(&path))
        .and_then(|config| cronlet::validate::validate(&config).map(|_| config));
    let elapsed = started.elapsed();

    match outcome {
        Ok(config) => {
            let enabled = config.tasks.iter().filter(|task| task.enabled).count();
            println!(
                "OK\ttasks={}\tenabled={}\tupcoming={}\tautostart={}\t{}us",
                config.tasks.len(),
                enabled,
                config.upcoming,
                config.autostart,
                elapsed.as_micros()
            );

            for task in config.tasks.iter().filter(|task| task.enabled) {
                let schedule = cron_expr::parse(&task.cron).unwrap();
                let next = cron_expr::next_after(&schedule, chrono::Utc::now());
                match next {
                    Some(when) => println!(
                        "  next\t{}\t{}\t{}us",
                        task.name,
                        when.format("%Y-%m-%dT%H:%M:%SZ"),
                        elapsed.as_micros()
                    ),
                    None => println!("  next\t{}\tNONE", task.name),
                }
            }
        }
        Err(error) => println!("ERR\t{}\t{}us", error, elapsed.as_micros()),
    }
}
