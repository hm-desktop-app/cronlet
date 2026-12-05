# Cronlet 审查（34e0934）：rust-ver 对照 .NET 版

- 审查提交：`34e09340c4d751907c60fbe09a30776bfb12163c`（`main`，短 SHA `34e093`）
- 审查开始时间：2026-12-05 19:57:31 +08:00（香港时间）
- 审查范围：`4a682af..34e0934` 共 12 个提交的差异（.NET 侧 `bb25564`、`eb6edcc`、`195d0af`、`1580c8a`、`c319bed`、`fd8ef23`、`8cb842f`、`3af0dfd`、`8a936de`；Rust 侧 `0dd5350`、`e05e1bf`、`34e0934`），并整库复核 [rust-ver/src](../../rust-ver/src) 全部 16 个 `.rs`、[rust-ver/tests](../../rust-ver/tests)、[rust-ver/build.rs](../../rust-ver/build.rs)、[rust-ver/Cargo.toml](../../rust-ver/Cargo.toml)、[rust-ver/README.md](../../rust-ver/README.md)、[src/Cronlet](../../src/Cronlet) 全部 12 个 `.cs`、[tests/Cronlet](../../tests/Cronlet)、[README.md](../../README.md)、[AGENTS.md](../../AGENTS.md)、[.github/workflows/build.yml](../../.github/workflows/build.yml)。
- 审查开始时工作区干净：`git status --porcelain=v1` 无输出（`main` 与 `origin/main` 同步）。`app.toml`、`publish.ps1`、`build-icon.ps1`、`runner-preview.png` 仍是被 `.gitignore` 忽略的本地文件，本次按本地文件复核。
- 上一轮记录：[REVIEW.md](../2026-11-12-20-10-02_b5d52c/REVIEW.md)、[RESPONSE.md](../2026-11-12-20-10-02_b5d52c/RESPONSE.md)。
- 提交时间：Rust 版三个提交都在 2026-12-05 19:37–19:52，**新增范围此前未审查**：`rust-ver/` 全部代码、`rust-ver/README.md`、`build.yml` 新增的 `rust` 作业，以及 .NET 侧为“cmd 直跑 / notify_if 去重 / autostart 进配置 / 日志水位下调”新增的行为。

## 上一轮修复复核

