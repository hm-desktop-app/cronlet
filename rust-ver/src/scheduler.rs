//! 调度器：每个启用的任务算出下一次 cron 时间 + jitter 后入优先队列；
//! 循环睡到最近到期时间，执行到期任务，再排下一次。
//!
//! 并发模型：所有调度状态（队列、配置、运行计数、补跑、重载与停止标志）只由一把
//! Mutex 保护。锁内只做状态变更；进程启动、等待与日志写入都在锁外完成。

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::atomic::Ordering as AtomicOrdering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};

use crate::config::{RunnerConfig, TaskConfig};
use crate::cron::CronExpr;
use crate::job::ChildJob;
use crate::log::{Log, Value};
use crate::process;

/// 一次计划触发：任务名与 UTC 时间。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpcomingItem {
    pub task: String,
    pub when: DateTime<Utc>,
}

/// 一次需要告诉用户的运行结果。
#[derive(Clone, Debug)]
pub struct Notification {
    pub task: String,
    pub exit: i32,
    pub timed_out: bool,
}

#[derive(Clone, Debug)]
pub struct RunNowResult {
    pub started: bool,
    pub message: String,
}

pub struct Scheduler {
    inner: Arc<Mutex<Inner>>,
    cond: Arc<Condvar>,
    log: Arc<Log>,
    base: PathBuf,
    sink: Mutex<Option<NotificationSink>>,
}

struct Inner {
    config: RunnerConfig,
    tasks: Vec<Arc<TaskConfig>>,
    queue: BinaryHeap<Reverse<Scheduled>>,
    states: HashMap<usize, TaskState>,
    deferred: HashSet<usize>,
    running_refs: Vec<Arc<TaskConfig>>,
    running: usize,
    run_seq: u64,
    reloading: bool,
    stop: bool,
}

#[derive(Default)]
struct TaskState {
    running: bool,
    pending: bool,
    run_id: u64,
    last_exit: Option<i32>,
    job: Option<Arc<ChildJob>>,
    pid: Option<u32>,
}

#[derive(Clone)]
struct Scheduled {
    when: DateTime<Utc>,
    seq: u64,
    task: Arc<TaskConfig>,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        self.when == other.when && self.seq == other.seq
    }
}

impl Eq for Scheduled {}

impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Scheduled {
    fn cmp(&self, other: &Self) -> Ordering {
        self.when.cmp(&other.when).then(self.seq.cmp(&other.seq))
    }
}

/// 托盘就绪后接上的通知回调。
pub type NotificationSink = Arc<dyn Fn(Notification) + Send + Sync>;

/// 派发一个任务的结果。
enum Fire {
    Started {
        run_id: u64,
        policy: Option<&'static str>,
    },
    Overlap(&'static str),
}

impl Scheduler {
    pub fn new(config: RunnerConfig, log: Arc<Log>, base: PathBuf) -> Arc<Self> {
        let tasks: Vec<Arc<TaskConfig>> = config.tasks.iter().cloned().map(Arc::new).collect();

        Arc::new(Scheduler {
            inner: Arc::new(Mutex::new(Inner {
                config,
                tasks,
                queue: BinaryHeap::new(),
                states: HashMap::new(),
                deferred: HashSet::new(),
                running_refs: Vec::new(),
                running: 0,
                run_seq: 0,
                reloading: false,
                stop: false,
            })),
            cond: Arc::new(Condvar::new()),
            log,
            base,
            sink: Mutex::new(None),
        })
    }

