# Cronlet

按 cron 调度执行命令的 Windows 托盘小工具（Rust / 纯 Win32 / 无运行时依赖）。

## 配置

`config.toml` 与 `cronlet.exe` 同目录，首次启动自动生成模板。

```toml
[[tasks]]
name = "campus-login"
enabled = true
command = 'pwsh -File "./scripts/eportal-login.ps1"'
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
| `jitter` | 秒，触发时间 = cron 时间 + `random(0..jitter)`；上限被限制在下一次触发之前，间隔不足时实际抖动会变小 |
| `timeout` | 秒，0 表示不限制。计时覆盖"进程退出 + 输出读取"的联合等待：启动进程先退出、后代仍占着输出管道时同样算超时。超时会终止整个进程组（含已脱离父进程的后代）；命令启动瞬间派生的后代可能不在其中 |
| `overlap` | 上次未结束时的策略：`skip`（默认）/ `kill` / `queue` |
| `cwd` | 工作目录，空则用 exe 目录 |
| `notify_if` | 可选。哪些退出码要弹通知；非空时只认这些。不写则用全局值 |
| `notify_if_not` | 可选。哪些退出码不弹通知，优先于 `notify_if`。不写则用全局值 |

`command` 是唯一入口，写完整调用：`pwsh -File ./scripts/xxx.ps1`、`python -X utf8 ./scripts/xxx.py`、`echo hello` 都可以。Cronlet 不替你选解释器，也不预检命令能否运行——起不来就是一次非 0 退出。

`autostart`、`upcoming`、`notify_if`、`notify_if_not` 是全局配置项（与 `[[tasks]]` 同级）：

- `autostart` 控制是否随登录启动，默认 false。它是唯一事实来源：每次启动按它写或删 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 里的 `Cronlet`，所以程序目录被搬走后，下次启动就会把注册表里的旧路径改过来。托盘菜单里的“开机启动”改的也是这一项。
- `upcoming` 控制托盘菜单顶部最多列出多少个待触发任务，默认 10，必须大于 0。
- `notify_if` / `notify_if_not` 决定任务结束时哪些退出码弹托盘通知：先看 `notify_if_not`（命中就不弹），再看 `notify_if`（非空时只认它里面的），都不受限就弹。默认 `notify_if = []`、`notify_if_not = [0]`，即非 0 退出才提醒；两者都能在单个任务里覆盖。超时按 `exit = -1` 参与判定。

只有退出码与上一次不同才真的弹，所以连续同样的失败只提醒一次；中途成功一次、再次失败会重新提醒。

```toml
autostart = false
upcoming = 10

notify_if = []
notify_if_not = [0]
```

**默认工作目录是 `cronlet.exe` 所在目录**；`cwd` 非空时覆盖它。命令里的相对路径都相对这个目录解析，所以 `./scripts/login.ps1` 和你在 exe 目录下手敲的命令等价。

路径里含空格时在命令行内加引号，用 TOML 单引号包裹整条命令最省事：`command = 'pwsh -File "./scripts/Daily Jobs/report.ps1"'`。

`command` 由 `cmd` 解释，所以 `&`、`|`、`>` 按 shell 语义生效；输出编码由任务自己负责——`pwsh` 7 默认 UTF-8，Python 建议加 `-X utf8`。配置本身支持 UTF-8（含 BOM）与带 BOM 的 UTF-16。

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
- 不支持第 7 段年字段、`L`、`W`、`#`、起点大于终点的区间（`5-1`）与 `@daily` 这类宏；段数不是 6 会直接报"实际 N 段"。
- 夏令时：回拨造成的重复墙钟时刻只触发一次（取靠前的实例，第二次经过时不再触发）；前拨跳过的时刻整条跳过，不会顺延到切换之后。

## 调度

每个启用的任务各自算出下一次触发，按时间放进优先队列：

1. 用 `cron`（本地时区）算出下一个名义触发时间；
2. 加上 `random(0..jitter)` 秒抖动，抖动上限被压在下一次名义触发之前；
3. 入队，每个任务始终只保留一条记录；
4. 循环取最早到期的那条派发，**派发时立刻**重新计算并排下一次（不等本次运行结束）。

