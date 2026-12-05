//! 调度器：每个启用的任务算出下一次 cron 时间 + jitter 后入优先队列；
//! 循环睡到最近到期时间，执行到期任务，再排下一次。
//!
//! 并发模型：所有调度状态（队列、配置、运行计数、补跑、重载与停止标志）只由一把
//! Mutex 保护。锁内只做状态变更；进程启动、等待与日志写入都在锁外完成——日志要开
//! 文件、可能要轮转，把它留在临界区里会连带卡住托盘菜单。

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::os::windows::io::AsRawHandle;
use std::panic::{self, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};

use crate::config::{RunnerConfig, TaskConfig};
use crate::cron_expr;
use crate::job::ChildJob;
use crate::log::{Log, Value};
use crate::process::{self, ProcessHandle};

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
    /// 当前这次运行的终止手段：Job 覆盖整棵进程树，进程句柄兜底。
    handle: Option<Arc<RunHandle>>,
}

struct RunHandle {
    job: Option<Arc<ChildJob>>,
    process: Option<ProcessHandle>,
}

impl RunHandle {
    /// 先直接结束主进程（立竿见影），再终止 Job（覆盖已经脱离父进程的后代）。
    fn terminate(&self) {
        if let Some(process) = &self.process {
            process.terminate();
        }
        if let Some(job) = &self.job {
            job.terminate();
        }
    }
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

/// 锁内攒下来的日志事件。锁内不写盘，出锁后由 Scheduler::flush 落盘。
enum Event {
    Overlap(String, &'static str),
    Rerun(String),
    EnqueueError(String, String),
    ScheduleNone(String, String),
    Error(String),
}

/// 一轮最多派发多少次。正常值等于本轮到期任务数，设上限是为了让任何
/// "重新入队后仍然是过去时刻"的异常以一条日志收场，而不是把锁占死。
/// 额度只在队首仍然到期时才判定，取满一整批不会被当成异常。
const MAX_DISPATCH_ROUNDS: usize = 1024;

type Plan = (Arc<TaskConfig>, u64, Option<&'static str>);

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
        *self
            .sink
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sink);
    }

    /// 启动调度：初始入队在返回前完成，后台循环只消费队列。
    pub fn start(self: &Arc<Self>) {
        let mut events = Vec::new();

        {
            let mut inner = self.lock();
            let tasks: Vec<Arc<TaskConfig>> = inner.tasks.clone();
            for task in tasks {
                if task.enabled {
                    enqueue_locked(&mut inner, &task, &mut events);
                }
            }
        }

        self.flush(events);

        let this = Arc::clone(self);
        thread::spawn(move || this.loop_thread());
    }

    /// 停止调度：先置停止标志，再结束所有正在运行的进程组。
    pub fn stop(&self) {
        let handles = {
            let mut inner = self.lock();
            inner.stop = true;
            inner
                .states
                .values()
                .filter_map(|state| state.handle.clone())
                .collect::<Vec<_>>()
        };

        self.cond.notify_all();

        for handle in handles {
            handle.terminate();
        }
    }

    /// 运行期重载：暂停派发，等所有任务结束（最多 30 秒），再原子替换配置并重排。
    pub fn reload(self: &Arc<Self>, new_config: RunnerConfig) -> Result<(), String> {
        {
            let mut inner = self.lock();
            inner.reloading = true;
        }
        self.cond.notify_all();

        let deadline = Instant::now() + Duration::from_secs(30);
        let mut events = Vec::new();
        let mut inner = self.lock();

        while inner.running > 0 {
            let now = Instant::now();
            if now >= deadline {
                let started = restore_deferred(&mut inner, &mut events);
                inner.reloading = false;
                drop(inner);
                self.cond.notify_all();
                self.flush(events);

                for (task, run_id) in started {
                    self.spawn_run(task, run_id, None);
                }

                return Err("等待当前任务结束超时（30s），已放弃重载".to_string());
            }

            let (guard, _) = self
                .cond
                .wait_timeout(inner, deadline - now)
                .unwrap_or_else(|poisoned| poisoned.into_inner());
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
                enqueue_locked(&mut inner, &task, &mut events);
            }
        }