    /// 托盘就绪后接上通知回调；headless 下保持为空。
    pub fn set_notification_sink(&self, sink: NotificationSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    /// 启动调度：初始入队在返回前完成，后台循环只消费队列。
    pub fn start(self: &Arc<Self>) {
        {
            let mut inner = self.inner.lock().unwrap();
            let tasks: Vec<Arc<TaskConfig>> = inner.tasks.clone();
            for task in tasks {
                if task.enabled {
                    enqueue_locked(&mut inner, &task, &self.log);
                }
            }
        }

        let this = Arc::clone(self);
        thread::spawn(move || this.loop_thread());
    }

    /// 停止调度：先置停止标志，再结束所有正在运行的进程组。
    pub fn stop(&self) {
        let jobs = {
            let mut inner = self.inner.lock().unwrap();
            inner.stop = true;
            inner
                .states
                .values()
                .filter_map(|state| state.job.clone())
                .collect::<Vec<_>>()
        };

        self.cond.notify_all();

        // Job 先终止：它覆盖已经脱离父进程的后代
        for job in jobs {
            job.terminate();
        }
    }

    /// 运行期重载：暂停派发，等所有任务结束（最多 30 秒），再原子替换配置并重排。
    pub fn reload(self: &Arc<Self>, new_config: RunnerConfig) -> Result<(), String> {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.reloading = true;
        }
        self.cond.notify_all();

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut inner = self.inner.lock().unwrap();

        while inner.running > 0 {
            let now = Instant::now();
            if now >= deadline {
                let started = restore_deferred(&mut inner, &self.log);
                inner.reloading = false;
                drop(inner);
                self.cond.notify_all();

                for (task, run_id) in started {
                    self.spawn_run(task, run_id, None);
                }

                return Err("等待当前任务结束超时（30s），已放弃重载".to_string());
            }

            let (guard, _) = self.cond.wait_timeout(inner, deadline - now).unwrap();
            inner = guard;
        }

        inner.tasks = new_config.tasks.iter().cloned().map(Arc::new).collect();
        inner.config = new_config;
        inner.states.clear();
        inner.queue.clear();
        inner.deferred.clear();

        let tasks: Vec<Arc<TaskConfig>> = inner.tasks.clone();
        for task in tasks {
            if task.enabled {
                enqueue_locked(&mut inner, &task, &self.log);
            }
        }

        inner.reloading = false;
        drop(inner);
        self.cond.notify_all();

        Ok(())
    }

    /// 队列里各任务的下次触发（含 jitter），按时间升序取前 upcoming 条。
    pub fn upcoming(&self) -> Vec<UpcomingItem> {
        let inner = self.inner.lock().unwrap();
        let count = inner.config.upcoming.max(0) as usize;

        let mut items: Vec<UpcomingItem> = inner
            .queue
            .iter()
            .map(|Reverse(scheduled)| UpcomingItem {
                task: scheduled.task.name.clone(),
                when: scheduled.when,
            })
            .collect();

        items.sort_by_key(|item| item.when);
        items.truncate(count);
        items
    }

    /// 立即触发一个任务，不改动队列里的计划时间。
    pub fn run_now(self: &Arc<Self>, name: &str) -> RunNowResult {
        let (tx, rx) = mpsc::channel();
        let plan: Option<(Arc<TaskConfig>, u64, Option<&'static str>)>;

        {
            let mut inner = self.inner.lock().unwrap();

            if inner.stop {
                return RunNowResult {
                    started: false,
                    message: "程序正在退出，未执行".to_string(),
                };
            }
            if inner.reloading {
                return RunNowResult {
                    started: false,
                    message: "配置正在重载，未执行".to_string(),
                };
            }

            let task = inner
                .tasks
                .iter()
                .find(|task| task.name == name && task.enabled)
                .cloned();

            let Some(task) = task else {
                return RunNowResult {
                    started: false,
                    message: format!("任务 {name} 不存在或已禁用"),
                };
            };

            match fire_locked(&mut inner, &task) {
                Fire::Overlap("queue") => {
                    return RunNowResult {
                        started: false,
                        message: format!("{name} 还在运行，已排队等本次结束后再跑"),
                    };
                }
                Fire::Overlap(_) => {
                    return RunNowResult {
                        started: false,
                        message: format!("{name} 还在运行，本次跳过"),
                    };
                }
                Fire::Started { run_id, policy } => {
                    plan = Some((task, run_id, policy));
                }
            }
        }

        if let Some((task, run_id, policy)) = plan {
            self.spawn_run(task, run_id, Some(tx));

            if let Some(policy) = policy {
                self.log.event(
                    "overlap",
                    &[("task", Value::Str(name)), ("policy", Value::Str(policy))],
                );
            }
            self.log.event(
                "run-now",
                &[("task", Value::Str(name)), ("started", Value::Bool(true))],
            );

            // 启动在子线程里完成：等它有界时间，否则 pwsh 起不来时仍会报"已启动"
            return match rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ok(())) => RunNowResult {
                    started: true,
                    message: format!("已启动 {name}"),
                },
                Ok(Err(error)) => RunNowResult {
                    started: false,
                    message: format!("启动 {name} 失败：{error}"),
                },
                Err(_) => RunNowResult {
                    started: true,
                    message: format!("已启动 {name}"),
                },
            };
        }

