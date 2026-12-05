# Cronlet

按 cron 调度执行命令的 Windows 托盘程序。Rust 实现，纯 Win32，无运行时依赖。

## 配置

`config.toml` 与 `cronlet.exe` 同目录，首次启动自动生成模板。

```toml
[[tasks]]
name = "daily-sync"
enabled = true
command = 'pwsh -File "./scripts/sync.ps1"'
cron = "0 */2 * * * *"
jitter = 10
timeout = 120
overlap = "skip"
cwd = ""
```

| 字段 | 说明 |
|---|---|
| `name` | 任务名，唯一（大小写不敏感）；只允许 `A-Z`、`a-z`、`0-9`、`_`、`-`，长度 1–128 |
| `enabled` | 是否启用 |
| `command` | 完整命令行，交给 `cmd.exe /s /c` 执行；相对路径以 exe 目录为当前目录 |
| `cron` | 6 段 cron（秒 分 时 日 月 周），本地时区；周字段 1 = 周日 |
| `jitter` | 秒，触发时间 = cron 时间 + `random(0..jitter)`；上限被压在下一次触发之前，间隔不足时实际抖动会变小 |
| `timeout` | 秒，0 表示不限制。计时覆盖"进程退出 + 输出读取"的联合等待：启动进程先退出、后代仍占着输出管道时同样算超时。超时终止整个进程组（含已脱离父进程的后代）；启动瞬间派生的后代可能不在其中 |
| `overlap` | 上次未结束时的策略：`skip`（默认）/ `kill` / `queue` |
| `cwd` | 工作目录，空则用 exe 目录 |
| `notify_if` | 可选。哪些退出码要弹通知；非空时只认这些。不写则用全局值 |
| `notify_if_not` | 可选。哪些退出码不弹通知，优先于 `notify_if`。不写则用全局值 |

`command` 是唯一入口，写完整调用：`pwsh -File ./scripts/x.ps1`、`python -X utf8 ./scripts/x.py`、`echo hello` 均可。Cronlet 不选解释器，也不预检命令，起不来即一次非 0 退出。

以下四项与 `[[tasks]]` 同级：

| 字段 | 说明 |
|---|---|
| `autostart` | 是否随登录启动，默认 false。这是唯一事实来源：启动时按它写或删 Run 键 |
| `upcoming` | 托盘菜单顶部最多列出多少个待触发任务，默认 10，必须大于 0 |
| `notify_if` | 非空时只对列出的退出码弹通知，默认 `[]` |
| `notify_if_not` | 列出的退出码不弹通知，优先于 `notify_if`，默认 `[0]` |

超时按 `exit = -1` 参与判定。只有退出码与上一次不同才弹，中途成功一次会重置去重；两个通知列表都能在单个任务里覆盖。

```toml
autostart = false
upcoming = 10

notify_if = []
notify_if_not = [0]
```

默认工作目录是 `cronlet.exe` 所在目录，`cwd` 非空时覆盖；命令里的相对路径按它解析。命令由 `cmd` 解释，`&`、`|`、`>` 按 shell 语义生效。路径含空格时在命令行内加引号，用 TOML 单引号包裹整条命令：`command = 'pwsh -File "./scripts/Daily Jobs/report.ps1"'`。

输出编码由任务负责：`pwsh` 7 默认 UTF-8，Python 建议加 `-X utf8`。配置支持 UTF-8（含 BOM）与带 BOM 的 UTF-16。

## cron 语法

