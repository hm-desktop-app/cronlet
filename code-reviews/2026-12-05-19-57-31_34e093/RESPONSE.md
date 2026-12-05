# 回复：Cronlet 审查（34e0934）

- 对应审查：[REVIEW.md](REVIEW.md)（目录 `2026-12-05-19-57-31_34e093`）
- 被审提交：`34e09340c4d751907c60fbe09a30776bfb12163c`
- 回复时间：2026-12-05 20:30 +08:00
- 本次修复全部落在工作区，与审查记录一并提交；审查者未改动生产代码，本轮也没有改动审查记录。

## 总览

| 编号 | 级别 | 结论 |
| --- | --- | --- |
| F1 `?` 通配符 | P2 | 已修复 |
| F2 环绕区间 | P2 | 已修复 |
| F3 搜索上限 | P2 | 已修复 |
| F4 夏令时取值 | P2 | 已修复 |
| F5 抖动随机源 | P2 | 已修复 |
| F6 行组装器 O(n²) | P2 | 已修复 |
| F7 重载不回写 Run 键 | P2 | 已修复 |
| F8 关闭时清不掉旧值 | P2 | 已修复（两版同改） |
| F9 6 段 cron | P3 | 已修复（收窄为 5 段） |
| F10 UTF-16 配置 | P3 | 已修复 |
| F11 kill/stop 只终止 Job | P3 | 已修复 |
| F12 读线程不可取消 | P3 | 已修复 |
| F13 run-now 日志与文案 | P3 | 已修复 |
| F14 死状态与残留条目 | P3 | 已修复 |
| F15 调度循环无兜底 | P3 | 已修复 |
| F16 锁内写日志 | P3 | 已修复 |
| F17 发布链路与文档 | P3 | 部分修复（保留 artifact，文档补上；Rust 仍不进 Release） |

## 逐项说明

### F1 `?` 通配符

- 位置：[cron.rs](../../rust-ver/src/cron.rs) 的 `parse_field` 与 `parse_field_restricted`。
- 处理：`?` 与 `*` 等价，日/周字段里的 `?` 同时按"不受限"参与交集判定。实测 Cronos 在五个字段里都接受 `?`（含 `?/5`），`?-5` 仍然报错，这里与之一致。
- 验证：单元 `question_mark_is_a_wildcard`；跨语言探针 A-main 里 `0 0 ? * MON`、`0 0 1 * ?`、`0 0 ? * *` 全部 IDENTICAL；配置矩阵 `19-question-mark` 两版都 RUNNING。

### F2 环绕区间

- 位置：[cron.rs](../../rust-ver/src/cron.rs) 的 `parse_field`。
- 处理：`low > high` 时按 `max..low` 与 `min..high` 展开，步长跨过边界后从下界继续。实测 Cronos 的 `10-5/3` 序列是 `10,13,…,58,1,4`，实现按同一规则生成。
- 验证：单元 `wrapping_range_crosses_the_boundary`、`wrapping_range_continues_the_step_across_the_boundary`、`wrapping_weekday_range`；探针 A-main 的 `5-1`、`50-10`、`22-2`、`0 0 * 11-1 *`、`SAT-SUN`、`7-0` 全部 IDENTICAL；配置矩阵 `20-wrap-range` 两版都 RUNNING。

### F3 搜索上限

- 位置：[cron.rs](../../rust-ver/src/cron.rs) 的 `MAX_SEARCH_DAYS`。
- 处理：改成 400 年。格里历的日期与星期组合 400 年一循环，因此 400 年没命中的表达式确实永远不会触发；按天推进 14 万次只是毫秒级。
- 验证：单元 `searches_more_than_a_decade_for_a_rare_date`（`0 0 29 2 MON` → 2044、2072）；探针 A-main 的 `0 0 29 2 MON`、`0 0 29 2 1` IDENTICAL；配置矩阵 `21-leap-monday` 两版都 RUNNING；`0 0 31 2 *` 仍然返回 `None`（`impossible_date_never_fires`、矩阵 `17-impossible` 两版都 EXIT 2）。

### F4 夏令时

- 位置：[cron.rs](../../rust-ver/src/cron.rs) 的 `resolve_local` 与 `transition_instant`。
- 处理：重复小时只取靠前的实例（墙钟只走一遍）；缺口里的时刻二分出偏移跳变的瞬时并返回它。
- 验证：单元 `dst_gap_collapses_to_the_transition_instant`、`dst_repeated_hour_runs_once`（测试里带一个 2026 年太平洋规则的 `TimeZone` 实现）；探针 C、C2、D、D2 四组与 Cronos 全部 IDENTICAL——报告中那四个场景现在是同一条时间线。

### F5 抖动随机源