        RunNowResult {
            started: false,
            message: "未执行".to_string(),
        }
    }

    fn loop_thread(self: Arc<Self>) {
        let mut inner = self.inner.lock().unwrap();

        loop {
            if inner.stop {
                return;
            }

            let next = if inner.reloading {
                None
            } else {
                inner.queue.peek().map(|Reverse(s)| s.when)
            };

            match next {
                None => {
                    let wait = Duration::from_millis(if inner.reloading { 200 } else { 30_000 });
                    let (guard, _) = self.cond.wait_timeout(inner, wait).unwrap();
                    inner = guard;
                }
                Some(when) => {
                    let now = Utc::now();
                    if when <= now {
                        self.dispatch(&mut inner);
                    } else {
                        let delay = (when - now)
                            .to_std()
                            .unwrap_or(Duration::ZERO)
                            .min(Duration::from_secs(60));
                        let (guard, _) = self.cond.wait_timeout(inner, delay).unwrap();
                        inner = guard;
                    }
                }
            }
        }
    }

    /// 所有到期任务一次性派发；启动线程在锁外创建。
    fn dispatch(self: &Arc<Self>, inner: &mut MutexGuard<'_, Inner>) {
        let mut plans: Vec<(Arc<TaskConfig>, u64, Option<&'static str>)> = Vec::new();

        while !inner.stop && !inner.reloading {
            let due = inner.queue.peek().map(|Reverse(s)| s.when);
            let Some(when) = due else { break };
            if when > Utc::now() {
                break;
            }

            let Reverse(scheduled) = inner.queue.pop().unwrap();
            let task = scheduled.task;

            match fire_locked(inner, &task) {
                Fire::Started { run_id, policy } => plans.push((task.clone(), run_id, policy)),
                Fire::Overlap(policy) => {
                    self.log.event(
                        "overlap",
                        &[
                            ("task", Value::Str(&task.name)),
                            ("policy", Value::Str(policy)),
                        ],
                    );
                }
            }

            if task.enabled {
                enqueue_locked(inner, &task, &self.log);
            }
        }

        for (task, run_id, policy) in plans {
            if let Some(policy) = policy {
                self.log.event(
                    "overlap",
                    &[
                        ("task", Value::Str(&task.name)),
                        ("policy", Value::Str(policy)),
                    ],
                );
            }
            self.spawn_run(task, run_id, None);
        }
    }

    fn spawn_run(
        self: &Arc<Self>,
        task: Arc<TaskConfig>,
        run_id: u64,
        startup: Option<Sender<Result<(), String>>>,
    ) {
        let this = Arc::clone(self);
        thread::spawn(move || this.run_task(task, run_id, startup));
    }

    fn run_task(
        self: &Arc<Self>,
        task: Arc<TaskConfig>,
        run_id: u64,
        startup: Option<Sender<Result<(), String>>>,
    ) {
        let started = Instant::now();
        let key = key_of(&task);
        let mut exit_code = -1;
        let mut timed_out = false;

        let job = match ChildJob::create() {
            Ok(job) => Some(Arc::new(job)),
            Err(error) => {
                self.log.event(
                    "job-create-failed",
                    &[
                        ("task", Value::Str(&task.name)),
                        ("error", Value::Str(&error)),
                    ],
                );
                None
            }
        };

        let cwd = task
            .cwd
            .as_deref()
            .filter(|cwd| !cwd.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| self.base.clone());

        let mut child = match process::spawn(&task.command, &cwd) {
            Ok(child) => child,
            Err(error) => {
                let message = error.to_string();
                if let Some(sender) = startup {
                    let _ = sender.send(Err(message.clone()));
                }
                self.log.event(
                    "task-error",
                    &[
                        ("task", Value::Str(&task.name)),
                        ("message", Value::Str(&message)),
                    ],
                );
                self.complete(
                    &task,
                    run_id,
                    exit_code,
                    timed_out,
                    started.elapsed().as_millis() as u64,
                );
                return;
            }
        };

        let registered = {
            let mut inner = self.inner.lock().unwrap();
            let (stop, expected) = (inner.stop, inner.states.get(&key).map(|state| state.run_id));
            if stop || expected != Some(run_id) {
                false
            } else if let Some(state) = inner.states.get_mut(&key) {
                state.job = job.clone();
                state.pid = Some(child.id());
                true
            } else {
                false
            }
        };

        if !registered {
            let _ = child.kill();
            if let Some(sender) = startup {
                let _ = sender.send(Err("已被停止或被新的运行替换".to_string()));
            }
            self.complete(
                &task,
                run_id,
                exit_code,
                timed_out,
                started.elapsed().as_millis() as u64,
            );
            return;
        }

        if let Some(child_job) = &job {
            let assigned = unsafe { child_job.assign(child.as_raw_handle()) };
            if let Err(error) = assigned {
                self.log.event(
                    "job-assign-failed",
                    &[
                        ("task", Value::Str(&task.name)),
                        ("error", Value::Str(&error)),
                    ],
                );
            }
        }

        self.log.event(
            "task-start",
            &[
                ("task", Value::Str(&task.name)),
                ("pid", Value::from(child.id() as i64)),
            ],
        );

        let pumps = process::pump(&mut child, self.log.clone(), &task.name);
        let expected_readers = pumps.threads.len();

        if let Some(sender) = startup {
            let _ = sender.send(Ok(()));
        }

        let timeout = if task.timeout > 0 {
            Some(Duration::from_secs(task.timeout as u64))
        } else {
            None
        };
        let mut exited = false;

        loop {
            if !exited {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        exit_code = status.code().unwrap_or(-1);
                        exited = true;
                    }
                    Ok(None) => {}
                    Err(_) => exited = true,
                }
            }

            let readers_done = pumps.done.load(AtomicOrdering::SeqCst) >= expected_readers;
            if exited && readers_done {
                break;
            }

            if let Some(limit) = timeout
                && started.elapsed() >= limit
            {
                timed_out = true;

                // 先标记超时再清理：Job 覆盖已经脱离进程树的后代
                if let Some(child_job) = &job {
                    child_job.terminate();
                }
                let _ = child.kill();

                let grace = Instant::now() + Duration::from_secs(5);
                while Instant::now() < grace {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(20));
                }

                // 读线程可能被后代进程拖住，最多再等 2 秒
                let grace = Instant::now() + Duration::from_secs(2);
                while Instant::now() < grace
                    && pumps.done.load(AtomicOrdering::SeqCst) < expected_readers
                {
                    thread::sleep(Duration::from_millis(20));
                }

                break;
            }

