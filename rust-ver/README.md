# Cronlet（Rust 版）

Cronlet 的 Rust 实现，与 ../src/Cronlet 的 .NET 版共用同一套 config.toml 与日志格式。

## 构建与测试

    cargo build --release    # target/release/cronlet.exe，约 680KB，无运行时依赖
    cargo test               # 81 个单元测试 + 2 个集成测试
    cargo clippy --all-targets -- -D warnings
    cargo fmt --check

运行方式与 .NET 版一致：直接双击进托盘，或 cronlet.exe --headless。计划任务里没有
交互桌面时自动按 headless 运行。

CI 的 `rust` 作业跑同样的构建与测试，并把 `cronlet.exe` 作为 workflow artifact
`cronlet-rs-windows-amd64` 上传；它不参与 Release 资产。

## 模块

| 文件 | 职责 |
|---|---|
| cron.rs | 5 段 cron 解析与下次触发计算 |
| config.rs | config.toml 解析（UTF-8 / UTF-16）、未知键检查、autostart 行级改写 |
| validate.rs | 任务名校验、cron 可触发性 |
| scheduler.rs | 优先队列、jitter、overlap、超时、重载、立即运行 |
| process.rs | cmd.exe /s /c 启动、两路输出泵、进程终止句柄 |
| job.rs | Job Object，退出与超时时结束整棵进程树 |
| log.rs | JSONL 日志、单行截断、4MB/2MB 轮转 |
| assembler.rs | 按行切分输出，单行内存有界 |
| tray.rs | 原生托盘图标、菜单、气泡通知 |
| autostart.rs | HKCU Run 键，config.autostart 为唯一事实来源 |
| single_instance.rs | 文件独占锁 |
| icon.rs | exe 图标资源，取不到时退回内嵌 ICO |

## 行为对齐

- cron 语义对齐 Cronos 0.13：5 段；日与周同时受限时取交集（AND）；0 与 7 都是周日；
  支持 JAN..DEC、SUN..SAT、`?` 通配符、跨边界区间（`5-1`）与 `@daily` 等宏。
- 夏令时按 Cronos 取值：缺口内的时刻夹到切换瞬时，重复小时只按墙钟跑一次。
- 日志高低水位 4MB / 2MB，单行上限 8KB，只保留完整记录；同输入的日志与 .NET 版逐字节相同。
- 命令整条交给 cmd.exe /s /c，工作目录默认 exe 目录，输出按 UTF-8 增量解码。
- 超时、退出、overlap = kill 都用 Job Object 结束整组进程；Job 不可用时退回进程句柄。
- 抖动取自 xorshift 随机源，与 .NET 的 Random.Shared 一样在整个区间均匀分布。

## 与 .NET 版的差异

- 单行截断按 Unicode 字符边界，.NET 版按字形簇边界；组合字符可能被切开。
- 没有 AppDomain 未处理异常兜底：调度线程单次 panic 记 `scheduler-error` 后继续，
  其它线程的 panic 直接结束进程。
