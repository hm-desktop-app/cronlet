use std::cell::Cell;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, TimeZone, Utc};
use cronlet::{config, cron_expr, log::Log, scheduler::Scheduler, validate};

fn main() {
    let arg = std::env::args_os()
        .nth(1)
        .expect("scratch directory or --hold-output");
    if arg == "--hold-output" {
        println!("descendant-ready");
        thread::sleep(Duration::from_secs(6));
        return;
    }

    let scratch = Path::new(&arg);
    probe_autostart(scratch);
    probe_timeout(scratch);
    probe_fallback();
}

fn probe_autostart(scratch: &Path) {
    let path = scratch.join("quoted-key.toml");
    fs::write(&path, "\"autostart\" = false\n").unwrap();
    let initial = config::load_or_create(&path).unwrap();
    validate::validate(&initial).unwrap();
    assert!(!initial.autostart);

    config::set_autostart(&path, true).unwrap();
    let changed = fs::read_to_string(&path).unwrap();
    let error = config::load_or_create(&path).unwrap_err();
    assert!(error.contains("duplicate"), "{error}");
    println!("autostart wrote {changed:?}; reload error: {error}");
}

fn probe_timeout(scratch: &Path) {
    let exe = std::env::current_exe().unwrap();
    let config = config::RunnerConfig {
        tasks: vec![config::TaskConfig {
            name: "late-output".to_string(),
            enabled: true,
            command: format!(
                r#"start "" /b "{}" --hold-output & exit /b 0"#,
                exe.display()
            ),
            cron: "0 0 0 * * *".to_string(),
            jitter: 0,
            timeout: 2,
            overlap: "skip".to_string(),
            cwd: None,
            notify_if: None,
            notify_if_not: None,
        }],
        ..config::RunnerConfig::default()
    };
    validate::validate(&config).unwrap();
    let logs = scratch.join("logs");
    let scheduler = Scheduler::new(config, Arc::new(Log::new(&logs)), scratch.to_path_buf());
    let notifications = Arc::new(AtomicUsize::new(0));
    let counter = notifications.clone();
    scheduler.set_notification_sink(Arc::new(move |_| {
        counter.fetch_add(1, Ordering::Relaxed);
    }));
    let result = scheduler.run_now("late-output");
    assert!(result.started, "{}", result.message);

    let path = logs.join("runner.jsonl");
    let deadline = Instant::now() + Duration::from_secs(10);
    let ended = loop {
        let text = fs::read_to_string(&path).unwrap_or_default();
        if let Some(line) = text
            .lines()
            .find(|line| line.contains(r#""event":"task-end""#))
        {
            break line.to_string();
        }
        assert!(Instant::now() < deadline, "task did not finish: {text}");
        thread::sleep(Duration::from_millis(25));
    };
    thread::sleep(Duration::from_millis(100));
    scheduler.stop();
    let output = fs::read_to_string(logs.join("task-late-output.jsonl")).unwrap();
    assert!(output.contains("descendant-ready"), "{output}");
    assert!(ended.contains(r#""exit":0,"timeout":true"#), "{ended}");
    assert_eq!(notifications.load(Ordering::Relaxed), 0);
    println!("pipe timeout: {ended}; notifications=0");
}

thread_local! {
    static LOCAL_LOOKUPS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone)]
struct Pacific;

fn utc(hour: u32, min: u32, sec: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 1, hour, min, sec).unwrap()
}

impl TimeZone for Pacific {
    type Offset = FixedOffset;

    fn from_offset(_: &Self::Offset) -> Self {
        Self
    }

    fn offset_from_local_date(&self, local: &NaiveDate) -> LocalResult<Self::Offset> {
        self.offset_from_local_datetime(&local.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_local_datetime(&self, local: &NaiveDateTime) -> LocalResult<Self::Offset> {
        LOCAL_LOOKUPS.with(|count| count.set(count.get() + 1));
        let standard = FixedOffset::west_opt(8 * 3600).unwrap();
        let daylight = FixedOffset::west_opt(7 * 3600).unwrap();
        match (
            self.offset_from_utc_datetime(&(*local - daylight)) == daylight,
            self.offset_from_utc_datetime(&(*local - standard)) == standard,
        ) {
            (true, true) => LocalResult::Ambiguous(daylight, standard),
            (true, false) => LocalResult::Single(daylight),
            (false, true) => LocalResult::Single(standard),
            (false, false) => LocalResult::None,
        }
    }

    fn offset_from_utc_date(&self, utc: &NaiveDate) -> Self::Offset {
        self.offset_from_utc_datetime(&utc.and_hms_opt(0, 0, 0).unwrap())
    }

    fn offset_from_utc_datetime(&self, instant: &NaiveDateTime) -> Self::Offset {
        let hours = if *instant < utc(9, 0, 0).naive_utc() {
            7
        } else {
            8
        };
        FixedOffset::west_opt(hours * 3600).unwrap()
    }
}

fn probe_fallback() {
    let zone = Pacific;
    let cases = [
        ("* * * * * *", utc(8, 0, 0), 1),
        ("* * * * * *", utc(9, 0, 0), 3600),
        ("0 30 1 * * *", utc(9, 0, 0), 1801),
    ];
    for (expression, from, expected_lookups) in cases {
        LOCAL_LOOKUPS.with(|count| count.set(0));
        let schedule = cron_expr::parse(expression).unwrap();
        let next = cron_expr::next_after_in(&schedule, from, &zone).unwrap();
        let lookups = LOCAL_LOOKUPS.with(Cell::get);
        println!("{expression} from {from} -> {next}, local lookups={lookups}");
        assert!(next > from);
        assert_eq!(lookups, expected_lookups);
    }
}