            thread::sleep(Duration::from_millis(20));
        }

        // 显式结束进程与 Job：Job 句柄一关，仍留在里面的后代会被一并结束
        let _ = child.kill();
        drop(child);
        drop(job);

        self.complete(
            &task,
            run_id,
            exit_code,
            timed_out,
            started.elapsed().as_millis() as u64,
        );
    }

    fn complete(
        self: &Arc<Self>,
        task: &Arc<TaskConfig>,
        run_id: u64,
        exit_code: i32,
        timed_out: bool,
        duration_ms: u64,
    ) {
        let mut notify = None;
        let mut rerun = None;
        let mut rerun_policy = None;

        {
            let mut inner = self.inner.lock().unwrap();
            let key = key_of(task);

            let stop = inner.stop;
            // 先把通知配置取出来：下面要可变借用 states，不能同时借用 config
            let blocked = task
                .notify_if_not
                .clone()
                .unwrap_or_else(|| inner.config.notify_if_not.clone());
            let allowed = task
                .notify_if
                .clone()
                .unwrap_or_else(|| inner.config.notify_if.clone());

            let pending = {
                let state = inner.states.entry(key).or_default();

                if state.run_id == run_id {
                    state.job = None;
                    state.pid = None;
                    state.running = false;

                    // 被本程序终止（overlap = kill、退出）时不再通知，也不记退出码
                    if !stop {
                        notify = should_notify(&blocked, &allowed, state.last_exit, exit_code)
                            .then(|| Notification {
                                task: task.name.clone(),
                                exit: exit_code,
                                timed_out,
                            });
                        state.last_exit = Some(exit_code);
                    }
                }

                let pending = state.pending;
                state.pending = false;
                pending
            };

            inner.running = inner.running.saturating_sub(1);
            if inner.running == 0 {
                self.cond.notify_all();
            }

            if pending && !inner.stop {
                if inner.reloading {
                    // 重载结果未定：先记下来，成功则作废，超时则恢复
                    inner.deferred.insert(key);
                } else {
                    let still_configured = inner
                        .tasks
                        .iter()
                        .any(|candidate| Arc::ptr_eq(candidate, task));

                    if still_configured
                        && let Fire::Started { run_id, policy } = fire_locked(&mut inner, task)
                    {
                        rerun_policy = policy;
                        rerun = Some((task.clone(), run_id));
                    }
                }
            }

            inner
                .running_refs
                .retain(|candidate| !Arc::ptr_eq(candidate, task));
        }

        self.log.event(
            "task-end",
            &[
                ("task", Value::Str(&task.name)),
                ("exit", Value::from(exit_code)),
                ("timeout", Value::Bool(timed_out)),
                ("durationMs", Value::from(duration_ms as i64)),
            ],
        );

        if rerun.is_some() {
            self.log.event("rerun", &[("task", Value::Str(&task.name))]);
        }
        if let Some(policy) = rerun_policy {
            self.log.event(
                "overlap",
                &[
                    ("task", Value::Str(&task.name)),
                    ("policy", Value::Str(policy)),
                ],
            );
        }

        if let Some((task, run_id)) = rerun {
            self.spawn_run(task, run_id, None);
        }

        if let Some(notification) = notify {
            self.log.event(
                "notify",
                &[
                    ("task", Value::Str(&task.name)),
                    ("exit", Value::from(exit_code)),
                    ("timeout", Value::Bool(timed_out)),
                ],
            );

            let sink = self.sink.lock().unwrap().clone();
            if let Some(sink) = sink {
                sink(notification);
            }
        }
    }
}

