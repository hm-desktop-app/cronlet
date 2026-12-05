#requires -Version 7
# 日志对照：同一份任务（700 行 x 20000 字节）分别在两版里跑一次，
# 比较 8 KiB 截断、4MB→2MB 轮转、行完整性与 task-end 的 durationMs。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$out = Join-Path $work 'log-out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

$dotnetApp = Join-Path $work 'dotnet-app'
$rustExe = Join-Path $repo 'rust-ver\target\release\cronlet.exe'

$config = @'
upcoming = 10
[[tasks]]
name = "logtest"
command = "pwsh -NoProfile -File ./emit.ps1"
cron = "* * * * *"
timeout = 60
jitter = 0
'@

function Prepare([string]$dir, [string]$appExe, [switch]$copyAll) {
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    if ($copyAll) { Copy-Item (Join-Path (Split-Path $appExe) '*') $dir -Recurse } else { Copy-Item $appExe $dir }
    $path = Join-Path $dir 'config.toml'
    [IO.File]::WriteAllText($path, $config, [Text.UTF8Encoding]::new($false))
    # 700 行 x 20000 字节，单一来源，避免命令行引号差异影响对照
    [IO.File]::WriteAllText((Join-Path $dir 'emit.ps1'), "1..700 | ForEach-Object { 'x' * 20000 }", [Text.UTF8Encoding]::new($false))
}

$dotnetDir = Join-Path $work 'log\dotnet'
$rustDir = Join-Path $work 'log\rust'
Prepare $dotnetDir (Join-Path $dotnetApp 'Cronlet.exe') -copyAll
Prepare $rustDir $rustExe

# 对齐到分钟边界前 20 秒启动，保证两边都在下一个整分钟触发
$now = Get-Date
$wait = 60 - $now.Second - 20
if ($wait -gt 0) { Start-Sleep -Seconds $wait } elseif ($now.Second -gt 40) { }
"start at $(Get-Date -Format o)"

$dotnet = Start-Process -FilePath (Join-Path $dotnetDir 'Cronlet.exe') -ArgumentList '--headless' -WorkingDirectory $dotnetDir -PassThru -WindowStyle Hidden
$rust = Start-Process -FilePath (Join-Path $rustDir 'cronlet.exe') -ArgumentList '--headless' -WorkingDirectory $rustDir -PassThru -WindowStyle Hidden

# 等到出现 task-end（或最多 70 秒）
$deadline = (Get-Date).AddSeconds(70)
while ((Get-Date) -lt $deadline) {
    $d = Join-Path $dotnetDir 'logs\runner.jsonl'
    $r = Join-Path $rustDir 'logs\runner.jsonl'
    $dOk = (Test-Path $d) -and ((Get-Content $d -Raw) -match 'task-end')
    $rOk = (Test-Path $r) -and ((Get-Content $r -Raw) -match 'task-end')
    if ($dOk -and $rOk) { break }
    Start-Sleep -Milliseconds 250
}
"done at $(Get-Date -Format o)"
Stop-Process -Id $dotnet.Id -Force -ErrorAction SilentlyContinue
Stop-Process -Id $rust.Id -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1

function Report([string]$label, [string]$dir) {
    $file = Join-Path $dir 'logs\task-logtest.jsonl'
    "=== $label ==="
    if (-not (Test-Path $file)) { 'NO TASK LOG'; return }
    $info = Get-Item $file
    "size = $($info.Length)"
    $lines = [IO.File]::ReadAllLines($file)
    "lines = $($lines.Count)"
    $bad = @($lines | Where-Object { -not ($_.StartsWith('{"ts":') -and $_.EndsWith('}')) })
    "malformed = $($bad.Count)"
    $truncated = @($lines | Where-Object { $_.Contains('truncated') })
    "truncatedRecords = $($truncated.Count)"
    $lengths = @{}
    foreach ($line in $lines[0..([Math]::Min(5, $lines.Count - 1))]) { $lengths[$line.Length] = $true }
    $sample = $lines[0]
    "firstRecordBytes = $($sample.Length)"
    "lineFieldBytes = $(([regex]::Match($sample, '"line":"(.*)"}$')).Groups[1].Value.Length)"
    "distinctLeadingLengths = $(($lengths.Keys | Sort-Object) -join ',')"
    $runner = Join-Path $dir 'logs\runner.jsonl'
    if (Test-Path $runner) {
        Get-Content $runner | Where-Object { $_ -match 'task-(start|end)|notify|overlap' }
    }
    "residue = $((Get-ChildItem (Join-Path $dir 'logs') -Filter '*.rotating' -ErrorAction SilentlyContinue).Count)"
    ''
}

Report 'dotnet' $dotnetDir
Report 'rust' $rustDir

"=== template / dirs ==="
Get-ChildItem (Join-Path $dotnetDir 'logs') | ForEach-Object { "dotnet $($_.Name) $($_.Length)" }
Get-ChildItem (Join-Path $rustDir 'logs') | ForEach-Object { "rust   $($_.Name) $($_.Length)" }