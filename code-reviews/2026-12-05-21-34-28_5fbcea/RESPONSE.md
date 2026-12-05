# 回复：Cronlet 审查（5fbcea2）

- 对应审查：[REVIEW.md](REVIEW.md)（目录 2026-12-05-21-34-28_5fbcea）
- 被审提交：5fbcea244cfe81aef619844302d3f0e0bd0bea9f
- 回复时间：2026-12-05 22:05 +08:00

## 总览

| 编号 | 级别 | 结论 |
| --- | --- | --- |
| F1 DST 回拨返回过去时刻 | P2 | 已修复（两层防御 + 回归测试） |
| F2 cron 语法文档比解析器窄 | P3 | 已修复（收窄到 6 段并重写文档） |
| F3 发布资产名不一致 | P3 | 已修复（workflow 产出一致命名） |
| F4 调度图时序不符 | P3 | 已修复（重画） |
| F5 仓库元数据未清理 | P3 | 已修复（`license` 除外，见下） |

## 逐项说明

### F1 夏令时回拨返回过去时刻

- 位置：[cron_expr.rs](../../src/cron_expr.rs) 的 `next_after_in`，[scheduler.rs](../../src/scheduler.rs) 的 `dispatch`。
- 处理分两层：
  1. `next_after_in` 拿到候选后要求严格晚于 from；否则把搜索起点逐秒推进再取，上限 3 小时（回拨窗口不可能更宽）。正常路径一次命中，只有回拨窗口内才会多走几步。
  2. `dispatch` 加 `MAX_DISPATCH_ROUNDS` = 1024 的轮次上限，超限记一条 `scheduler-error` 并结束本轮——即便将来时钟或库再出意外，也不会把 inner 锁占死。
- 语义：重复小时按墙钟只认靠前的那个实例；第二次经过这一小时时不再触发，与 README 的描述一致。
- 验证：新增三个单元测试，时区用测试内自建的 2026 年太平洋规则实现：
  - `repeated_hour_never_returns_a_past_instant`：正是审查探针里 0 30 1 * * * @ 09:00Z 的 PAST 场景，断言结果严格晚于起点且落在次日 01:30 PST；
  - `per_second_task_does_not_stall_in_the_repeated_hour`：`* * * * * *` @ 09:00Z，断言返回 02:00:00 PST（10:00Z），不会原地打转；
  - `gap_is_skipped_entirely`：缺口当天整条跳过，与探针的 2026-03-09T09:30Z 一致。

### F2 cron 语法文档比解析器窄

- 位置：[cron_expr.rs](../../src/cron_expr.rs) 的 `parse`，[README 的 cron 语法](../../README.md#L58-L74)。
- 处理：按建议 a) 收窄——`parse` 先数段，不是 6 段直接返回「cron 需要 6 段（秒 分 时 日 月 周），实际 N 段」，不再进入库解析。年字段（第 7 段）与 `@daily` 这类宏因此被明确拒绝（此前会被静默接受）。
- 文档同步：README 表格只列 6 段；补上「月/周接受全名」「? 只在日与周字段等价于 *」「不支持年字段 / L / W / # / 5-1 / 宏」，并写明段数错误会直接报实际段数。
- 验证：`accepts_six_fields_and_rejects_five` 增加三条断言（7 段、`@daily`、5 段），检查文案里的「实际 N 段」。
- 影响面：live 配置三条都是 6 段、无宏，不受影响。

### F3 发布资产名不一致

- 位置：[build.yml 的 release 作业](../../.github/workflows/build.yml#L54-L82)。
- 处理：上传前先 cp dist/cronlet.exe dist/`cronlet-windows-amd64.exe`，`gh release upload/create` 都用这个名字，去掉 `#Cronlet.exe` 显示名标签。README 写的 `cronlet-windows-amd64.exe` 因此成立，也与重组前的历史资产同名。
- 未验证：重组后还没有 `v*` 标签，release 作业仍未实际执行过。

### F4 调度图时序

- 位置：[README 的调度图](../../README.md#L85-L111)。
- 处理：按代码重画——
  - 「立刻按 cron 重新入队」单独成节点，挂在派发之后（与运行线程并发），不再画在任务结束之后；
  - queue 的补跑画成 task-end → 立刻再起一次运行（不经队列）；
  - 等待节点补上「重载中每 200ms 轮询」；
  - 新增托盘「立即运行一次」入口，标明它不动队列。
- 验证：逐节点对照 `dispatch`、`complete`、`loop_once`。

### F5 仓库元数据

- [Cargo.toml](../../Cargo.toml)：补 `repository`、`publish = false`、`exclude = ["code-reviews/**", "AGENTS.md", ".github/**"]`。
- [.editorconfig](../../.editorconfig)：删掉 `[*.cs]` 段（已无 C# 源码），改成 [*] 的通用格式规则。
- 未做：`license`。仓库里没有 LICENSE 文件，写一个许可证是维护者的决定，留给你定。`cargo package` 因此仍会提示 "manifest has no `license`"；CI 不跑 `cargo package`，不影响构建。

## 待确认项

| # | 结论 |
| --- | --- |
| 1 cron 年限 2100 | 已知限制，接受。2073 年后极少数表达式会被判「永远不会触发」，需要时再处理。 |
| 2 重载清空通知去重 | 未修复。与上一轮 .NET 版同形（重载后同样的退出码会再弹一次）；要修得让 `last_exit` 按任务名跨重载保留，属独立改动。 |
| 3 托盘线程同步等待 | 维持上一轮结论（未修复，与基准实现同形）。F1 修掉后它只会表现为短暂卡顿。 |
| 4 release 作业未实测 | 维持；等第一次打 `v*` 标签时确认。 |

## 构建与测试

| 命令 | 结果 |
| --- | --- |
| cargo test | 69 个单元测试 + 3 个集成测试全部通过（上一轮 66 + 3，新增 3 个 DST 回归用例） |
| cargo clippy --all-targets -- -D warnings | 无告警 |
| cargo fmt --check | 无差异 |
| cargo build --release | 成功，780,800 字节 |

## 未自动验证

- F1 的端到端复现：需要把系统时区切到有夏令时的区域，没有做；结论来自自建时区的单元测试与 `dispatch` 的轮次上限。
- release 作业在 ubuntu runner 上的实际行为（无 `v*` 标签）。
- 托盘交互（菜单、气泡、重载后的勾选）仍只做代码复核。