fn key_of(task: &Arc<TaskConfig>) -> usize {
    Arc::as_ptr(task) as usize
}

fn fire_locked(inner: &mut Inner, task: &Arc<TaskConfig>) -> Fire {
    let key = key_of(task);
    let state = inner.states.entry(key).or_default();
    let mut policy = None;

    if state.running {
        match task.overlap.as_str() {
            "kill" => {
                if let Some(job) = &state.job {
                    job.terminate();
                }
                policy = Some("kill");
            }
            "queue" => {
                state.pending = true;
                return Fire::Overlap("queue");
            }
            _ => return Fire::Overlap("skip"),
        }
    }

    state.running = true;
    state.run_id += 1;
    inner.run_seq += 1;
    inner.running += 1;
    inner.running_refs.push(task.clone());

    Fire::Started {
        run_id: state.run_id,
        policy,
    }
}

fn enqueue_locked(inner: &mut Inner, task: &Arc<TaskConfig>, log: &Log) {
    let expression = match CronExpr::parse(&task.cron) {
        Ok(expression) => expression,
        Err(error) => {
            log.event(
                "enqueue-error",
                &[
                    ("task", Value::Str(&task.name)),
                    ("message", Value::Str(&error)),
                ],
            );
            return;
        }
    };

    let now = Utc::now();
    let Some(nominal) = expression.next_after(now) else {
        log.event(
            "schedule-none",
            &[
                ("task", Value::Str(&task.name)),
                ("cron", Value::Str(&task.cron)),
            ],
        );
        return;
    };

    let next_nominal = expression.next_after(nominal);
    let limit = clamp_jitter(task.jitter, nominal, next_nominal);
    let jitter = pick_jitter(limit);

    inner.run_seq += 1;
    inner.queue.push(Reverse(Scheduled {
        when: nominal + chrono::Duration::seconds(i64::from(jitter)),
        seq: inner.run_seq,
        task: task.clone(),
    }));
}