表达式由 [cron](https://crates.io/crates/cron) crate 解析，固定 6 段：

| 段 | 取值 |
|---|---|
| 秒 | 0–59 |
| 分 | 0–59 |
| 时 | 0–23 |
| 日 | 1–31 |
| 月 | 1–12，或 `JAN`–`DEC`（也接受 `January` 这类全名） |
| 周 | 1–7（**1 = 周日**，7 = 周六），或 `SUN`–`SAT`（也接受全名） |

- 每个字段支持 `*`、`,`、`-`、`/`；`?` 只在日与周字段里等价于 `*`，写进别的字段会报错。
- 日与周同时受限时取交集：`0 0 0 1 * MON` 只在"1 号且是周一"触发。
- 不支持第 7 段年字段、`L`、`W`、`#`、起点大于终点的区间（`5-1`）与 `@daily` 这类宏；段数不是 6 会报"实际 N 段"。
- 夏令时：回拨造成的重复墙钟时刻只触发一次（取靠前的实例，第二次经过时不再触发）；前拨跳过的时刻整条跳过，不顺延。

## 调度

每个启用任务各自算出下一次触发，按时间入优先队列：

1. 用 `cron`（本地时区）算出下一个名义触发时间；
2. 加上 `random(0..jitter)` 秒抖动，上限压在下一次名义触发之前；
3. 入队，每个任务始终只保留一条记录；
4. 循环取最早到期的那条派发，**派发时立刻**重算并排下一次（不等本次运行结束）。

```mermaid
flowchart TD
    A["启动 / 重载：读取 config.toml 并校验"] --> B["为每个启用任务算出下一次触发"]
    B --> C["队列：每任务一条，名义时间 + jitter"]
    C --> D{"队首已到期？"}
    D -- 否 --> E["等待 min(距队首, 60s)；队列空时 30s；重载中每 200ms 轮询"]
    E --> D
    D -- 是 --> F["弹出队首任务"]
    F --> G{"该任务上次尚未结束？"}
    T["托盘点条目：立即运行一次"] --> G
    G -- 否 --> K["run_id + 1，起运行线程"]
    G -- skip --> H["记录 overlap，放弃本次"]
    G -- queue --> I["置 pending，本次结束后补跑"]
    G -- kill --> J["终止上一次的进程组"]
    J --> K
    K --> R["立刻按 cron 重新入队"]
    H --> R
    I --> R
    R --> D
    K --> M["运行线程：cmd.exe /s /c，Job Object 收口"]
    M --> N["task-end：记退出码，按 notify_if 决定是否弹通知"]
    N --> P{"运行期间被 queue 标记？"}
    P -- 是 --> Q["立刻再起一次运行（不经队列）"]
    Q --> M
    P -- 否 --> S["结束，等队列下一次派发"]
```

手动触发与 cron 派发共用重叠判定，但不动队列：跳过时没有记录需要重排，`queue` 的补跑在本次结束后立即开始，到点触发照常。重载会清空队列并按新配置重排。

队列里存的是叠加抖动后的实际触发时间，每个任务一条；更远的时刻要等派发后重新计算。托盘菜单按时间取最早的 `upcoming` 条，显示到秒。

## 运行模式

| 模式 | 行为 |
|---|---|
| 用户态（默认） | 托盘图标 + 调度。悬浮提示显示版本号；菜单顶部列出 `upcoming` 个待触发任务，点一下立即运行一次；其下为开机启动、打开配置文件 / 脚本目录 / 日志目录、重载配置、退出 |
| headless | `--headless`，非交互会话也自动启用：无托盘，只跑调度 |

启动失败以非零退出码结束：配置错误 2，其他启动失败 1；已有实例在跑时 0。

重载流程：读取并校验 `config.toml` → 暂停派发 → 等运行中的任务结束（最多 30s）→ 原子替换并重排 → 同步 Run 键。

## 单实例

- 跨会话文件锁 `cronlet.lock`；已有实例在跑时，新实例直接退出，只往 `logs/instance.jsonl` 记一行，不碰活动日志——追加与轮转归持锁实例独占。
- 需要托盘时，先停掉后台实例，再手动运行 `cronlet.exe`。

## 开机启动

`autostart = true` 时程序在 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 维护一个 `Cronlet` 值，内容为当前 exe 的完整路径；用户登录后拉起托盘实例。托盘菜单的"开机启动"是它的开关：先写回 `config.toml`，再按新值修正注册表——注册表失败不影响配置，下次启动补上。

开关与热重载走同一条提交路径：重载等待运行中的任务结束（最多 30s），提交时重新读磁盘上的 `autostart` 校正菜单与 Run 键，因此等待期间切换的开关不会被旧快照盖回。同一时刻只允许一个重载。

不依赖登录会话的替代方式：任务计划程序，触发器"启动时"，操作 `cronlet.exe --headless`，勾选"不管用户是否登录都要运行"。

## 日志

JSONL，每行一个 JSON，首字段固定为 `ts`（RFC3339 带时区）。

| 文件 | 内容 |
|---|---|
| `logs/runner.jsonl` | Runner 事件（start / task-start / task-end / 错误等） |
| `logs/task-<name>.jsonl` | 对应任务的 stdout / stderr |
| `logs/log-error.txt` | 日志写不进去时的退路记录；同一句错误 60 秒内只记一次 |
| `logs/instance.jsonl` | 没拿到单实例锁的实例的启动记录 |

高低水位：超过 **4MB** 时裁剪到最近 **2MB**，只保留完整记录。前三个文件按这套水位轮转；`instance.jsonl` 只在启动被拒时追加一行，不轮转。

单条输出超过 **8 KiB（UTF-8 字节）** 会被截断并附 `…[truncated]`，截断点落在字符边界上。

## 目录结构

```
Cargo.toml / Cargo.lock
build.rs                生成图标与清单资源（rc.exe 在 Windows SDK 里）
src/                    主程序
tests/                  集成测试
assets/runner.ico       图标
.github/workflows/      CI
```

## 构建 / 测试 / 发布

```powershell
cargo build --release      # target/release/cronlet.exe
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

需要 Rust 稳定版工具链与 Windows SDK（`rc.exe` 嵌入图标与 DPI 清单）。

推 `v*` 标签触发 CI 发布正式 release，产物 `cronlet-windows-amd64.exe` 挂在对应标签下；重跑同一标签会覆盖已有资产。

exe 若放在带 Low 完整性标签的目录里运行，托盘图标注册会失败（Win32 错误 5），应放在普通目录。

## 图标

- `assets/runner.ico`：多尺寸图标，构建时嵌入 exe 与托盘。

## 许可证

GPL-3.0-only，全文见 [LICENSE](LICENSE)。
