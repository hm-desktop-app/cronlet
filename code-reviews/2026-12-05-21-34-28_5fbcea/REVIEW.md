# Cronlet 审查（5fbcea2）：Rust 转正、cron 改用 cron crate

- 审查提交：`5fbcea244cfe81aef619844302d3f0e0bd0bea9f`（`main`，短 SHA `5fbcea`）
- 审查开始时间：2026-12-05 21:34:28 +08:00（Asia/Shanghai）
- 审查范围：`7f402c1..5fbcea2` 两个提交（`0375879` 目录重组 + 引入 `cron` crate、`5fbcea2` README 调度图），并整库复核 [src](../../src)、[tests](../../tests)、[build.rs](../../build.rs)、[Cargo.toml](../../Cargo.toml)、[build.yml](../../.github/workflows/build.yml)、[README.md](../../README.md)、[AGENTS.md](../../AGENTS.md)、[.gitignore](../../.gitignore)、[.editorconfig](../../.editorconfig)；另按 AGENTS.md 先逐条复核上一轮 17 项修复（[RESPONSE.md](../2026-12-05-19-57-31_34e093/RESPONSE.md)）。
- 审查开始时工作区：`git status --porcelain=v1` 无输出（干净）。被忽略的本地物：`.prototype/`、`app.toml`、`artifacts/`、`target/`、空目录 `.dsh-notes/`。
- live 实例（`S:\local\app\cronlet\content\Cronlet.exe`，PID 85488，21:27:30 启动）与 live 目录全程未停止、未替换；配置探针只用 live `config.toml` 的副本。
- 审查期间的一次越界注册表写入与恢复见「环境备注」。

## 上一轮修复复核（17 项 + 9 项待确认）

`src/cron.rs` 被整体删除、改用 `cron` crate，F1/F2/F3/F4/F9 的修复载体已不存在；其余 12 项在原文件里逐条核对。