/// 重载失败后，按仍生效的旧配置恢复等待期间被延后的补跑；返回待启动的任务。
fn restore_deferred(inner: &mut Inner, log: &Log) -> Vec<(Arc<TaskConfig>, u64)> {
    let deferred: Vec<usize> = inner.deferred.drain().collect();
    let mut started = Vec::new();

    for key in deferred {
        let Some(task) = inner.tasks.iter().find(|task| key_of(task) == key).cloned() else {
            continue;
        };

        if let Fire::Started { run_id, policy } = fire_locked(inner, &task) {
            log.event("rerun", &[("task", Value::Str(&task.name))]);
            if let Some(policy) = policy {
                log.event(
                    "overlap",
                    &[
                        ("task", Value::Str(&task.name)),
                        ("policy", Value::Str(policy)),
                    ],
                );
            }
            started.push((task, run_id));
        }
    }

    started
}

/// 抖动不能把本次触发推过下一次名义触发，否则下一次会被 next_after 跳过。
pub fn clamp_jitter(
    configured: i32,
    nominal: DateTime<Utc>,
    next_nominal: Option<DateTime<Utc>>,
) -> i32 {
    if configured <= 0 {
        return 0;
    }

    let Some(next) = next_nominal else {
        return configured;
    };

    let room = (next - nominal).num_seconds() - 1;
    if room <= 0 {
        0
    } else {
        configured.min(room as i32)
    }
}

/// 在 0..=上限之间取一个随机抖动。只用于打散触发时刻，不要求密码学随机。
pub fn pick_jitter(limit: i32) -> i32 {
    if limit <= 0 {
        return 0;
    }

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);

    (nanos % (limit as u32 + 1)) as i32
}

