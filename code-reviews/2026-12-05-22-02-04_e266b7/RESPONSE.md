# Cronlet 修复回复

- 对应审查：[REVIEW.md](REVIEW.md)，被审提交 `e266b7d19ae599004573351bdb566d6dc540ec93`，分支 `main`。
- 回复时间 2026-12-05 22:47 +08:00。修复与记录一并提交，提交说明引用被审提交 `e266b7d`。

## 逐项回复

| 编号 | 结论 | 处理 | 验证 |
| --- | --- | --- | --- |
| F1 | 已修复 | 超时分支统一把退出码置 `-1`，日志、通知过滤与去重都按它走（[scheduler.rs:689](../../src/scheduler.rs#L689)）。 | 新增两个集成用例：启动器先退出的用例在撤销修复后复现 `"exit":0,"timeout":true`，修复后为 `-1`；启动器仍运行的用例同样为 `-1`（[scheduler_integration.rs:151](../../tests/scheduler_integration.rs#L151)）。 |
| F2 | 已修复 | 写回前的键定位认裸键、双引号键与单引号键（[config.rs:325](../../src/config.rs#L325)）；写入后重新解析，值不符或解析失败即报错，不落盘（[config.rs:248](../../src/config.rs#L248)）。 | `set_autostart_keeps_the_file_parseable_for_every_key_form` 对三种键形式各切一轮并回读；`set_autostart_text_ignores_longer_keys` 保证 `autostart_extra` 不被误改。 |
| F3 | 已修复 | 新增 `Projection` 作为配置与投影的唯一提交点：托盘开关与重载提交互斥（[tray.rs:78](../../src/tray.rs#L78)）；重载提交时重读磁盘 `autostart` 再同步菜单与 Run 键（[tray.rs:456](../../src/tray.rs#L456)）；同一时刻只允许一个重载，线程建不起来也会复位标记。 | 代码复核。真实托盘的重载/切换竞态未自动验证。 |
| F4 | 已修复 | `show_menu` 只借用状态取菜单内容，`actions` 归本次调用所有；`execute` 改为按需重新取状态，阻塞调用（`run_now`、`ShellExecuteW`、注册表与文件写入）不再跨借用（[tray.rs:256](../../src/tray.rs#L256)、[tray.rs:343](../../src/tray.rs#L343)）。 | 代码复核。菜单模态循环下的重入未在活动桌面复现。 |
| F5 | 已修复 | 改用 `thread::Builder::spawn`，失败走 `start_failed`：回传启动结果、记 `task-error`，再由 `complete` 走同一套收尾（[scheduler.rs:493](../../src/scheduler.rs#L493)、[scheduler.rs:513](../../src/scheduler.rs#L513)）。同类问题一并处理：输出读线程创建失败时只放弃该路输出并记 `pump-spawn-failed`（[process.rs:168](../../src/process.rs#L168)）。 | `a_failed_thread_spawn_clears_the_run_state` 直接调用失败收尾，断言 `running` 归零、状态可再次派发。未注入真实的线程创建失败。 |
| F6 | 已修复 | 候选早于起点时不再逐秒试探：由两个 UTC 实例之差与偏移切换点定位重复窗口结束时刻，整段跳到窗口末尾再搜（[cron_expr.rs:54](../../src/cron_expr.rs#L54)、[cron_expr.rs:86](../../src/cron_expr.rs#L86)）。抖动为 0 时不再计算下一次名义触发（[scheduler.rs:951](../../src/scheduler.rs#L951)）。 | 复用审查探针的计数时区：每秒表达式在回拨窗口内由 3,600 次本地查询降到 3 次，01:30 任务由 1,801 次降到 3 次，返回值不变（`10:00Z`、次日 `09:30Z`）。新增窗口结束点与 01:59 边界用例。 |
| F7 | 已修复 | 记录改为正文加换行一次写出（[log.rs:107](../../src/log.rs#L107)）；先拿锁再建 `Log`，被拒实例只往 `logs/instance.jsonl` 追加一行、不轮转（[main.rs:63](../../src/main.rs#L63)、[log.rs:152](../../src/log.rs#L152)）。 | `standalone_records_do_not_touch_the_active_log` 断言只生成 `instance.jsonl`。两实例并发的实际交错未压测。 |
| F8 | 已修复 | 先判断队首仍到期，再判定批次额度；取满 1024 条不再报错，仍有到期项才记一条并留到下一轮（[scheduler.rs:911](../../src/scheduler.rs#L911)）。 | `a_full_batch_of_due_tasks_is_not_an_overflow`（1024 条不报错）与 `overflow_is_only_reported_while_a_due_task_remains`（1025 条报错且只派发 1024 条）。 |
| F9 | 已修复 | 错误日志同走高低水位轮转，并对同一句错误做 60 秒抑制（[log.rs:126](../../src/log.rs#L126)）。 | `identical_errors_are_recorded_once`：占住 `runner.jsonl` 使追加持续失败，两次相同错误只落一行。 |
| F10 | 已修复 | 注释移到独立行，`[*]` 的值不再带尾注（[.editorconfig](../../.editorconfig)）。 | 文本复核。 |
| F11 | 已修复 | 调度图补手动触发汇入重叠判定、补空队列 30 秒等待，并在图下说明手动触发不改队列（[README.md:86](../../README.md#L86)）。 | 文本复核。 |

## 顺带变更

| 项 | 内容 |
| --- | --- |
| 许可证 | 采用 GPL-3.0-only：新增 `LICENSE` 全文，`Cargo.toml` 补 `license`，README 补许可证一节。`cargo package` 不再提示缺 license。 |
| 版本 | `2026.12.5-2`。 |
| README | 按仓库文案要求重写：全局项改表格，运行模式改表格，段落压到三四行内；删除本机部署路径与目录布局等环境相关内容，示例任务改为通用命名。 |

## 构建与测试

在 Windows 上执行，Cargo `1.100.0`，`rustc` 与审查相同。

| 命令 | 结果 |
| --- | --- |
| `cargo fmt --check` | 通过。 |
| `cargo clippy --offline --all-targets -- -D warnings` | 通过，无告警。 |
| `cargo test --offline` | 79 个单元测试、5 个集成测试全部通过；上轮为 69 + 3，新增 10 个单元、2 个集成。 |
| `cargo build --release --offline` | 通过，产物已覆盖到 live 目录。 |

未自动验证：F3、F4 需要真实托盘窗口（菜单模态重入、重载等待期间切换开关）；F5 未注入真实的线程创建失败，只直接调用失败收尾路径。release 作业仍待下一次打标签实测。

## 待确认事项的回应

- 上一轮接受的三项（2100 年上限、`recv_timeout` 交互、标签发布验证）本轮无变化。
- 审查提到的"重载清空通知去重"仍是设计取舍，未改。