```mermaid
flowchart TD
    A["启动 / 重载：读取 config.toml 并校验"] --> B["为每个启用任务算出下一次触发"]
    B --> C["队列：每任务一条，名义时间 + jitter"]
    C --> D{"队首已到期？"}
    D -- 否 --> E["等待 min(距队首, 60s)；重载中每 200ms 轮询"]
    E --> D
    D -- 是 --> F["弹出队首任务"]
    F --> G{"该任务上次尚未结束？"}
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
    T["托盘点条目：立即运行一次"] --> U["run_id + 1，起运行线程（不动队列）"]
    U --> M
```

任务之间互不影响；`overlap` 只管同一任务上次还没结束时怎么处理。重载会清空队列并按新配置重新计算。

队列里存的是叠加抖动后的实际触发时间，每个任务一条；更靠后的触发时刻要等这次派发后重新加抖动，现在无法预知。托盘菜单顶部直接读这些记录，按时间排序取最早的 `upcoming` 条（默认 10），显示到秒。

点其中一条会立刻触发该任务一次，不改动计划时间——它到点仍会照常再跑一次，正在运行时的处理走该任务的 `overlap`。结果用气泡提示。

## 运行模式

- **用户态（默认）**：托盘图标 + 调度。悬浮提示显示版本号；菜单顶部列出接下来 `upcoming` 个待触发任务（默认 10，实际触发时间精确到秒 + 任务名，点一下立即运行一次），其下是开机启动（勾选项）/ 打开配置文件 / 打开脚本目录 / 打开日志目录 / 重载配置 / 退出
- **headless**：`cronlet.exe --headless`（非交互会话也自动启用）——无托盘，只跑调度
  启动失败会以非零退出码结束：配置错误 2、其他启动失败 1；已有实例在跑时退出码 0

重载流程：重新读取 `config.toml` → 校验 → 暂停派发 → 等运行中的任务结束（最多 30s）→ 原子替换并重排，随后同步 Run 键。

## 单实例

- 跨会话文件锁 `cronlet.lock`；已有实例在跑时，新实例直接退出（只写日志）
- 想要托盘：先停掉后台实例，再手动运行 `cronlet.exe`

## 开机启动

`autostart = true` 时程序在 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 里维护一个 `Cronlet` 值，内容就是当前 exe 的完整路径；当前用户登录后拉起托盘实例。托盘菜单的“开机启动”是它的开关，点击时先写回 `config.toml`，再按新值修正注册表——注册表这一步失败也不影响配置，下次启动会补上。

另一种方式不依赖登录会话：任务计划程序，触发器“启动时”，操作 `cronlet.exe --headless`，勾选“不管用户是否登录都要运行”。

## 日志

JSONL，每行一个 JSON，首字段固定为 `ts`（RFC3339 带时区）：

| 文件 | 内容 |
|---|---|
| `logs/runner.jsonl` | Runner 事件（start / task-start / task-end / 错误等） |
| `logs/task-<name>.jsonl` | 对应任务的 stdout / stderr |

高低水位：文件超过 **4MB** 时裁剪到最近 **2MB**（只保留完整记录，不切坏 JSON）。
单条输出超过 **8 KiB（UTF-8 字节）** 会被截断并附上 …[truncated]，截断点落在完整字符边界上，不会切出半个字符。

## 目录结构

```
Cargo.toml / Cargo.lock
build.rs                生成图标与清单资源（rc.exe 在 Windows SDK 里）
src/                    主程序
tests/                  集成测试
assets/runner.ico       图标
.github/workflows/      CI
.prototype/             .NET 原型（已从仓库移除，仅本地保留，见 .gitignore）
```

## 构建 / 测试 / 发布

```powershell
cargo build --release      # target/release/cronlet.exe
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

本机需要 Rust 稳定版工具链与 Windows SDK（`rc.exe` 用来嵌入图标与 DPI 清单）。

打 `v*` 标签推送会触发 CI 发布正式 release，产物 `cronlet-windows-amd64.exe` 挂在对应标签下。重跑同一标签会覆盖已有资产。

本机部署目录为 `S:\local\app\cronlet`，布局沿用 app-runner 约定：

```
S:\local\app\cronlet\
├─ content\          程序本体（cronlet.exe、config.toml、scripts/、logs/）
├─ app.ico
└─ app.toml          启动器元数据（entry = cronlet.exe）
```

> 从带 Low 完整性标签的目录（例如某些 sandbox 工作区）直接运行 exe 会导致托盘图标注册失败（Win32 错误 5），请从普通目录运行。

## 图标

- `assets/runner.ico`：多尺寸图标（已提交，构建时嵌入 exe 与托盘）