/// 这次运行要不要弹通知。退出码先过 blocked（notify_if_not），再过 allowed（notify_if，
/// 非空时当白名单）。两个列表已按任务级覆盖顶层合并好。连续同样的退出码只提醒一次。
pub fn should_notify(blocked: &[i32], allowed: &[i32], last_exit: Option<i32>, exit: i32) -> bool {
    if last_exit == Some(exit) {
        return false;
    }

    if blocked.contains(&exit) {
        return false;
    }

    allowed.is_empty() || allowed.contains(&exit)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::field_reassign_with_default)]

    use super::*;
    use crate::config::TaskConfig;
    use chrono::TimeZone;

    fn utc(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 5, h, m, 0).unwrap()
    }

    fn task(name: &str) -> TaskConfig {
        TaskConfig {
            name: name.to_string(),
            enabled: true,
            command: "echo hi".to_string(),
            cron: "*/5 * * * *".to_string(),
            jitter: 0,
            timeout: 0,
            overlap: "skip".to_string(),
            cwd: None,
            notify_if: None,
            notify_if_not: None,
        }
    }

    fn notify_with(task: &TaskConfig, config: &RunnerConfig, last: Option<i32>, exit: i32) -> bool {
        let blocked = task
            .notify_if_not
            .clone()
            .unwrap_or_else(|| config.notify_if_not.clone());
        let allowed = task
            .notify_if
            .clone()
            .unwrap_or_else(|| config.notify_if.clone());
        should_notify(&blocked, &allowed, last, exit)
    }

    #[test]
    fn clamp_jitter_keeps_trigger_before_the_next_occurrence() {
        assert_eq!(clamp_jitter(10, utc(0, 0), Some(utc(0, 5))), 10);
        assert_eq!(
            clamp_jitter(
                10,
                utc(0, 0),
                Some(utc(0, 0) + chrono::Duration::seconds(5))
            ),
            4
        );
        assert_eq!(clamp_jitter(10, utc(0, 0), None), 10);
        assert_eq!(clamp_jitter(0, utc(0, 0), Some(utc(0, 5))), 0);
    }

    #[test]
    fn pick_jitter_stays_within_limit() {
        assert_eq!(pick_jitter(0), 0);
        for _ in 0..100 {
            let value = pick_jitter(10);
            assert!((0..=10).contains(&value));
        }
    }

    #[test]
    fn should_notify_defaults_to_non_zero_exit_codes() {
        let config = RunnerConfig::default();
        let task = task("a");
        assert!(notify_with(&task, &config, None, 1));
        assert!(!notify_with(&task, &config, None, 0));
    }

    #[test]
    fn should_notify_skips_repeated_exit_code() {
        let config = RunnerConfig::default();
        let task = task("a");
        assert!(!notify_with(&task, &config, Some(1), 1));
        assert!(notify_with(&task, &config, Some(1), 2));
    }

    #[test]
    fn notify_if_is_a_whitelist_and_notify_if_not_wins() {
        let mut config = RunnerConfig::default();
        config.notify_if = vec![1, 2];

        let task = task("a");
        assert!(notify_with(&task, &config, None, 1));
        assert!(!notify_with(&task, &config, None, 3));

        let mut config = RunnerConfig::default();
        config.notify_if_not = vec![1];
        assert!(!notify_with(&task, &config, None, 1));
        assert!(notify_with(&task, &config, None, 2));
    }

    #[test]
    fn task_lists_override_top_level() {
        let mut config = RunnerConfig::default();
        config.notify_if_not = vec![0];

        let mut overridden = task("a");
        overridden.notify_if_not = Some(vec![]);
        overridden.notify_if = Some(vec![0]);
        assert!(notify_with(&overridden, &config, None, 0));
    }

    #[test]
    fn upcoming_is_sorted_and_truncated() {
        let mut config = RunnerConfig::default();
        config.upcoming = 2;
        config.tasks = vec![task("a"), task("b"), task("c")];

        let log = Arc::new(Log::new(std::env::temp_dir().join("cronlet-upcoming-test")));
        let scheduler = Scheduler::new(config, log, PathBuf::from("."));
        {
            let mut inner = scheduler.inner.lock().unwrap();
            for task in inner.tasks.clone() {
                enqueue_locked(&mut inner, &task, &scheduler.log);
            }
        }

        let upcoming = scheduler.upcoming();
        assert_eq!(upcoming.len(), 2);
        assert!(upcoming[0].when <= upcoming[1].when);
    }
}