        inner.reloading = false;
        drop(inner);
        self.cond.notify_all();
        self.flush(events);

        Ok(())
    }

    /// 队列里各任务的下次触发（含 jitter），按时间升序取前 upcoming 条。
    pub fn upcoming(&self) -> Vec<UpcomingItem> {
        let inner = self.lock();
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

        let (task, run_id, policy) = {
            let mut inner = self.lock();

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
                Fire::Started { run_id, policy } => (task, run_id, policy),
            }
        };

        self.spawn_run(task, run_id, Some(tx));

        // 启动在子线程里完成：等它有界时间，否则 pwsh 起不来时仍会报"已启动"
        let outcome = match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error),
            Err(_) => Ok(()),
        };

        let started = outcome.is_ok();
        let message = match (&outcome, policy) {
            (Ok(()), Some("kill")) => format!("已终止 {name} 的上一次运行并重新启动"),
            (Ok(()), _) => format!("已启动 {name}"),
            (Err(error), _) => format!("启动 {name} 失败：{error}"),
        };

        if let Some(policy) = policy {
            self.log.event(
                "overlap",
                &[("task", Value::Str(name)), ("policy", Value::Str(policy))],
            );
        }
        self.log.event(
            "run-now",
            &[
                ("task", Value::Str(name)),
                ("started", Value::Bool(started)),
            ],
        );

        RunNowResult { started, message }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn flush(&self, events: Vec<Event>) {
        for event in events {
            match event {
                Event::Overlap(task, policy) => self.log.event(
                    "overlap",
                    &[("task", Value::Str(&task)), ("policy", Value::Str(policy))],
                ),
                Event::Rerun(task) => self.log.event("rerun", &[("task", Value::Str(&task))]),
                Event::EnqueueError(task, message) => self.log.event(
                    "enqueue-error",
                    &[
                        ("task", Value::Str(&task)),
                        ("message", Value::Str(&message)),
                    ],
                ),
                Event::ScheduleNone(task, cron) => self.log.event(
                    "schedule-none",
                    &[("task", Value::Str(&task)), ("cron", Value::Str(&cron))],
                ),
                Event::Error(message) => self
                    .log
                    .event("scheduler-error", &[("message", Value::Str(&message))]),
            }
        }
    }

    /// 调度线程：单次迭代出错（panic）只记一条日志并重试，不让调度静默停摆。
    fn loop_thread(self: Arc<Self>) {
        loop {
            let this = Arc::clone(&self);
            let outcome = panic::catch_unwind(AssertUnwindSafe(|| this.loop_once()));

            match outcome {
                Ok(true) => {}
                Ok(false) => return,
                Err(payload) => {
                    let message = panic_message(payload.as_ref());
                    self.log
                        .event("scheduler-error", &[("message", Value::Str(&message))]);
                    thread::sleep(Duration::from_secs(1));
                }
            }
        }
    }

    /// 一轮：等到期或睡到最近一次触发；返回 false 表示已停止。
    fn loop_once(self: &Arc<Self>) -> bool {
        let mut events = Vec::new();
        let mut plans = Vec::new();

        {
            let mut inner = self.lock();

            if inner.stop {
                return false;
            }

            let next = if inner.reloading {
                None
            } else {
                inner.queue.peek().map(|Reverse(s)| s.when)
            };

            match next {
                None => {
                    let wait = Duration::from_millis(if inner.reloading { 200 } else { 30_000 });
                    let (guard, _) = self
                        .cond
                        .wait_timeout(inner, wait)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    drop(guard);
                }
                Some(when) => {
                    let now = Utc::now();
                    if when <= now {
                        plans = dispatch(&mut inner, &mut events);
                    } else {
                        let delay = (when - now)
                            .to_std()
                            .unwrap_or(Duration::ZERO)
                            .min(Duration::from_secs(60));
                        let (guard, _) = self
                            .cond
                            .wait_timeout(inner, delay)
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        drop(guard);
                    }
                }
            }
        }

        self.flush(events);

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

        true
    }

    fn spawn_run(
        self: &Arc<Self>,
        task: Arc<TaskConfig>,
        run_id: u64,
        startup: Option<Sender<Result<(), String>>>,
    ) {
        let this = Arc::clone(self);
        // 线程创建失败必须当成一次启动失败收尾：派发阶段已经把这个任务标记成
        // running 并加了计数，让 panic 穿出去会把它永久留在"正在运行"。
        let retry_task = task.clone();
        let retry_startup = startup.clone();
        let spawned = thread::Builder::new().spawn(move || this.run_task(task, run_id, startup));

        if let Err(error) = spawned {
            self.start_failed(retry_task, run_id, retry_startup, &error);
        }
    }

    /// 运行线程没建成时的收尾：回传启动结果、记一条错误，再走正常的运行结束流程。
    /// 这条路径同样会处理 queue 策略留下的待补跑，因此计数与状态不会漏掉。
    fn start_failed(
        self: &Arc<Self>,
        task: Arc<TaskConfig>,
        run_id: u64,
        startup: Option<Sender<Result<(), String>>>,
        error: &std::io::Error,
    ) {
        let message = format!("创建运行线程失败: {error}");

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

        self.complete(&task, run_id, -1, false, 0);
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

        // 超时从进程起来之后算：与 .NET 的计时起点一致
        let watch_from = Instant::now();

        let handle = Arc::new(RunHandle {
            job: job.clone(),
            process: ProcessHandle::open(child.id()),
        });

        let registered = {
            let mut inner = self.lock();
            let (stop, expected) = (inner.stop, inner.states.get(&key).map(|state| state.run_id));

            if stop || expected != Some(run_id) {
                false
            } else if let Some(state) = inner.states.get_mut(&key) {
                state.handle = Some(handle.clone());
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
        let expected_readers = pumps.count();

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

            if exited && pumps.done() >= expected_readers {
                break;
            }

            if let Some(limit) = timeout
                && watch_from.elapsed() >= limit
            {
                timed_out = true;

                // 超时统一按 -1 判定：启动器可能早就以 0 退出，只是后代还占着输出
                // 管道。沿用那个 0 会让通知按成功过滤掉，也会让下一轮去重拿错依据。
                exit_code = -1;

                // 先标记超时再清理：Job 覆盖已经脱离进程树的后代
                handle.terminate();

                let grace = Instant::now() + Duration::from_secs(5);
                while Instant::now() < grace {
                    if let Ok(Some(_)) = child.try_wait() {
                        break;
                    }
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

        // 读线程可能被逃出 Job 的后代拖住：打断它们的阻塞读再回收
        if pumps.finish() > 0 {
            self.log
                .event("pump-abandoned", &[("task", Value::Str(&task.name))]);
        }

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
            let mut inner = self.lock();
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

            let mut pending = false;

            // 重载会清空 states：收尾时不在收尾路径上重建条目，避免每次重载漏一个空壳
            if let Some(state) = inner.states.get_mut(&key) {
                if state.run_id == run_id {
                    state.handle = None;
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

                pending = state.pending;
                state.pending = false;
            }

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

            let sink = self
                .sink
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if let Some(sink) = sink {
                sink(notification);
            }
        }
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_string()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "panic".to_string()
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
                if let Some(handle) = &state.handle {
                    handle.terminate();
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

    Fire::Started {
        run_id: state.run_id,
        policy,
    }
}

/// 所有到期任务一次性派发；启动线程在锁外创建，日志事件也带出去写。
fn dispatch(inner: &mut Inner, events: &mut Vec<Event>) -> Vec<Plan> {
    let mut plans: Vec<Plan> = Vec::new();
    let mut rounds = 0;

    while !inner.stop && !inner.reloading {
        let due = inner.queue.peek().map(|Reverse(s)| s.when);
        let Some(when) = due else { break };
        if when > Utc::now() {
            break;
        }

        if rounds >= MAX_DISPATCH_ROUNDS {
            events.push(Event::Error(format!(
                "一轮内派发超过 {MAX_DISPATCH_ROUNDS} 次，剩余任务留到下一轮"
            )));
            break;
        }
        rounds += 1;

        let Reverse(scheduled) = inner.queue.pop().unwrap();
        let task = scheduled.task;

        match fire_locked(inner, &task) {
            Fire::Started { run_id, policy } => plans.push((task.clone(), run_id, policy)),
            Fire::Overlap(policy) => events.push(Event::Overlap(task.name.clone(), policy)),
        }

        if task.enabled {
            enqueue_locked(inner, &task, events);
        }
    }

    plans
}

fn enqueue_locked(inner: &mut Inner, task: &Arc<TaskConfig>, events: &mut Vec<Event>) {
    let schedule = match cron_expr::parse(&task.cron) {
        Ok(schedule) => schedule,
        Err(error) => {
            events.push(Event::EnqueueError(task.name.clone(), error));
            return;
        }
    };

    let now = Utc::now();
    let Some(nominal) = cron_expr::next_after(&schedule, now) else {
        events.push(Event::ScheduleNone(task.name.clone(), task.cron.clone()));
        return;
    };

    // 抖动为 0 时用不到下一次名义触发，省掉一次 cron 解算——它在调度锁内
    let jitter = if task.jitter > 0 {
        let next_nominal = cron_expr::next_after(&schedule, nominal);
        pick_jitter(clamp_jitter(task.jitter, nominal, next_nominal))
    } else {
        0
    };

    inner.run_seq += 1;
    inner.queue.push(Reverse(Scheduled {
        when: nominal + chrono::Duration::seconds(i64::from(jitter)),
        seq: inner.run_seq,
        task: task.clone(),
    }));
}

/// 重载失败后，按仍生效的旧配置恢复等待期间被延后的补跑；返回待启动的任务。
fn restore_deferred(inner: &mut Inner, events: &mut Vec<Event>) -> Vec<(Arc<TaskConfig>, u64)> {
    let deferred: Vec<usize> = inner.deferred.drain().collect();
    let mut started = Vec::new();

    for key in deferred {
        let Some(task) = inner.tasks.iter().find(|task| key_of(task) == key).cloned() else {
            continue;
        };

        if let Fire::Started { run_id, policy } = fire_locked(inner, &task) {
            events.push(Event::Rerun(task.name.clone()));
            if let Some(policy) = policy {
                events.push(Event::Overlap(task.name.clone(), policy));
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

/// 抖动随机源。只用于打散触发时刻，不要求密码学随机。
static JITTER_STATE: AtomicU64 = AtomicU64::new(0);

fn split_mix(mut value: u64) -> u64 {
    value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = value;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// xorshift64：不能用时钟低位取模，Windows 上 subsec_nanos 是 100ns 的倍数，
/// 与常见的 jitter 值（9、19、59…）有公因数时会退化成少数几个固定取值。
fn next_random() -> u64 {
    let mut state = JITTER_STATE.load(AtomicOrdering::Relaxed);

    if state == 0 {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        state = split_mix(nanos ^ u64::from(std::process::id()));
        if state == 0 {
            state = 0x2545_f491_4f6c_dd1d;
        }
    }

    let mut next = state;
    next ^= next << 13;
    next ^= next >> 7;
    next ^= next << 17;

    JITTER_STATE.store(next, AtomicOrdering::Relaxed);
    next
}

/// 在 0..=上限之间取一个随机抖动。
pub fn pick_jitter(limit: i32) -> i32 {
    if limit <= 0 {
        return 0;
    }

    (next_random() % (u64::from(limit as u32) + 1)) as i32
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
    use std::collections::HashSet;

    fn utc(h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 5, h, m, 0).unwrap()
    }

    fn task(name: &str) -> TaskConfig {
        TaskConfig {
            name: name.to_string(),
            enabled: true,
            command: "echo hi".to_string(),
            cron: "0 */5 * * * *".to_string(),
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
    fn pick_jitter_spreads_over_the_whole_range() {
        // 旧实现用 subsec_nanos 取模：jitter = 9 时 2000 次全是 0
        let values: HashSet<i32> = (0..500).map(|_| pick_jitter(9)).collect();
        assert!(values.len() > 1, "抖动退化了: {values:?}");

        let values: HashSet<i32> = (0..500).map(|_| pick_jitter(59)).collect();
        assert!(values.len() > 3, "抖动取值过少: {values:?}");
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
            let mut inner = scheduler.lock();
            let mut events = Vec::new();
            for task in inner.tasks.clone() {
                enqueue_locked(&mut inner, &task, &mut events);
            }
        }

        let upcoming = scheduler.upcoming();
        assert_eq!(upcoming.len(), 2);
        assert!(upcoming[0].when <= upcoming[1].when);
    }

    #[test]
    fn a_failed_thread_spawn_clears_the_run_state() {
        let mut config = RunnerConfig::default();
        config.tasks = vec![task("a")];

        let log = Arc::new(Log::new(
            std::env::temp_dir().join("cronlet-spawn-fail-test"),
        ));
        let scheduler = Scheduler::new(config, log, PathBuf::from("."));

        let (task, run_id) = {
            let mut inner = scheduler.lock();
            let task = inner.tasks[0].clone();

            match fire_locked(&mut inner, &task) {
                Fire::Started { run_id, .. } => (task, run_id),
                Fire::Overlap(_) => unreachable!("首次派发不该走重叠分支"),
            }
        };
        assert_eq!(scheduler.lock().running, 1);

        scheduler.start_failed(
            task.clone(),
            run_id,
            None,
            &std::io::Error::other("线程不够"),
        );

        // 状态必须回到可再次派发：否则这个任务会被永久跳过、重载也会一直超时
        let inner = scheduler.lock();
        assert_eq!(inner.running, 0);
        assert!(!inner.states[&key_of(&task)].running);
    }

    /// 造 count 条"已经到期"的队列记录；重新入队的时间固定在每年元旦，必然是未来。
    fn due_entries(inner: &mut Inner, count: usize) {
        let when = Utc::now() - chrono::Duration::seconds(1);

        for index in 0..count {
            let mut config = task(&format!("t{index}"));
            config.cron = "0 0 0 1 1 *".to_string();
            let config = Arc::new(config);

            inner.run_seq += 1;
            inner.queue.push(Reverse(Scheduled {
                when,
                seq: inner.run_seq,
                task: config,
            }));
        }
    }

    /// 派发一轮，返回（启动数，是否报了超限）。
    fn dispatch_rounds(count: usize) -> (usize, bool) {
        let log = Arc::new(Log::new(std::env::temp_dir().join("cronlet-dispatch-test")));
        let scheduler = Scheduler::new(RunnerConfig::default(), log, PathBuf::from("."));
        let mut inner = scheduler.lock();

        due_entries(&mut inner, count);

        let mut events = Vec::new();
        let plans = dispatch(&mut inner, &mut events);
        let overflow = events.iter().any(|event| matches!(event, Event::Error(_)));

        (plans.len(), overflow)
    }

    #[test]
    fn a_full_batch_of_due_tasks_is_not_an_overflow() {
        assert_eq!(
            dispatch_rounds(MAX_DISPATCH_ROUNDS),
            (MAX_DISPATCH_ROUNDS, false)
        );
    }

    #[test]
    fn overflow_is_only_reported_while_a_due_task_remains() {
        assert_eq!(
            dispatch_rounds(MAX_DISPATCH_ROUNDS + 1),
            (MAX_DISPATCH_ROUNDS, true)
        );
    }
}