| 上一轮项 | 结论 |
| --- | --- |
| F1（P2）`RunNow` 报告真实启动结果 | 通过。[`FireLocked`](../../src/Cronlet/Scheduler.cs#L241-L278) 仍用与本次运行配对的 `TaskCompletionSource`，[`RunNow`](../../src/Cronlet/Scheduler.cs#L638-L648) 在锁外最多等 1s 后改写结果；启动段仍与 `_stopRequested`/`RunId` 复检同处一个临界区，没有把上一轮修掉的启动竞态放回来。 |
| F2（P3）托盘线程同步等 `_gate` | 未修复（上轮已说明理由），本轮仍然成立：[`OnInteracted`](../../src/Cronlet/TrayContext.cs#L72-L79) → [`RefreshUpcoming`](../../src/Cronlet/TrayContext.cs#L85-L114) 直接读队列。新增的 1s `startup.Wait` 只出现在用户点击路径。Rust 版是同一形状（另有一处新的持锁写日志，见 F16）。 |
| F3（P3）重载窗口内条目仍可点 | 未修复，`RunNow` 仍返回“配置正在重载，未执行”。 |
| F4（P3）超长行写日志前被截断两次 | 通过。[`TakeLine`](../../src/Cronlet/LineAssembler.cs#L66-L71) 只返回容量内原文，[`TaskOutput`](../../src/Cronlet/Log.cs#L41-L58) 成为唯一截断点；探针里组装器输出已是原文。 |
| F5（P3）测试专用包装与未使用属性 | 通过。`Log.RotateTail`、`LineAssembler.MaxBytes` 在 HEAD 中已不存在（`grep` 无命中），轮转测试改为直接断言 `RotateRange`。 |

本轮新增的 .NET 行为（cmd 直跑、`notify_if`/`notify_if_not`、`autostart` 进 `config.toml`、日志水位 4MB/2MB）在 Rust 侧基本都有对应实现，逐条比对结果见下面的发现与“已复核”；`autostart` 在热重载路径上少了一步注册表同步（F7），是这轮新引入的缝隙。

## 发现

共 17 项：P2 8 项、P3 9 项。所有 cron 对照结论来自 `scripts/run-cron-probe.ps1` 的双语言探针（.NET 侧直接引用 Cronos 0.13.0），配置接受度结论来自 `scripts/run-config-probe.ps1` 的两版真实进程对照。

### [P2][F1] `?` 在日/周字段被拒，Cronos 当作通配符接受

方向　缺陷（配置语义）

[`parse_field`](../../rust-ver/src/cron.rs#L204-L252) · [`parse_value`](../../rust-ver/src/cron.rs#L254-L277) · [配置校验](../../rust-ver/src/validate.rs#L82-L84) · .NET 侧 [`CronExpression.Parse`](../../src/Cronlet/ConfigValidator.cs#L45-L53)

触发条件：`cron` 的日或周字段写成 `?`（Quartz 风格，Cronos 里与 `*` 等价），例如 `0 0 ? * MON`、`0 0 1 * ?`、`0 0 ? * *`。

实际结果：Cronos 0.13.0 接受这三种写法并给出正常的周一/每月 1 日/每天触发；Rust 版在 `parse_value` 里把它当数字解析，报 `cron 字段无法解析: ?`，`validate` 随之把它升级成配置错误。配置矩阵里 `19-question-mark`：.NET 版正常进入运行（RUNNING），Rust 版退出码 2。也就是说**在 .NET 版能跑的配置，换到 Rust 版会直接启动失败**。

修复建议：在 `parse_value` 之前把 DOM/DOW 字段里的 `?` 归一成 `*`（并让 `parse_field_restricted` 按 `*` 处理 `?`，保持“不受限”语义）；补一条 `?` 与 `*` 等价的单元测试。

### [P2][F2] 环绕区间（`5-1`、`50-10`、`SAT-SUN`）被拒，Cronos 按跨零点展开

方向　缺陷（配置语义）

[`parse_field` 的范围检查](../../rust-ver/src/cron.rs#L240-L242) · .NET 侧同一处 [`ConfigValidator`](../../src/Cronlet/ConfigValidator.cs#L45-L53)

触发条件：任一字段写成起点大于终点的区间，例如 `0 0 * * 5-1`（周五到周一）、`50-10 * * * *`、`22-2 * * * *`、`0 0 * 11-1 *`、`0 0 * * SAT-SUN`、`0 0 * * 7-0`。

实际结果：Cronos 把它们解释成跨边界展开（`5-1` → 周五、六、日、一；`50-10` → 50–59 与 0–10 分），Rust 版在 `if low > high` 直接报 `cron 范围起点大于终点`。配置矩阵 `20-wrap-range`：.NET RUNNING，Rust 退出码 2。探针里 7 个环绕写法全部是同一差异。

修复建议：`low > high` 时按 `low..=max` 与 `min..=high` 两段展开，而不是报错；保留“单值/步长”的既有语义。若认为环绕区间不该支持，则必须在 `rust-ver/README.md` 的“行为对齐”里写明这是有意收窄，并保证 .NET 侧同步收窄——否则两边对同一份 `config.toml` 的接受度不一致。

### [P2][F3] 搜索上限 8 年，把 8 年以上才出现的表达式判成“永远不会触发”

方向　缺陷（边界条件、配置校验）

[`MAX_SEARCH_DAYS`](../../rust-ver/src/cron.rs#L11-L12) · [`next_after_in`](../../rust-ver/src/cron.rs#L98-L118) · [校验里的“永远不会触发”](../../rust-ver/src/validate.rs#L85-L88)

触发条件：语法合法、但下一次命中在 8 年之后的表达式，例如 `0 0 29 2 MON`（2 月 29 日且为周一）、`0 0 29 2 1`。

实际结果：Cronos 按需继续往前搜，给出 `2044-02-28T16:00Z`（= 2044-02-29 00:00 +08:00）、`2072`、`2112`；Rust 版在 2929 天后放弃，返回 `None`。后果不止是“这次不触发”：`validate` 会把它报成 `cron 永远不会触发`，**整份配置以退出码 2 被拒**（矩阵 `21-leap-monday`：.NET RUNNING，Rust EXIT 2）。即使任务 `enabled = false` 绕过校验，运行期也只会一直写 `schedule-none`。

修复建议：把上限改成与 Cronos 一致的“无固定年限”（按 `NaiveDate` 能表示的范围推进，或用 400 年格里历周期之类有上界的搜索），或至少在 8 年失败后继续按年推进到 9999 年。`MAX_SEARCH_DAYS` 的注释里“2 月 29 日最长要等 8 年”只对“无条件”的 2 月 29 日成立，叠加星期几后间隔可达 40 年。

### [P2][F4] DST 缺口/重复小时的取值与 Cronos 相反

方向　缺陷（时区、边界条件）

[`first_time_on` 的 `LocalResult` 分支](../../rust-ver/src/cron.rs#L152-L168) · .NET 侧 [`GetNextOccurrence(now, TimeZoneInfo.Local)`](../../src/Cronlet/Scheduler.cs#L534)

触发条件：`TimeZoneInfo.Local` 有夏令时，且任务落在切换日 02:00–03:00（春季缺口）或 01:00–02:00（秋季重复小时）。探针用一个按 2026 年美国太平洋规则实现的 chrono 时区，与 .NET 的 `Pacific Standard Time` 对照（两端都是“给定本地墙钟时刻求 UTC 瞬时”的同一语义）。

实际结果：

| 场景 | .NET（Cronos） | Rust |
| --- | --- | --- |
| 春季缺口：`30 2 * * *`，从 03-08 01:30 PST 起 | `2026-03-08T10:00Z`（被夹到切换瞬时，本地其实是 03:00） | `2026-03-09T09:30Z`（当天整条跳过） |
| 只此一天：`0 2 8 3 *` | `2026-03-08T10:00Z` | `2027-03-08T10:00Z` |
| 秋季重复：`30 1 * * *`，从 11-01 01:30 PDT（第一次）起 | `2026-11-02T09:30Z`（重复小时只跑一次） | `2026-11-01T09:30Z`（第二次 01:30 再跑一次） |
| 春季 `0 2 * * *`、`*/20 * * * *` | 缺口内同样夹到 10:00Z | 跳过缺口内候选 |

Rust 的两条规则是：`LocalResult::None` 跳过该候选、`Ambiguous` 在“第一个实例不晚于 from”时取第二个。Cronos 的两条规则是：缺口内的本地时刻落到切换瞬时、重复小时按墙钟只走一遍。`Asia/Shanghai` 没有夏令时，所以中国用户看不到；但只要用户机器在 DST 时区，任务在切换日的触发次数/时刻就会和 .NET 版不同（02:30 的夜间任务在 Rust 版整天不跑）。

修复建议：以 .NET 为基准时，缺口内应返回切换瞬时（该时区 DST 起始的 UTC），重复小时只取墙钟第一次；如果维护者认为 Rust 的行为更正确，就必须把它列为**有意差异**写进 `rust-ver/README.md` 的“与 .NET 版的差异”，而不是留在“行为对齐”里。

### [P2][F5] 抖动不是随机数：取时钟亚秒相位取模，取值退化成等差序列

方向　缺陷（调度语义）、实现

[`pick_jitter`](../../rust-ver/src/scheduler.rs#L870-L882) · .NET 侧 [`PickJitter`](../../src/Cronlet/Scheduler.cs#L564-L569)

触发条件：任何 `jitter > 0` 的任务，尤其是 `jitter` 使 `jitter + 1` 与 100 有公因数时（9、19、29、39、49、59 等）。

实际结果：`pick_jitter` 返回 `SystemTime::now().subsec_nanos() % (limit + 1)`。Windows 上 `subsec_nanos` 是 100ns 的整数倍，于是可达值只有 `100k mod (limit+1)` 这一组，数量是 `(limit+1) / gcd(100, limit+1)`。实测（`scripts/run-jitter-probe.ps1`，同一进程内 2000 次连续调用与 200 次间隔 1ms 调用，两种采样结论一致）：

| `jitter` | 期望取值数 | 实测取值 |
| --- | --- | --- |
| 9 | 10 | 只有 `0`（2000 次全是 0） |
| 59 | 60 | 只有 `0 / 20 / 40` |
| 10 | 11 | 全部 11 个 |
| 200 | 201 | 全部 201 个 |

也就是说 `jitter = 9` 完全等于 `jitter = 0`。启动时批量入队又是一次紧邻的循环，各任务拿到的是相位序列上的相邻点而不是独立随机值。.NET 版用 `Random.Shared.Next(0, limit + 1)`，不受此影响。

修复建议：换成真正的伪随机源（`rand`，或用 `RandomState`/时间哈希得到种子后自己跑 xorshift），不要直接把时钟低位当下标；`pick_jitter` 是纯函数，可以注入随机源以便测试。

### [P2][F6] 行组装器每收一个字符就数一遍当前行长，超长行退化成 O(n·容量)

方向　资源管理（意外高耗时）、实现

[`LineAssembler::feed`](../../rust-ver/src/assembler.rs#L40-L45) · .NET 侧 [`LineAssembler.Feed`](../../src/Cronlet/LineAssembler.cs#L53-L56)

触发条件：任一路输出单行超过容量（`8192 + 4096` 字符）或接近容量，例如任务打印长 JSON、base64、无换行进度条。

实际结果：`self.line.chars().count() < self.capacity` 的 `chars().count()` 是 O(当前行长)，每追加一个字符都要重数整行；.NET 版用的是 `StringBuilder.Length`（O(1)）。单项探针（`scripts/run-asm-probe.ps1`，release）：

| 输入 | 耗时 |
| --- | --- |
| 单行 12,000 字符 | 4 ms |
| 单行 100,000 字符 | 60 ms |
| 单行 1,000,000 字符 | 651 ms |
| 300 × 20,000 字符 | 2,845 ms |

端到端对照（`scripts/run-log-probe.ps1`，同一任务、同一命令、700 × 20,000 字节输出）：.NET 版 `task-end durationMs = 2330`，Rust 版 `12736`，慢 5.5 倍；两版日志文件逐字节相同，说明慢在组装而不是写盘。

修复建议：用 `self.line.len()` 的字节数或维护一个已收字符计数器做上限判断（容量本来就是按字符计的，加一个 `usize` 字段即可）。

### [P2][F7] 热重载成功后不回写 Run 键，勾选状态与注册表脱节

方向　缺陷（配置热重载、接口语义）

[`reload_async`](../../rust-ver/src/tray.rs#L379-L429) · [`drain_messages` 只改字段](../../rust-ver/src/tray.rs#L431-L448) · .NET 侧 [`Program.Run` 的重载回调](../../src/Cronlet/Program.cs#L89-L100) → [`ApplyAutoStart`](../../src/Cronlet/TrayContext.cs#L147-L159)

触发条件：用户把 `config.toml` 里的 `autostart` 从 `false` 改成 `true`（或反过来），然后在托盘里点“重载配置”。

实际结果：Rust 版只把 `UiMessage::Autostart(value)` 投给 UI 线程、更新 `TrayState.autostart`（菜单勾选会变），**没有调用 `autostart::sync`**；全仓库只有 [启动时](../../rust-ver/src/main.rs#L98-L100) 和 [托盘勾选时](../../rust-ver/src/tray.rs#L305-L346) 会写注册表。所以重载后勾选显示“已开启”，但下一次登录不会启动，直到再启动一次程序。.NET 版在重载回调里显式 `tray?.ApplyAutoStart(newConfig.autostart)`，`ApplyAutoStart` 内部会 `AutoStart.Sync(enabled)`（失败还会弹气泡）。这与 README“重载配置 → 重排”之后 `autostart` 为唯一事实来源的描述不一致。

修复建议：在 `drain_messages` 处理 `UiMessage::Autostart` 时调用 `autostart::sync`（失败按 .NET 的做法记 `autostart-sync-failed` 并弹错误气泡），或在 `reload_async` 成功分支里直接同步；两条路径共用同一个辅助函数。

### [P2][F8] `autostart = false` 时清不掉指向别处的 Run 值（两版共有）

方向　缺陷（配置语义与文档不符）

[`AutoStart.Sync`/`IsEnabled`](../../src/Cronlet/AutoStart.cs#L18-L33) · Rust 侧 [`sync`/`is_enabled`](../../rust-ver/src/autostart.rs#L13-L34) · [README 的开机启动一节](../../README.md#L38)

触发条件：`config.toml` 里 `autostart = false`，而 `HKCU\...\Run` 下已有一个 `Cronlet` 值、内容不是当前 exe 路径（例如程序换过目录、旧值没删；或用户手工加过）。

实际结果：`IsEnabled()` 的语义是“值存在**且**等于当前 exe 的带引号路径”，此时返回 `false`；`Sync(false)` 判断 `enabled == IsEnabled()` 成立就直接返回，于是**旧值留在注册表里**，登录时照样会拉起旧路径（若还存在）。README 写的是“autostart 是唯一事实来源：每次启动按它写或删 `HKCU\...\Run` 里的 `Cronlet`，所以程序目录被搬走后，下次启动就会把注册表里的旧路径改过来”——在 `autostart = false` 这一支不成立。Rust 版 `sync()` 的判断与之逐字相同，所以两边一起错。

修复建议：把“值存在”和“值等于当前路径”分开判断：`enabled == false` 时应无条件删除该值（删除不存在的值不算错，Rust 的 `set(false)` 已经这么处理 `NotFound`）。

### [P3][F9] 6 段（带秒）cron 被 Rust 接受、被 .NET 拒绝，且两份 README 说法冲突

方向　缺陷（配置语义）、文档

[段数分派](../../rust-ver/src/cron.rs#L59-L65) · .NET 侧只调 5 段的 [`CronExpression.Parse`](../../src/Cronlet/ConfigValidator.cs#L48) · [rust-ver/README 的“5/6 段”](../../rust-ver/README.md#L33) · [主 README 的“5 段”](../../README.md#L26)

触发条件：`cron = "* * * * * *"` 之类的 6 段表达式。

实际结果：Cronos 的 `Parse(string)` 只接受 5 段（`CronFormat.Standard`），.NET 版报 `cron 非法` 并以退出码 2 结束；Rust 版把第一段当秒，正常运行（矩阵 `16-six-field`：.NET EXIT 2、Rust RUNNING）。这是往“更宽松”方向的偏离：老配置不受影响，但同一份配置在两版之间可移植性被破坏，而且 [`scheduler_integration.rs`](../../rust-ver/tests/scheduler_integration.rs#L33) 正是靠 6 段表达式才能在测试里 1 秒触发一次。

修复建议：二选一并写进文档——要严格对齐就把段数限制回 5 段（测试改用可注入的时钟/直接调 `enqueue_locked`）；要保留扩展就在 `rust-ver/README.md` 的“与 .NET 版的差异”里明确列出，并同步修改主 README 的 `cron` 字段说明。

### [P3][F10] 配置文件只认 UTF-8，UTF-16（记事本“Unicode”）被拒

方向　缺陷（配置读取）、兼容性

[`read_config_text`](../../rust-ver/src/config.rs#L166-L172) · .NET 侧 [`ConfigLoader.LoadOrCreate`](../../src/Cronlet/Config.cs#L123-L127)

触发条件：用记事本“Unicode”另存（UTF-16LE + BOM）的 `config.toml`。

实际结果：.NET 的 `File.ReadAllText` 会按 BOM 自动识别 UTF-16 并正常启动；Rust 版 `String::from_utf8` 失败，报 `配置文件不是 UTF-8 编码`，退出码 2（矩阵 `04-utf16le`）。UTF-8（含 BOM）、CRLF、空文件等其余输入两版结论一致。

修复建议：要么按 BOM 分派 UTF-8/UTF-16 解码，要么在 `rust-ver/README.md` 里写明只支持 UTF-8——考虑“用户拿记事本改配置”的场景，倾向补上识别。

### [P3][F11] `overlap = "kill"` 与退出路径只终止 Job，不再直接杀进程

方向　资源管理、缺陷（overlap 语义）

[`fire_locked` 的 kill 分支](../../rust-ver/src/scheduler.rs#L753-L760) · [`stop`](../../rust-ver/src/scheduler.rs#L162-L179) · .NET 侧 [`Stop`](../../src/Cronlet/Scheduler.cs#L66-L93) 与 [`FireLocked` 的 kill 分支](../../src/Cronlet/Scheduler.cs#L252-L267)

触发条件：`ChildJob::create()` 失败（`job = None`）或 `AssignProcessToJobObject` 失败（进程已在一个不允许嵌套的 Job 里，某些受限环境/计划任务配置会出现），此时 `st.job` 为空或从未包含该进程。

实际结果：.NET 版除了 `Job.Terminate()` 还执行 `st.Process?.Kill(true)`，`Stop` 也同时遍历 `st.Process`；Rust 版 `TaskState` 只存了 `pid`（而且从未读取），`fire_locked` 只 `job.terminate()`，`stop()` 只收集 Job。Job 不可用时，`overlap = "kill"` 实际上杀不掉上一次运行，会出现同一任务两个进程并行；退出时子进程也可能活过父进程。

修复建议：`TaskState` 里改为保存进程句柄（`Child` 句柄或 `OpenProcess` + `TerminateProcess`，配合 F14 里那个死掉的 `pid`），在 kill 分支与 `stop()` 里补 `TerminateProcess`。

### [P3][F12] 输出泵线程从不 join、也不可取消，超时后可能永久泄漏读线程与管道

方向　资源管理

[`Pumps`/`pump`](../../rust-ver/src/process.rs#L35-L65) · [`spawn_pump`](../../rust-ver/src/process.rs#L67-L99) · [超时后的 2 秒宽限](../../rust-ver/src/scheduler.rs#L590-L598) · [收尾只是 kill/drop](../../rust-ver/src/scheduler.rs#L604-L607) · .NET 侧 [`readCts` + 显式 Dispose](../../src/Cronlet/Scheduler.cs#L331-L383)

触发条件：`timeout` 到期时仍有进程占着 stdout/stderr 写端（逃出 Job 的后代、或 Job 创建/分配失败），2 秒宽限不够。

实际结果：Rust 的读线程阻塞在匿名管道的 `ReadFile` 上，`JoinHandle` 被直接丢弃（不 join、也没有 `CancelSynchronousIo` 之类的取消手段），读端句柄要等线程结束才释放；.NET 版先 `readCts.Cancel()` 再 `proc.StandardOutput.Dispose()`/`StandardError.Dispose()`，阻塞读一定被打断。每一个这样的超时都会永久留下 1–2 个线程（各带 4KB 缓冲与管道句柄），且这些线程之后仍可能往 `task-<name>.jsonl` 追加内容，晚于 `task-end`。

修复建议：让 pump 持有可关闭的读端（`ReadFile` 用 `OVERLAPPED` + `CancelIoEx`，或把读端包成可在取消时 `CloseHandle` 的对象），超时/收尾时关闭读端再 join（给一个短超时即可）；至少要把“2 秒后放弃等待”写进注释并接受泄漏，而不是默默离开。

### [P3][F13] `RunNow` 的日志与气泡不一致：先写 `started=true`、kill 策略退化成“已启动”

方向　缺陷（接口语义、可观测性）

[`run_now` 的日志与返回](../../rust-ver/src/scheduler.rs#L303-L332) · .NET 侧 [`RunNow`](../../src/Cronlet/Scheduler.cs#L600-L649)

触发条件：a) 托盘点条目、进程启动失败（`pwsh` 被删、权限不足）；b) 该任务正在运行且 `overlap = "kill"`。

实际结果：a) Rust 在 `spawn_run` 之后、`rx.recv_timeout(1s)` 之前就写 `run-now started=true`，随后即使返回 `started=false` 并弹出“启动 X 失败”，日志里仍然是成功（.NET 的 `run-now` 记的是最终结果）。b) `Fire::Started { policy: Some("kill") }` 与普通启动走同一分支，气泡固定为“已启动 X”；.NET 区分成“已终止 X 的上一次运行并重新启动”。

修复建议：把 `run-now` 日志移到 `rx.recv_timeout` 之后并按最终 `started` 写；`Fire::Started` 的 `policy` 参与消息文案。

### [P3][F14] 死状态 `running_refs`/`pid`，以及重载后残留的 `states` 条目

方向　实现（死代码）、资源管理（缓慢增长）

[`Inner.running_refs`](../../rust-ver/src/scheduler.rs#L60) · [只 push/retain](../../rust-ver/src/scheduler.rs#L771-L773) / [`retain`](../../rust-ver/src/scheduler.rs#L694-L696) · [`TaskState.pid`](../../rust-ver/src/scheduler.rs#L74) · [只在两处赋值](../../rust-ver/src/scheduler.rs#L497) · [`complete` 用 `entry().or_default()`](../../rust-ver/src/scheduler.rs#L645-L668)

触发条件：静态结构问题；`states` 残留需要“重载时正好有任务在跑”。

实际结果：`running_refs` 只被 push 和 `retain`，从没有读者；`pid` 只写不读（F11 的修复会用到它，现在只是死字段）。`reload` 会 `states.clear()`，但正在跑的那次运行结束时会 `entry(key).or_default()` 把旧 `Arc` 的指针重新插回 `states`，每次“重载 + 有任务在跑”就多留一个空条目（`Arc` 指针作 key，任务对象也随之一并滞留到下次重载）。量级很小，但和 .NET 的 `Complete`（直接改调用方持有的 `State`，不回插字典）不一致。

修复建议：删掉 `running_refs`；`pid` 改造成 F11 需要的进程句柄后保留；`complete` 改成 `if let Some(state) = inner.states.get_mut(&key)`，不要在收尾路径上创建条目。

### [P3][F15] 调度循环没有 panic 兜底，一次 panic 之后静默停摆

方向　健壮性、资源管理（锁中毒）

[`loop_thread`](../../rust-ver/src/scheduler.rs#L340-L375) · 所有 `self.inner.lock().unwrap()` · .NET 侧 [`LoopAsync` 的 catch](../../src/Cronlet/Scheduler.cs#L157-L210)

触发条件：调度线程里任何一次 panic（未来引入的 bug、`chrono` 加法溢出、日志路径的意外 `unwrap`），或任何持锁线程 panic 导致 `Mutex` 中毒。

实际结果：.NET 的 `LoopAsync` 每轮 `catch (Exception)` 记 `scheduler-error` 后 1 秒重试，单次异常不会停掉调度；Rust 的循环没有 `catch_unwind`，panic 直接结束该线程，而 `windows_subsystem = "windows"` 让 panic 信息没有 stderr 可去——托盘还在、菜单还能开、`upcoming` 还能显示，但任务再也不会触发。锁中毒后情况更糟：所有 `lock().unwrap()` 都会 panic，托盘 UI 线程里的 `upcoming()` 一旦 panic（`extern "system"` 回调里 panic 会 abort）整个进程直接消失。这与 `rust-ver/README.md`“没有 AppDomain 未处理异常兜底”的已知差异方向一致，但“静默”这一层是 .NET 没有的。

修复建议：`loop_thread` 的循环体包 `catch_unwind` 并记一条 `scheduler-error`（panic 信息用 payload 取字符串），保持“出错重试”的语义；`inner` 的锁访问统一走一个帮助函数，把中毒转成“取回 guard 并记日志”，而不是 `unwrap`。

### [P3][F16] `dispatch` 在持锁状态下写日志，把日志 IO 带进调度临界区

方向　实现、资源管理（阻塞）

[`dispatch` 里的 overlap 日志](../../rust-ver/src/scheduler.rs#L391-L402) · [`enqueue_locked` 的错误日志](../../rust-ver/src/scheduler.rs#L781-L806) · .NET 侧 [`DispatchDue` 把日志放到锁外](../../src/Cronlet/Scheduler.cs#L212-L232)

触发条件：任一任务命中 `skip`/`queue`，或 `cron` 解析/入队失败；同时托盘正在打开菜单（`upcoming()` 要拿同一把锁）。

实际结果：`dispatch` 是在 `loop_thread` 持有 `inner` 的 `MutexGuard` 时被调用的，里面的 `self.log.event(...)` 会走 `Log::append`：`create_dir_all` + 文件大小检查 + 打开/追加/关闭，碰上轮转还要读 2MB 写 2MB。这段时间里托盘的 `upcoming()`、`run_now()` 全部阻塞。.NET 版特意把 `overlap` 事件收集起来、出锁后再写，并把这约定写进了 `Scheduler` 的类注释（“调度热路径的日志都在锁外”）。目前锁序仍是 `inner → log.gate`，没有环，所以只是延迟问题，不是死锁。

修复建议：与 .NET 同形——`dispatch` 里只收集待记的事件，出锁后统一写；`enqueue_locked` 的 `schedule-none`/`enqueue-error` 同理（这两条是冷路径，但也可以一起挪）。

### [P3][F17] 发布链路没有 Rust 产物；`rust-ver/README.md` 的测试数量已过时

方向　实现（构建/发布）、文档

[`rust` 作业](../../.github/workflows/build.yml#L57-L96) · [`release` 作业](../../.github/workflows/build.yml#L100-L143) · [`rust-ver/README.md`](../../rust-ver/README.md#L8)

触发条件：打 `v*` 标签发布。

实际结果：`rust` 作业最后一步把 `cronlet.exe` 作为 workflow artifact `cronlet-rs-windows-amd64` 上传，但 `release` 作业只 `needs: build`，只下载/上传 .NET 的两个产物；Rust 二进制永远不会出现在 Release 里，也没有在任何文档里出现。另外 `rust-ver/README.md` 写“cargo test # 69 个单元测试”，实际是 70 个单元测试 + 1 个集成测试。

修复建议：要么把 `rust` 加进 `needs` 并把第三个产物挂上 Release（同时在主 README 写明三个产物），要么删掉 Upload 步骤，避免“构建了但没人用”的悬空产物；测试数量改为与 `cargo test` 一致的写法（或干脆不写数字）。

## 待确认

1. **重载成功多弹一个“配置已重载”气泡。** [`reload_async`](../../rust-ver/src/tray.rs#L400-L409) 在成功分支投递 `NIIF_INFO` 气泡，.NET 版成功时静默（[`TrayContext.Reload`](../../src/Cronlet/TrayContext.cs#L222-L238) 只在 `error` 非空时提示）。这是正向的交互改进，但属于行为偏离；若维护者认可，建议同时改 .NET 版而不是留成差异。
2. **Explorer 重启后托盘图标不会重建。** [`wndproc`](../../rust-ver/src/tray.rs#L170-L202) 没有处理 `TaskbarCreated` 注册消息，图标在 explorer.exe 崩溃/重启后会消失到进程退出。.NET 侧用 DotTray 3.0.0，本机没有源码，无法确认它是否处理；两版是否一致需要实测。
3. **`user_interactive()` 的失败兜底方向与 .NET 相反。** [`main.rs`](../../rust-ver/src/main.rs#L29-L56) 在 `GetProcessWindowStation`/`GetUserObjectInformationW` 失败时返回 `false`（按 headless 跑）；.NET 的 `Environment.UserInteractive` 用的是同一套窗口站可见位判断，但失败路径回落为 `true`（交互）。两条失败路径都只在该进程没有可见窗口站时出现，本机无法构造，故列待确认。
4. **`truncate_line` 对每条短行都 `to_string()`。** [`log.rs`](../../rust-ver/src/log.rs#L127-L145) 的早退分支也会复制一份字符串，.NET 版直接返回原引用；高输出任务每行多一次分配（未量化，量级小于 F6）。
5. **EOF 处不完整的多字节尾序列被直接丢弃。** [`spawn_pump`](../../rust-ver/src/process.rs#L74-L95) 在 `read` 返回 0 后不再刷新 `Utf8Decoder` 的 `pending`，.NET 的 `StreamReader` 会把残缺尾序列解成 U+FFFD。只影响“任务在字符中间断流”的极端情况。
6. **超时计时起点比 .NET 早。** [`run_task`](../../rust-ver/src/scheduler.rs#L439) 在 `spawn` 之前就 `Instant::now()`，.NET 在 `proc.Start()` 成功之后才建超时 CTS（[`Scheduler.cs`](../../src/Cronlet/Scheduler.cs#L331-L344)），差值是一次 `cmd.exe` 启动（毫秒级）。
7. **生成的 `config.toml` 模板尾部差一个换行。** 首次启动时 .NET 写 2101 字节、Rust 写 2102 字节，正文逐字符相同，Rust 版末尾多一个换行（[`DEFAULT_TEMPLATE`](../../rust-ver/src/config.rs#L7-L50) 的原始字符串包含尾部换行）。不影响解析。
8. **重载 30 秒窗口内条目仍可点**（上一轮 F3 的未修复项）在 Rust 版同样存在：`run_now` 返回“配置正在重载，未执行”，但菜单条目不置灰。
9. **`upcoming` 没有上限**（上一轮待确认 2）在 Rust 版同样存在：[`upcoming()`](../../rust-ver/src/scheduler.rs#L232-L248) 每次交互投影并排序整个队列。

## 已复核（未发现问题的部分）

### 缺陷

- cron 其余语义逐条对照，结论一致：5 段的 `*/5`、`*/0` 报错、`5/15` 的“从中段起到上限”、`0 0 * * 7` 与 `0` 同为周日、`0 0 * JAN MON`、`0 0 * * MON-FRI`、`0 0 * * */2`、`0 0 1-31 * MON`（DOM/DOW 交集）、`0 0 1-31 * 0-6`、`0 0 * * 1-7`、多空格分隔、`0 0 31 2 *` 与 `0 0 30 2 *` 返回 `None`、`@yearly/@annually/@monthly/@weekly/@daily/@midnight/@hourly`、`@DAILY`（宏大小写不敏感）、`@every 5m` 报错、越界值报错、`next_after` 的严格大于语义（from 正好落在触发点上时取下一次）、闰年 2 月 29 日、`Asia/Shanghai` 无 DST 场景。
- 抖动钳制公式与 .NET 逐字一致：`room = (next - nominal).num_seconds() - 1`，`min(configured, room)`，无余量取 0；`clamp_jitter` 的 4 种边界与 .NET 的对应测试一致。
- overlap 三策略的状态机一致：`skip` 返回并保留队列条目，`queue` 置 `pending` 并在 `complete` 里补跑，`kill` 递增 run_id 后新起一次；`running` 计数、`run_id` 复检、`deferred`（重载期间延后补跑）与超时恢复的路径一致；重载期间 `dispatch`/`run_now` 都被挡住。
- 通知判定一致：`notify_if_not` 优先、`notify_if` 非空即白名单、任务级覆盖顶层、退出码与上一次相同则不再弹（`last_exit` 只在未被停止时更新）、超时按 `exit = -1` 参与判定。
- 日志：同一份 14MB 输出的两版 `task-<name>.jsonl` **逐字节相同**（3,715,464 字节、447 行、0 行残缺、447 条截断、单条记录 8309 字节、`line` 字段 8204 字节）；`ts` 的 RFC3339 毫秒加时区格式、字段顺序（`ts`/`event` 在前）、转义表、`log-error.txt` 行为一致；4MB→2MB 的裁剪区间（哨兵字节加只保留完整行）与 .NET 的 `RotateRange` 等价，轮转后无 `.rotating` 残留。
- 配置：25 种输入（缺失、空文件、BOM、CRLF、重复键、未知顶层/任务键、类型错误、非法/超长/重名、`upcoming = 0`、`[[tasks]]` 写成 `[tasks]`、`tasks = 5`、`timeout` 上限、`cwd` 不存在、空 `command`、`notify_if` 元素类型、非法 `overlap`、tab 分隔）两版结论与文案完全一致，退出码都是 2；`disabled` 的“永不触发”表达式两版都放行；未知键的提示文案也一致。
- 单实例：第二个 `--headless` 实例两版都返回 0 并写 `instance-exit (already-running)`；配置错误退出码 2、已有实例退出码 0 与 README 一致。
- 托盘菜单的**静态结构**：`upcoming` 条目（`▶ HH:mm:ss  任务名`，非当天用 `MM-dd HH:mm:ss`）→ 分隔线 → 开机启动（勾选态取 `config.autostart`）→ 打开配置文件/脚本目录/日志目录 → 分隔线 → 重载配置 → 分隔线 → 退出，与 .NET 的 `TrayContext` 构造顺序一致；无 upcoming 时不留前导分隔线；悬浮提示都是 `Cronlet <版本>`。

### 实现

- 没有发现“只为测试存在的生产代码”：`pub` 项都有生产调用或作为库接口存在；`assembler`/`log` 的内部函数暴露给测试的方式与 .NET 的 `internal` + `InternalsVisibleTo` 等价。
- `process::spawn` 用 `raw_arg` 整条传 `/s /c "..."`，与 .NET 的 `Arguments` 拼接一致，避免了 Rust `Command::arg` 自动加引号导致的双引号问题；`CREATE_NO_WINDOW` 对齐 `CreateNoWindow`；默认 cwd 为 exe 目录。
- 图标：`icon::extract` 的 `ExtractIconExW`（取大图标、释放小图标）与 .NET `AppIcon.Extract` 逐行对应；取不到时退回内嵌 ICO（.NET 没有这条兜底，属于合理增强）。
- `manifest`（DPI PerMonitorV2 / longPathAware）在 `build.rs` 里以 `/MANIFESTINPUT` 链接，`rc.exe` 缺失时静默跳过，不影响功能。
- 两版都用“每任务一条队列记录 + 派发后重排”的模型，没有并存的第二套调度机制；Rust 侧没有 async runtime，线程模型（1 个调度线程 + 每次运行 1 个线程 + 2 个泵线程）比 .NET 的 Task 更直白，代价见 F6/F12。
- 遗留的小重复：[`Inner`](../../rust-ver/src/scheduler.rs#L54-L65) 同时持有 `config`（含 `tasks`）与 `tasks: Vec<Arc<TaskConfig>>`，前者只用于 `upcoming`/通知默认值；不构成缺陷，但换配置时要记得两者一起换（`reload` 里确实一起换了）。

### 资源管理

- Job/进程句柄：`ChildJob` 在 `Drop` 里 `CloseHandle`（KILL_ON_JOB_CLOSE 生效），`run_task` 在 `complete` 之前显式 `drop(child)`/`drop(job)`；`assign` 失败与 `job-create-failed` 都有日志。除 F11/F12 两个缺口外没有发现句柄泄漏。
- 内存上限：单行缓冲 12288 字符/泵（约 12–48KB），日志轮转窗口固定 2MB+1 字节（`vec![0u8; length - read_from]`），没有无界缓存；`upcoming()` 的临时列表与任务数成正比（与 .NET 相同）。
- 等待：调度循环的 `cond.wait_timeout` 最长 60 秒且有 `notify_all`，重载等待 30 秒，超时后读线程最多再等 2 秒，没有发现无限期阻塞（F12 是“放弃等待后线程仍存活”的泄漏，不是阻塞主流程）。
- 锁序：只有 `inner → log.gate`，`Log` 不回调调度器，没有反向获取；`Condvar` 的等待都在持锁下用“检查谓词 → wait_timeout”的写法，没有丢失唤醒（`reload` 的 `running == 0` 判断在等待前、`complete` 在归零时 `notify_all`）。
- 注册表/配置写入：`set_autostart` 先写 `config.toml.tmp` 再 `fs::rename`，中途失败原文件完整，临时文件名与 .NET 的 `path + ".tmp"` 相同。

## 构建、测试与探针

以下命令均在本机执行（`S:\local\repos\cronlet`，pwsh 7）：

| 命令 | 结果 |
| --- | --- |
| `cd rust-ver; cargo build --release` | 成功（`target/release/cronlet.exe`，684,544 字节） |
| `cd rust-ver; cargo test` | 70 个单元测试 + 1 个集成测试全部通过（`scheduler_integration::runs_a_task_and_writes_its_output` 0.86s） |
| `cd rust-ver; cargo clippy --all-targets -- -D warnings` | 无告警 |
| `cd rust-ver; cargo fmt --check` | 无差异 |
| `dotnet build Cronlet.slnx -c Release --nologo` | 成功，0 警告 0 错误（15.83s） |
| `dotnet test Cronlet.slnx -c Release --nologo` | 106 通过 / 0 失败 / 0 跳过（4.92s），上一轮为 99 |

探针（脚本都在 [scripts/](scripts)，构建产物与输出在 `%TEMP%\cronlet-review-34e093`，未入库；审查结束后已删除）：

| 脚本 | 内容与结论 |
| --- | --- |
| [run-cron-probe.ps1](scripts/run-cron-probe.ps1) | .NET 引用 Cronos 0.13.0、Rust 直接编 `cron.rs`，共 7 组（表达式 × 起始时刻 × 时区）、75 次表达式求值，逐条打印 next times 并 diff。A-main 的 49 个表达式里 13 个结果不同（F1 的 3 个、F2 的 7 个、F3 的 2 个、F9 的 1 个，其余报错文案差异已归一）；B-strict 完全一致；C 组（春季缺口）5 个表达式、D/D2 组（秋季重复小时）3 个表达式取值不同（F4）；C2（切换之后）与 E-leap 一致。 |
| [run-config-probe.ps1](scripts/run-config-probe.ps1) | 30 份 `config.toml` 分别喂给两版真实进程（`--headless`，独立临时目录），比较退出码、`config-error` 文案、生成模板哈希：25 份一致，5 份不一致（F1 的 `?`、F2 的环绕区间、F3 的 2044 年表达式、F9 的 6 段、F10 的 UTF-16）。 |
| [run-log-probe.ps1](scripts/run-log-probe.ps1) | 同一任务（700 × 20,000 字节）在两版各跑一次：日志文件逐字节相同；`durationMs` .NET 2330 / Rust 12736（F6）。 |
| [run-asm-probe.ps1](scripts/run-asm-probe.ps1) | 直接编 `assembler.rs` 量超长行耗时（F6 的表格）。 |
| [run-jitter-probe.ps1](scripts/run-jitter-probe.ps1) | 以 path 依赖调用 rust-ver 库：`pick_jitter(9)` 恒为 0、`pick_jitter(59)` 只有 3 个值（F5）；截断点落在 `e` 与 U+0301 之间，确认按字符边界而非字形簇（已知有意差异，见下）。 |
| [run-exitcode-probe.ps1](scripts/run-exitcode-probe.ps1) | 第二个 `--headless` 实例两版都返回 0 并写 `instance-exit`。 |

已知有意差异的评估（按用户要求不重复计入发现）：

- **按 Unicode 字符边界截断**：实测由 `a` 加 3000 个 `e`+U+0301 组成的行截到 8192 字节时，尾字符是 U+0065（少掉 U+0301），.NET 会退到 8190 字节保住整个簇。影响是组合字符可能被切开，CJK/emoji 不受影响。可接受为 P3 级差异，但建议把例子写进 `rust-ver/README.md`。
- **无 AppDomain 兜底**：方向一致，但 Rust 侧连“调度循环单次异常继续跑”都没有，见 F15。
- **`user_interactive` 用窗口站可见性**：与 .NET 的 `Environment.UserInteractive` 是同一套判断，不算差异；只有失败兜底方向相反，见待确认 3。

## 未验证项

- 真实桌面上的托盘交互：菜单实际弹出内容/顺序/勾选、点击条目后的气泡、`upcoming` 是否与队列一致、重载期间点击、explorer 重启后的图标、双显示器/高 DPI 下的菜单坐标。本机只做了代码结构复核，没有启动托盘做端到端点击。
- DST 结论来自按 2026 年美国太平洋规则自写的 chrono 时区（`scripts/cron-probe-rust/src/main.rs` 里的 `Pst`），不是 chrono 的 `Local`；`Local` 走同一段 `LocalResult` 分支，但“真实 Windows 时区下 `Local` 给出的 `LocalResult` 分类是否与探针一致”没有直接验证。
- `overlap = queue/kill` 的端到端行为没有构造场景（只做了代码路径核对）；上一轮对 .NET 侧做过 queue 的端到端验证。
- 30 秒重载超时、超时后读线程泄漏（F12）、`AssignProcessToJobObject` 失败（F11）都只按代码路径论证，没有构造运行环境。
- Rust 版在 CI（`windows-latest`）上的 `cargo test`/`clippy` 未实际运行；只在本地（rustc 1.100.0）验证。
- 本机注册表未被修改：两版启动时的 `autostart` 同步只做只读比对（`autostart = false` 且值不等于当前 exe 路径时 `Sync` 直接返回，见 F8），没有写入；F8 的结论完全来自代码。
- `S:\local\app\cronlet`（live 目录）全程未触碰；探针用的是 `%TEMP%` 下的独立副本。

## 环境备注

- 审查开始时 `rust-ver\target\release\cronlet.exe` 已有一个**非本次启动**的实例在跑（PID 94224，创建于 19:56:28），并在 `rust-ver\target\release` 留下 `config.toml`/`cronlet.lock`/`logs`。为避免干扰，配置探针只复制 exe 而不是整个 `target/release` 目录；该进程未被终止（不是本次审查启动的），`target/` 属于 `.gitignore` 范围。
- 结束时工作区只新增本目录（`?? code-reviews/2026-12-05-19-57-31_34e093/`），没有修改任何已有文件，没有 `git add`/`commit`/`push`。