| 项 | 结论 | 依据 |
| --- | --- | --- |
| F1 `?` 通配符 | 载体已删除，行为反转 | `cron` crate 只在日/周字段接受 `?`（见探针），秒/分/时/月仍报错；README 把 `?` 写成全局等价 `*`，见 F2 |
| F2 环绕区间 | 载体已删除，行为反转 | `0 0 0 * * 5-1` 现在报 `Invalid range for Days of Week: 5-1`；README 已写明不支持，行为与文档自洽 |
| F3 搜索上限 400 年 | 载体已删除，结论过时 | `cron` crate 年限固定 1970–2100；`0 0 29 2 MON` 从 2026 起仍给出 2044，`0 0 0 31 2 *` 4µs 返回 `None`，[validate.rs:86](../../src/validate.rs#L86) 的判定仍然成立 |
| F4 夏令时 | 载体已删除，结论不成立 | 缺口从「夹到切换瞬时」改为「整条跳过」；回拨通常只触发一次，但重复小时的第二个小时里 `next_after` 返回过去时刻，见 F1 |
| F5 抖动随机源 | 仍成立 | [pick_jitter](../../src/scheduler.rs#L987) 仍是 xorshift64 + splitmix 种子 |
| F6 行组装器 O(n²) | 仍成立 | [assembler.rs:45](../../src/assembler.rs#L45) 用 `len` 计数 |
| F7 重载写 Run 键 | 仍成立 | [tray.rs:425](../../src/tray.rs#L425) 重载成功分支调用 `autostart::sync` |
| F8 关闭时清旧值 | 仍成立 | [autostart.rs:31](../../src/autostart.rs#L31) 只有「开启且已是当前 exe」才早退 |
| F9 6 段 cron | 载体已删除，方向反转 | 现在只接受 6 段（秒必填）、5 段报错，配置与模板已迁移；上轮「收窄为 5 段」的结论过时 |
| F10 UTF-16 配置 | 仍成立 | [config.rs:175](../../src/config.rs#L175) 按 BOM 分派 |
| F11 kill/stop 的进程兜底 | 仍成立 | [process.rs:45](../../src/process.rs#L45) 的 `ProcessHandle` + [RunHandle::terminate](../../src/scheduler.rs#L83) |
| F12 读线程可取消 | 仍成立 | [Pumps::finish](../../src/process.rs#L129) 用 `CancelSynchronousIo` 打断后 join |
| F13 run-now 日志与文案 | 仍成立 | [run_now](../../src/scheduler.rs#L342) 在 `recv_timeout` 之后才写 `run-now`，kill 有专门文案 |
| F14 死状态与残留条目 | 仍成立 | 无 `running_refs`；[complete](../../src/scheduler.rs#L711) 用 `get_mut`，不回插条目 |
| F15 调度循环兜底 | 仍成立 | [loop_thread](../../src/scheduler.rs#L402) 每轮 `catch_unwind`；所有 `inner` 锁经 [lock()](../../src/scheduler.rs#L372) 取回中毒 guard |
| F16 锁内写日志 | 仍成立 | [dispatch](../../src/scheduler.rs#L853) 只收集 `Event`，出锁后 `flush` |
| F17 发布链路 | 成立且更完整 | `release` 作业现在 `needs: rust` 并上传 Rust 产物；但 README 写的资产名与实际不符，见 F3 |

上一轮 9 项待确认：1 重载成功气泡（已删除）、2 Explorer 重启后重建图标（[wndproc](../../src/tray.rs#L215) 已处理 `TaskbarCreated`）、3 `user_interactive` 失败兜底（[main.rs:55](../../src/main.rs#L55) 返回 `true`）、4 短行多余分配（`Cow`）、5 EOF 残缺尾序列（[utf8.rs:62](../../src/utf8.rs#L62)）、6 超时计时起点（[scheduler.rs:552](../../src/scheduler.rs#L552) 在 `spawn` 之后）、7 模板尾换行（`DEFAULT_TEMPLATE` 无尾换行且有测试）均确认仍成立；8「重载窗口内条目仍可点」与 9「`upcoming` 无上限」维持未修复，本轮不重复计入发现（见待确认 3）。

## 发现

共 5 项：P2 1 项、P3 4 项。

### [P2][F1] 夏令时回拨的第二个小时里 `next_after` 会返回过去时刻，`dispatch` 变成死循环（持锁 + 无界内存）

方向　缺陷（时序、资源管理）

[`next_after_in`](../../src/cron_expr.rs#L42-L51) · [`enqueue_locked`](../../src/scheduler.rs#L879-L904) · [`dispatch`](../../src/scheduler.rs#L853-L877) · [README 的夏令时描述](../../README.md#L74)

触发条件：本机时区有夏令时回拨，进程在该日「重复小时」的第二个小时里启动或重载配置，且有任务的下一次墙钟命中落在这一小时内、且墙钟分钟数大于当前分钟（例如 01:30 的任务在 01:00–01:29 PST 启动，或任何 `0 * * * * *` 这类每分钟任务）。

实际结果：`cron` crate 的 `Schedule::after(...).next()` 对歧义墙钟时刻返回**靠前的**那个实例，且不检查它是否晚于起点。探针（`scripts/cron-probe`，按 2026 年美国太平洋规则构造的 `TimeZone`）复现 3 例：

| 输入时刻（UTC） | 表达式 | `next_after` 返回 |
| --- | --- | --- |
| 2026-11-01T09:00:00Z（01:00 PST，第二次） | `0 30 1 * * *` | 2026-11-01T08:30:00Z（早 30 分钟） |
| 2026-11-01T09:29:59Z | `0 30 1 * * *` | 2026-11-01T08:30:00Z（早 59 分钟） |
| 2026-11-01T09:00:00Z | `0 * * * * *` | 2026-11-01T08:01:00Z（早 59 分钟） |

这一结果被 [`enqueue_locked`](../../src/scheduler.rs#L888-L903) 直接当作 `nominal` 入队（只加了 jitter，未校验是否已过去）。调度线程醒来后 [`loop_once`](../../src/scheduler.rs#L449) 看到 `when <= now`，进入 [`dispatch`](../../src/scheduler.rs#L856-L874)：弹出队首 → `fire_locked`（第一次 `Started`，此后都是 `Overlap`）→ 立即重新入队，而重新算出的 `nominal` 仍然是同一个过去时刻。`dispatch` 的 `while` 只有 `when > Utc::now()` 才 break，因此整段循环在**持有 `inner` 锁**的状态下无法退出，直到重复小时结束（最长约 1 小时）。期间：

- 每次迭代向 `events` 压入一个带 `String` 的 `Event`（[scheduler.rs:868](../../src/scheduler.rs#L868)），`dispatch` 不返回就不会 `flush`，内存无界增长；
- 托盘 `upcoming()`（[tray.rs:266](../../src/tray.rs#L266)）与 `run_now()` 都要拿同一把锁，菜单点开即卡死；`stop()`（[scheduler.rs#L196](../../src/scheduler.rs#L196)）也拿不到锁，「退出」菜单无法正常结束进程；
- 任务本身不会真正启动（`plans` 要等 `dispatch` 返回才 spawn），只会看到进程 CPU 占满、内存上涨。

这是相对上一轮实现的**回归**：被删除的 `rust-ver/src/cron.rs` 里有 `if utc > from { return Some(utc); }`（`git show 7f402c1:rust-ver/src/cron.rs`），显式丢掉了不晚于起点的候选。中国时区没有夏令时，所以日常不可见；README 第 74 行「回拨造成的重复墙钟时刻只触发一次」在通常路径（第一次 01:30 之前入队）成立，但正是这条歧义路径留下了缝隙。

修复建议：

1. 在 `enqueue_locked` 里保证 `nominal` 严格晚于 `now`：`while nominal <= now { nominal = next_after(schedule, nominal)? }`（给一个次数上限，取不到就按 `schedule-none` 处理）；
2. `dispatch` 里对「重新入队后仍然 `when <= now`」加一条防御：直接 break 并记一条 `scheduler-error`，避免任何时钟/库行为把调度线程锁死；
3. 补一条用自定义 `TimeZone`（回拨规则）的回归测试，直接断言 `next_after_in` 的返回值严格晚于 `from`；`scripts/cron-probe` 的三个 `PAST!` 用例可直接改成断言。

### [P3][F2] README 的 cron 语法描述比解析器窄：年字段、`@daily` 等宏、全名、`?` 的适用范围

方向　缺陷（配置语义）、文档

[`cron_expr::parse`](../../src/cron_expr.rs#L11-L34) · [README「cron 语法」](../../README.md#L58-L74) · [配置模板](../../src/config.rs#L7-L49)

触发条件：照 README 写表达式不会出错；但按 `cron` crate 的实际能力写，会出现文档没写的行为。探针（`scripts/cron-probe`）与配置校验探针（`scripts/config-probe`）结果：

| 写法 | README | 实际 |
| --- | --- | --- |
| `0 0 0 * * * 2030`（7 段，年） | 未提及（只写 6 段） | 接受；`validate` 通过，下次触发 2030-01-01 00:00 +08 |
| `@daily` / `@hourly` | 未提及 | 接受（探针 `@daily OK`） |
| `MONDAY`、`January`（全名） | 未提及（只列 `JAN`–`DEC`、`SUN`–`SAT`） | 接受 |
| `? * * * * *`、`* ? * * * *`、`* * ? * * *`、`0 0 0 * ? *` | 第 71 行写成 `?` 等价 `*`（未限定字段） | 全部报错 `字段数量或取值非法` |
| `0 0 0 1 1 * 2020`（年已过） | 未提及 | 语法接受，随后被判 `cron 永远不会触发` |

另外，`cron` crate 的解析错误只回显表达式与插入符（如 `*/5 * * * *` 后面一行 `^`），[cron_expr.rs:17-30](../../src/cron_expr.rs#L17-L30) 把它们过滤掉后只剩兜底文案「字段数量或取值非法」；因此「段数不对」「`?` 写在错误字段」「`#`」这几种错误在界面上无法区分。

修复建议：二选一并同步文档与测试——a) 不需要年字段时，在 `cron_expr::parse` 里显式要求 `trimmed.split_whitespace().count() == 6`，与 README/模板一致；b) 保留则把「可选第 7 段年（1970–2100）」「`?` 仅限日/周」「支持 `@daily`/`@hourly` 等宏与全名」写进 README。无论哪种，段数错误建议单独给文案（例如「cron 需要 6 段，实际 N 段」），不要复用「取值非法」。

### [P3][F3] README 写的发布产物名与 workflow 实际产出的资产名不一致

方向　缺陷（文档）、发布

[README 构建/发布](../../README.md#L167) · [`release` 作业](../../.github/workflows/build.yml#L54-L82)

触发条件：打 `v*` 标签发版后按 README 找 `cronlet-windows-amd64.exe`。

实际结果：workflow 用 `gh release upload "$TAG" dist/cronlet.exe#Cronlet.exe`（[build.yml:76](../../.github/workflows/build.yml#L76)、[:80](../../.github/workflows/build.yml#L80)），`#` 后面是**资产显示名**，所以 Release 里的附件叫 `Cronlet.exe`；`cronlet-windows-amd64` 只是 Actions 的 workflow artifact 名（[build.yml:50](../../.github/workflows/build.yml#L50)）。README 第 167 行写的 `cronlet-windows-amd64.exe` 是重组前 .NET 工作流的资产名（现存 release `v2026.11.17-2` 的资产确实是 `cronlet-windows-amd64.exe` 与 `...-aot.exe`）。

补充：`0375879` 之后还没有打过 `v*` 标签，`release` 作业从未真正执行过（`gh run view 47525736760` 显示该作业 `skipped`），所以这条路径只做了静态核对。

修复建议：把 README 改成实际资产名 `Cronlet.exe`（或把 `#` 标签改成 `cronlet-windows-amd64.exe`，两者取一，保持单一事实来源）；下次发版时确认 `release` 作业在 ubuntu 上的 `gh` 行为。

### [P3][F4] 调度图与实际时序不符：重新入队发生在派发时，queue 补跑不经过队列

方向　缺陷（文档）

[README 调度图](../../README.md#L85-L105) · [`dispatch`](../../src/scheduler.rs#L866-L873) · [`complete` 的补跑](../../src/scheduler.rs#L737-L753)

触发条件：按图理解调度行为。

实际结果：

1. 图中 `H --> L`、`I --> L`、`N --> L` 都把「重新入队」画在任务结束或放弃之后，实际是 `dispatch` 在 `fire_locked` 之后**立即** `enqueue_locked`（[scheduler.rs:871-873](../../src/scheduler.rs#L871-L873)），与运行线程并发；下一次触发通常在上一次还没结束时就已经排在队列里，这正是 `overlap` 存在的理由。`N --> L` 这条边在代码里没有对应动作。
2. `queue` 的「本次结束后补跑」不经过队列：`complete` 在 [scheduler.rs:737-753](../../src/scheduler.rs#L737-L753) 里对 `pending` 直接 `fire_locked` + `spawn_run`，立即起下一次运行；图中 `I --> L` 把补跑画成「按 cron 重新入队后由队列触发」，读起来像要等下一次 cron。
3. 等待分支少画了重载时的 200ms 轮询（[scheduler.rs:440](../../src/scheduler.rs#L440)）；`run-now`（托盘点击）这条入口也没画（正文有说明）。

修复建议：把「派发后立即重新入队」单独画成一个节点，`N` 只连到「任务结束」；`queue` 补跑画成 `complete --> 新运行`；补上 `reloading` 的等待分支。

### [P3][F5] 仓库元数据未随重组清理：Cargo.toml 缺字段、`cargo package` 会打包审查记录、`.editorconfig` 残留 `[*.cs]` 段

方向　实现（可维护性）、打包

[Cargo.toml](../../Cargo.toml) · [.editorconfig](../../.editorconfig#L7-L15) · [.gitignore](../../.gitignore)

触发条件：执行 `cargo package`（当前 CI 不执行，属潜在问题）或新读者按 `.editorconfig` 配置编辑器。

实际结果：

- [`Cargo.toml`](../../Cargo.toml#L1-L5) 只有 `name`/`version`/`edition`/`description`，没有 `license`、`repository`、`publish`；`cargo package --list` 打出 `warning: manifest has no license, license-file, documentation, homepage or repository`。
- `cargo package --list` 会把 `code-reviews/` 下的审查记录（`git ls-files` 里 40 个 markdown + 少量探针脚本）打进包；`.prototype/`、`artifacts/`、`app.toml` 因在 `.gitignore` 里而被正确排除（这一项重组做对了）。
- [`.editorconfig`](../../.editorconfig#L7-L15) 的 `[*.cs]` 段已没有对应源码（9 条 `dotnet_diagnostic.*` + 3 条 `csharp_style_*`），成了死配置；文件末尾的通用格式设置（UTF-8、LF、4 空格、去尾空格、末尾换行）对 Rust 仍然有效，但没有 `[*.rs]` 段。

修复建议：给 `Cargo.toml` 补 `license`、`repository`，若这个 crate 不发布就写 `publish = false` 并给 `[package]` 加 `exclude = ["code-reviews/**"]`；删掉 `.editorconfig` 的 `[*.cs]` 段，需要的话补一个 `[*.rs]` 段。

## 待确认

1. **`cron` crate 的年限 2100 会成为远期上限。** `Years::inclusive_max()` 是 2100，`next_after` 在 2100 年后返回 `None`。从 2026 年起 `0 0 0 29 2 MON` 仍能算出 2044（探针 1µs），但到 2073 年之后同一表达式会被 [validate.rs:86](../../src/validate.rs#L86) 判成「永远不会触发」并拒绝整份配置。当前不可复现，故不计入发现。
2. **重载会清空通知去重状态。** [reload](../../src/scheduler.rs#L249-L253) 里 `states.clear()` 会丢掉 `last_exit`，重载后同样的退出码会再弹一次通知；README「只有退出码与上一次不同才真的弹」没有定义重载算不算「上一次」。
3. **托盘线程的同步等待。** [`run_now`](../../src/scheduler.rs#L342) 在 UI 线程最多等 1s，[`upcoming()`](../../src/tray.rs#L266) 也要拿 `inner` 锁；这是上一轮已记录的未修复项（.NET 版同形），F1 触发时它会把「卡顿」升级成「冻死」，但本身不单独计为发现。
4. **`release` 作业未实测。** 重组后没有 `v*` 标签，`gh release view/upload` 在 ubuntu runner 上的行为（含 `#资产名` 语法、`permissions: contents: write`）只做了静态核对。

## 已复核（未发现问题的部分）

### 缺陷

- cron 语法矩阵（`scripts/cron-probe`，固定 UTC+8 与自建太平洋时区）共 51 例：5 段/8 段被拒、6 段通过；周字段 1=周日…7=周六、`1-7` 等价 `*`、`0` 被拒；日/周交集（`0 0 0 1 * MON` → 2027-02-01 00:00 +08）正确；`L`/`W`/`#`/`5-1`/`*/0`/`32` 全部报错；`0 0 0 31 2 *`、`0 0 0 30 2 MON`、`0 0 0 31 4 *` 在 3–7µs 内返回 `None`，`validate` 不会因此长时间阻塞；`after()` 在正常路径严格晚于起点（正中触发点 → 下一次、每秒任务 → 下一秒）。
- 配置矩阵（`scripts/config-probe`，用 cronlet 库的 `config::load_or_create` + `validate::validate`）共 13 份：live 副本原样通过（3 个任务、2 个启用、`autostart = true`、约 7ms）；5 段/`L`/`W`/`#`/`5-1`/`0 0 0 31 2 *` 被拒，7 段年、`?`、`@daily`、`29 2 MON` 通过（与 F2 的说明一致）。
- 配置错误 → 退出码 2：用 `target/release/cronlet.exe` 分别喂 3 份必然失败的配置，均在 1s 内以退出码 2 结束，`runner.jsonl` 里的 `config-error` 文案与库探针一致；这条路径在 `autostart::sync` 之前，不会碰注册表。
- overlap 状态机、`run_id` 复检、`deferred`（重载期间延后补跑）、通知判定（`notify_if_not` 优先、`notify_if` 白名单、任务级覆盖、同退出码去重、被本程序终止不通知）与上一轮一致，未发现新缝隙。
- 单实例锁、`autostart` 作为唯一事实来源（启动与重载两条路径都同步）、`config.toml` 的 BOM/UTF-16 解码、日志轮转（4MB→2MB，只保留完整记录）与单行 8KiB 截断均维持上一轮结论。

### 实现

- `cron_expr` 只是一层很薄的包装（解析 + 时区 + 错误文案），没有第二套 cron 实现，也没有为测试保留的生产代码；`cron` 依赖版本固定在 `Cargo.lock`（0.17.0）。
- `build.rs` 的相对路径假设成立：`cargo build --release` 成功，产物带 `FileDescription=Cronlet`、`FileVersion=2026.12.5-1` 和 32x32 图标，说明 `rc.exe` 与 manifest 都生效；`rc.exe` 缺失时静默跳过，符合注释。
- `cargo package --list` 不含 `.prototype/`、`artifacts/`、`app.toml`；`git status --ignored` 也只列出这三项与 `target/`，重组后的忽略规则有效。

### 资源管理

- Job/进程句柄：`ChildJob` 与 `ProcessHandle` 都在 `Drop` 里 `CloseHandle`；`run_task` 在 `complete` 前显式 `drop(child)`/`drop(job)`；`assign` 失败只记日志并退回「杀主进程」，与上一轮一致。
- 读线程：`Pumps::finish` 先 `CancelSynchronousIo` 再 2s 内 join，放弃时记 `pump-abandoned`；`spawn_pump` 的缓冲固定 4096 字节，`LineAssembler` 上限 12288 字符。
- 内存上限：日志轮转窗口固定 2MB+1 字节；队列长度等于启用任务数（每任务一条），`upcoming()` 的临时列表与任务数成正比；唯一无界增长是 F1 的 `events`。
- 等待：调度循环 `cond.wait_timeout` 最长 60s（空闲 30s、重载 200ms），重载最多等 30s，超时后读线程最多 2s，没有发现无限期阻塞（F1 是唯一的例外）。
- 锁序：只有 `inner -> log.gate`，`Log` 不回调调度器；`complete` 归零 `running` 时 `notify_all`，重载的谓词检查在等待前，没有丢失唤醒。

## 构建、测试与探针

命令均在本机 `S:\local\repos\cronlet`（pwsh 7，rustc 1.100.0）执行：

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --check` | 无差异（exit 0） |
| `cargo clippy --all-targets -- -D warnings` | 无告警（exit 0） |
| `cargo test` | 66 个单元测试 + 3 个集成测试全部通过（上一轮为 81 + 2；`cron.rs` 的解析测试随文件删除，新增 `cron_expr` 的 7 个） |
| `cargo build --release` | 成功，`target/release/cronlet.exe` 779,264 字节，`FileVersion 2026.12.5-1` |
| `cargo package --list` | 83 个文件（含 `code-reviews/` 全部审查记录），见 F5 |
| `gh run list` / `gh run view 47525736760` | 最近两次推送（`0375879`、`5fbcea2`）的 `rust` 作业成功；`release` 作业 `skipped` |
| `gh release view v2026.11.17-2 --json assets` | 资产为 `cronlet-windows-amd64.exe`、`cronlet-windows-amd64-aot.exe`（重组前 .NET 工作流产物），见 F3 |

探针（[scripts/](scripts)，构建与输出在 `%TEMP%\cronlet-review-5fbcea`，未入库）：

| 脚本 | 内容与结论 |
| --- | --- |
| [run-probe.ps1](scripts/run-probe.ps1) | 一次跑完下面两个探针与 exe 退出码检查；输出落在 `%TEMP%\cronlet-review-5fbcea\out\run-all.txt` |
| [cron-probe](scripts/cron-probe/src/main.rs) | 直接依赖 `cron 0.17`，51 个表达式 × 固定偏移/自建太平洋时区；段数、周字段、`?`、`L/W/#`、环绕区间、日周交集、永不触发耗时、`after` 严格大于、DST 缺口与回拨 |
| [config-probe](scripts/config-probe/src/main.rs) | 以路径依赖调用仓库里的 `cronlet` 库，执行与启动路径相同的 `load_or_create` + `validate`，输出耗时与每个任务的下次触发；不启动调度器、不写注册表 |

DST 探针关键结果（`PAST!` 表示返回值不晚于入参，即 F1）：

| 场景 | 结果 |
| --- | --- |
| 春季缺口 `0 30 2 * * *`，从 03-08 01:30 PST | 2026-03-09T09:30Z（当天跳过，README 描述属实） |
| 缺口当天只此一次 `0 0 2 8 3 *` | 2027-03-08T10:00Z |
| 回拨 `0 30 1 * * *`，从 11-01 01:30 PDT 起 | 2026-11-02T09:30Z（只触发一次） |
| 回拨 `0 30 1 * * *`，从 11-01 01:00 PST（第二次）起 | 2026-11-01T08:30Z（PAST） |
| 回拨 `0 * * * * *`，从 09:00Z 起 | 2026-11-01T08:01Z（PAST） |

## 未验证项

- 真实桌面上的托盘交互：菜单弹出内容与顺序、点击条目后的气泡、重载后的勾选状态、Explorer 重启后的图标重建。只做了代码复核。
- F1 的端到端复现需要把系统时区切到有夏令时的区域（会改系统设置，本次不做）；结论来自自建时区的探针 + `enqueue_locked`/`dispatch` 的代码路径。
- `overlap = kill/queue` 的端到端行为、`AssignProcessToJobObject` 失败、Job 创建失败、30s 重载超时都只按代码论证。
- `release` 作业、`gh release upload` 的资产命名只做静态核对（没有 `v*` 标签可推）。
- 首次启动写模板、`autostart` 开关切换的注册表实际写入没有构造（见环境备注中的一次意外写入与恢复）。

## 环境备注

- 探针脚本第 3 步最初用了 `0 0 0 ? * MON` 这类**合法**配置去跑 exe；该配置继承 live 的 `autostart = true`，进程启动时把 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Cronlet` 写成了 `%TEMP%\cronlet-review-5fbcea\run-question-mark\cronlet.exe` 并常驻。已结束该进程（PID 72120），并把该值恢复为 `"S:\local\app\cronlet\content\Cronlet.exe"`（与 live 配置 `autostart = true` 及 live 实例路径一致）。脚本已改为只喂必然校验失败的配置，并加了 10s 超时兜底。live 实例（PID 85488）自始至终没有被停止或替换。
- live `config.toml` 只被复制读取，未修改；`S:\local\app\cronlet` 下没有任何文件被写入。
- 审查结束时工作区只新增 `code-reviews/2026-12-05-21-34-28_5fbcea/`（本记录与 `scripts/`），`cargo` 产物在 `target/`（已被忽略），没有 `git add`/`commit`/`push`。