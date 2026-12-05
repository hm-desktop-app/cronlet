#requires -Version 7
# 审查 2026-12-05-21-34-28_5fbcea 的探针：
#   1) cron crate 行为矩阵（段数/周字段/问号/L-W-#/日周交集/永不触发/DST）
#   2) 用 cronlet 库校验 live config.toml 的副本与一份配置矩阵
#   3) 用新构建的 cronlet.exe 验证"配置错误 → 退出码 2"这条启动路径
# 构建产物全部落在 %TEMP%\cronlet-review-5fbcea，不写入仓库、不改 live 目录与注册表。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-5fbcea'
$out = Join-Path $work 'out'
New-Item -ItemType Directory -Force -Path $work, $out | Out-Null

function Copy-Probe([string]$name) {
    $target = Join-Path $work $name
    Remove-Item -Recurse -Force $target -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path (Join-Path $target 'src') | Out-Null
    Copy-Item (Join-Path $PSScriptRoot "$name\Cargo.toml") $target
    Copy-Item (Join-Path $PSScriptRoot "$name\src\main.rs") (Join-Path $target 'src')
    return $target
}

# --- 1) cron crate 探针 ---
$cronDir = Copy-Probe 'cron-probe'
Push-Location $cronDir
try {
    & cargo build --release --offline -q
    if ($LASTEXITCODE -ne 0) { throw 'cron-probe build failed' }
} finally { Pop-Location }
$cronProbe = Join-Path $cronDir 'target\release\cron-probe.exe'
& $cronProbe | Tee-Object -FilePath (Join-Path $out 'cron-probe.txt')

# --- 2) 配置校验探针（依赖仓库里的 cronlet 库）---
$cfgDir = Copy-Probe 'config-probe'
$cargoToml = Join-Path $cfgDir 'Cargo.toml'
(Get-Content $cargoToml -Raw).Replace('__CRONLET_PATH__', $repo.Replace('\', '/')) | Set-Content -NoNewline $cargoToml
Push-Location $cfgDir
try {
    & cargo build --release --offline -q
    if ($LASTEXITCODE -ne 0) { throw 'config-probe build failed' }
} finally { Pop-Location }
$cfgProbe = Join-Path $cfgDir 'target\release\config-probe.exe'

$cases = Join-Path $work 'cases'
Remove-Item -Recurse -Force $cases -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $cases | Out-Null

# 2a) live 配置的副本（只读复制，原文件不动）
$liveConfig = 'S:\local\app\cronlet\content\config.toml'
$liveCopy = Join-Path $cases 'live-config.toml'
Copy-Item $liveConfig $liveCopy
"=== live config copy: $liveConfig ==="
& $cfgProbe $liveCopy
''

# 2b) 配置矩阵：每份都基于 live 副本改 cron 那几行
$liveText = Get-Content $liveCopy -Raw
$matrix = [ordered]@{
    'five-fields'      = '*/5 * * * *'
    'seven-fields'     = '0 0 0 * * * 2030'
    'past-year'        = '0 0 0 1 1 * 2020'
    'question-mark'    = '0 0 0 ? * MON'
    'last-day'         = '0 0 0 L * *'
    'nearest-weekday'  = '0 0 0 15W * *'
    'nth-weekday'      = '0 0 0 * * 5#2'
    'wrap-range'       = '0 0 0 * * 5-1'
    'impossible-date'  = '0 0 0 31 2 *'
    'leap-monday'      = '0 0 0 29 2 MON'
    'at-daily'         = '@daily'
}
foreach ($name in $matrix.Keys) {
    $file = Join-Path $cases ($name + '.toml')
    $lines = foreach ($line in ($liveText -split '\r?\n')) {
        if ($line -match '^\s*cron\s*=') { 'cron = "' + $matrix[$name] + '"' } else { $line }
    }
    Set-Content -Path $file -Value $lines
    "=== $name ==="
    & $cfgProbe $file
    ''
}

# 2c) autostart = true 的副本：只校验，不启动进程
$autostartFile = Join-Path $cases 'autostart-on.toml'
$lines = foreach ($line in ($liveText -split '\r?\n')) {
    if ($line -match '^\s*autostart\s*=') { 'autostart = true' } else { $line }
}
Set-Content -Path $autostartFile -Value $lines
"=== autostart-on ==="
& $cfgProbe $autostartFile
''

# --- 3) 新构建的 exe：配置错误必须在写注册表之前以退出码 2 结束 ---
# 只用"必然校验失败"的配置：合法配置会继续走到 autostart::sync 并改写 HKCU Run，也会常驻。
$exe = Join-Path $repo 'target\release\cronlet.exe'
$binDir = Join-Path $work 'bin'
Remove-Item -Recurse -Force $binDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $binDir | Out-Null
Copy-Item $exe $binDir
foreach ($name in @('five-fields', 'impossible-date', 'wrap-range')) {
    $dir = Join-Path $work ('run-' + $name)
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    Copy-Item (Join-Path $binDir 'cronlet.exe') $dir
    Copy-Item (Join-Path $cases ($name + '.toml')) (Join-Path $dir 'config.toml')
    $process = Start-Process -FilePath (Join-Path $dir 'cronlet.exe') -ArgumentList '--headless' -PassThru
    if (-not $process.WaitForExit(10000)) {
        Stop-Process -Id $process.Id -Force
        "=== exe/" + $name + " 仍在运行（意外），已强制结束 ==="
    } else {
        "=== exe/" + $name + " exit=" + $process.ExitCode + " ==="
    }
    if (Test-Path (Join-Path $dir 'logs\runner.jsonl')) {
        Get-Content (Join-Path $dir 'logs\runner.jsonl')
    }
    ''
}

"输出目录: $out"
