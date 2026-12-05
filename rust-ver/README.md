# Cronlet（Rust 版）

Cronlet 的 Rust 实现，与 ../src/Cronlet 的 .NET 版共用同一套 config.toml 与日志格式。

## 构建与测试

    cargo build --release    # target/release/cronlet.exe，约 670KB，无运行时依赖
    cargo test               # 69 个单元测试
    cargo clippy --all-targets

运行方式与 .NET 版一致：直接双击进托盘，或 cronlet.exe --headless。计划任务里没有
交互桌面时自动按 headless 运行。

## 模块

| 文件 | 职责 |
|---|---|
| cron.rs | 5/6 段 cron 解析与下次触发计算 |
| config.rs | config.toml 解析、未知键检查、autostart 行级改写 |
| validate.rs | 任务名校验、cron 可触发性 |
| scheduler.rs | 优先队列、jitter、overlap、超时、重载、立即运行 |
| process.rs | cmd.exe /s /c 启动、两路输出泵 |
| job.rs | Job Object，退出与超时时结束整棵进程树 |
| log.rs | JSONL 日志、单行截断、4MB/2MB 轮转 |
| assembler.rs | 按行切分输出，单行内存有界 |
| tray.rs | 原生托盘图标、菜单、气泡通知 |
| autostart.rs | HKCU Run 键，config.autostart 为唯一事实来源 |
| single_instance.rs | 文件独占锁 |
| icon.rs | exe 图标资源，取不到时退回内嵌 ICO |

## 行为对齐

- cron 语义对齐 Cronos 0.13：日与周同时受限时取交集（AND），0 与 7 都是周日，支持 JAN..DEC、SUN..SAT 与 @daily 等宏。
- 日志高低水位 4MB / 2MB，单行上限 8KB，只保留完整记录。
- 命令整条交给 cmd.exe /s /c，工作目录默认 exe 目录，输出按 UTF-8 增量解码。
- 超时、退出、overlap = kill 都通过 Job Object 结束整组进程。

## 与 .NET 版的差异

- 单行截断按 Unicode 字符边界，.NET 版按字形簇边界；组合字符可能被切开。
- 没有 AppDomain 未处理异常兜底：panic 直接结束进程。