- 位置：[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `pick_jitter`。
- 处理：换成 xorshift64，种子由启动时刻与进程 id 经 splitmix 混合得到，不再用时钟低位取模。
- 验证：单元 `pick_jitter_spreads_over_the_whole_range`；探针 `run-jitter-probe.ps1`：`jitter=9` 取值 10 个（原为恒定 0）、`jitter=59` 取值 60 个（原 3 个）、`jitter=200` 取值 201 个。

### F6 行组装器

- 位置：[assembler.rs](../../rust-ver/src/assembler.rs)。
- 处理：维护已收字符数 `len`，上限判断改成 O(1)；`take_line` 归零。
- 验证：`run-asm-probe.ps1` 单行 1,000,000 字符 651 ms → 1 ms，300×20KB 2,845 ms → 22 ms；`run-log-probe.ps1` 同一任务 700×20KB，Rust `durationMs` 12,736 → 2,208（.NET 2,409），两边日志仍逐字节相同（3,715,464 字节 / 447 行 / 0 行残缺）。

### F7 重载后同步 Run 键

- 位置：[tray.rs](../../rust-ver/src/tray.rs) 的 `reload_async`。
- 处理：重载成功分支在投递`UiMessage::Autostart` 之后调用 `autostart::sync`，失败记 `autostart-sync-failed` 并弹错误气泡——与 .NET 的 `ApplyAutoStart` 同形。
- 验证：代码路径复核；托盘点击未做端到端（见"未自动验证"）。

### F8 关闭时清不掉旧值

- 位置：[autostart.rs](../../rust-ver/src/autostart.rs) 的 `sync`，以及 [AutoStart.cs](../../src/Cronlet/AutoStart.cs) 的 `Sync`（两版同改）。
- 处理：只有"开启且值已经是当前 exe"才早退；关闭时一律删除（删除不存在的值不算错）。
- 验证：代码复核。为避免改动本机注册表，没有构造"值指向别处且 autostart=false"的运行场景；本机 Run 键当前没有该值。

### F9 6 段 cron

- 位置：[cron.rs](../../rust-ver/src/cron.rs) 的 `parse`、[scheduler_integration.rs](../../rust-ver/tests/scheduler_integration.rs)。
- 处理：只接受 5 段，与 `CronExpression.Parse`（Standard）一致；错误文案为"cron 需要 5 段，实际 N 段"。集成测试改用 `run_now` 触发，不再依赖秒级 cron。
- 验证：配置矩阵 `16-six-field` 两版都 EXIT 2；探针 A-main 的 `* * * * * *` 两侧一致；`rust-ver/README.md` 与主 README 都写 5 段。

### F10 UTF-16 配置

- 位置：[config.rs](../../rust-ver/src/config.rs) 的 `decode`。
- 处理：按 BOM 分派 UTF-16LE / UTF-16BE，其余按 UTF-8。
- 验证：单元 `decodes_utf16_with_bom`、`rejects_bytes_that_are_neither_utf8_nor_utf16`；配置矩阵 `04-utf16le` 两版都 RUNNING。

模板尾换行一并去掉：现在首次生成的 `config.toml` 与 .NET 版同为 2101 字节、SHA256 前缀相同。

### F11 kill / 退出路径的进程兜底

- 位置：[process.rs](../../rust-ver/src/process.rs) 的 `ProcessHandle`，[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `RunHandle`。
- 处理：`TaskState` 不再存只写不读的 `pid`，改存 `Arc<RunHandle>`（Job + 进程句柄）。`terminate` 先 `TerminateProcess` 再 `TerminateJobObject`；`overlap = kill` 与 `stop()` 共用它。
- 验证：代码路径复核；Job 创建/分配失败的环境未构造（见"未自动验证"）。

### F12 读线程的取消与回收

- 位置：[process.rs](../../rust-ver/src/process.rs) 的 `Pumps`。
- 处理：每个泵线程登记自己的线程 id，收尾时用 `CancelSynchronousIo` 打断阻塞读，再在 2 秒内 join；仍不退出则记 `pump-abandoned` 并放弃等待。顺带把 EOF 处不完整的多字节尾巴按一个 U+FFFD 交出去（原先直接丢弃）。
- 验证：单元 `incomplete_tail_becomes_one_replacement_character_at_eof`；集成测试走完整收尾路径。线程数没有做断言。

### F13 RunNow 的日志与文案

- 位置：[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `run_now`。
- 处理：`run-now` 日志移到等待之后，按最终结果写 `started`；`overlap = kill` 成功时文案为"已终止 X 的上一次运行并重新启动"。
- 验证：集成测试断言日志里是 `"event":"run-now","task":"hello","started":true}`；kill 文案未端到端。

### F14 死状态

- 位置：[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `Inner`、`complete`。
- 处理：删除 `running_refs`；`complete` 从 `entry().or_default()` 改成 `get_mut()`，重载后不再往 `states` 回插空条目。
- 验证：代码复核 + 现有测试。

### F15 调度循环兜底

- 位置：[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `loop_thread`。
- 处理：每轮用 `catch_unwind` 包住 `loop_once`，panic 记 `scheduler-error`（含 payload 文本）后 1 秒重试；所有 `inner` 锁与通知回调锁都改成"中毒时取回 guard"，与 .NET 的每轮 `catch` 同向。
- 验证：代码复核；没有注入 panic 实测（见"未自动验证"）。

### F16 锁内写日志

- 位置：[scheduler.rs](../../rust-ver/src/scheduler.rs) 的 `dispatch`、`enqueue_locked`、`restore_deferred`。
- 处理：锁内只把要记的事件收进 `Vec<Event>`（overlap / rerun / enqueue-error / schedule-none），出锁后由 `flush` 统一落盘；事件名与字段顺序不变。
- 验证：`run-log-probe.ps1` 里 `runner.jsonl` 与 .NET 同为 288 字节且内容一致。

### F17 发布链路

- 位置：[.github/workflows/build.yml](../../.github/workflows/build.yml)、[rust-ver/README.md](../../rust-ver/README.md)。
- 处理：保留 workflow artifact `cronlet-rs-windows-amd64`，在 `rust-ver/README.md` 写明它不参与 Release；主 README 的产物说明不动。测试数量改为 `81 个单元测试 + 2 个集成测试`。
- 未采纳：把 Rust 二进制挂到 Release。Rust 版尚未替换 live，先不往正式资产里加第三个产物；等切换时再改。

## 待确认项

| # | 结论 |
| --- | --- |
| 1 重载成功多弹气泡 | 已删除：与 .NET 一致，成功时只记 `config-reload`，不弹气泡。 |
| 2 explorer 重启后图标丢失 | 已修复：处理 `TaskbarCreated` 注册消息，收到后重新 `NIM_ADD`。 |
| 3 `user_interactive` 失败兜底 | 已改为返回 `true`，与 `Environment.UserInteractive` 的失败方向一致。 |
| 4 短行多余分配 | 已修复：`truncate_line` 返回 `Cow`，未超限时借用原串。 |
| 5 EOF 处残缺尾序列 | 已修复：按一个 U+FFFD 交出。 |
| 6 超时计时起点 | 已修复：计时从 `spawn` 成功之后开始。 |
| 7 模板尾换行 | 已修复：模板与 .NET 版同为 2101 字节。 |
| 8 重载窗口内条目可点 | 未修复：与 .NET 版行为相同（`run_now` 返回"配置正在重载，未执行"），属上一轮已定事项。 |
| 9 `upcoming` 无上限 | 未修复：与 .NET 版相同，每次交互投影整个队列。 |

## 构建与测试

| 命令 | 结果 |
| --- | --- |
| `cargo test` | 81 个单元测试 + 2 个集成测试全部通过（上一轮 70 + 1） |
| `cargo clippy --all-targets -- -D warnings` | 无告警 |
| `cargo fmt --check` | 无差异 |
| `cargo build --release` | 成功，694,272 字节 |
| `dotnet build Cronlet.slnx -c Release` | 0 警告 0 错误 |
| `dotnet test Cronlet.slnx -c Release` | 106 通过（与上一轮相同） |

审查里的探针在本轮修改后重跑（脚本未改动，输出仍落在 `%TEMP%\cronlet-review-34e093`）：

| 探针 | 上一轮 | 本轮 |
| --- | --- | --- |
| `run-cron-probe.ps1` | A 组 13 处不同、C/D 组 8 处不同 | 7 组全部 IDENTICAL |
| `run-config-probe.ps1` | 25/30 一致 | 30/30 一致（含 UTF-16、6 段、`?`、环绕区间、2044 年） |
| `run-log-probe.ps1` | 日志一致；`durationMs` .NET 2330 / Rust 12736 | 日志一致；.NET 2409 / Rust 2208 |
| `run-asm-probe.ps1` | 1M 字符 651 ms | 1 ms |
| `run-jitter-probe.ps1` | `jitter=9` 恒为 0 | 10 个取值 |
| `run-exitcode-probe.ps1` | 两版都返回 0 | 未重跑（该路径未改动） |

另做了一次托盘冒烟：从临时目录启动 release 版，3 秒后进程存活、`runner.jsonl` 有 `start` 事件、窗口类为 `CronletTrayWindow`（不可见），没有控制台窗口。

## 未自动验证

- 托盘菜单的真实点击、气泡显示、重载后的勾选状态（F7 只做了代码复核）。
- F8 的注册表写入：没有构造"值指向别处且 autostart=false"的场景，避免改动本机 Run 键。
- F11、F12 的失败路径：`AssignProcessToJobObject` 失败、读线程被逃出 Job 的后代拖住，都没有构造。
- F13 的 kill 文案、F15 的 panic 注入：只做了代码复核。
- 未在 CI 上跑过（本地 rustc 1.100.0）。
