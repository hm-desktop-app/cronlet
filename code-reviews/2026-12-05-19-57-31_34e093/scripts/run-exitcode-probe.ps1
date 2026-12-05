#requires -Version 7
# 单实例与退出码：已有实例在跑时第二个实例应返回 0（README 的运行模式一节）。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$dotnetApp = Join-Path $work 'dotnet-app'
$rustExe = Join-Path $repo 'rust-ver\target\release\cronlet.exe'

$config = @'
upcoming = 10
[[tasks]]
name = "a"
command = "echo hi"
cron = "*/5 * * * *"
'@

function Test-Instance([string]$label, [string]$dir, [string]$appExe, [switch]$copyAll) {
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    if ($copyAll) { Copy-Item (Join-Path (Split-Path $appExe) '*') $dir -Recurse } else { Copy-Item $appExe $dir }
    [IO.File]::WriteAllText((Join-Path $dir 'config.toml'), $config, [Text.UTF8Encoding]::new($false))
    $exe = Join-Path $dir (Split-Path $appExe -Leaf)

    $first = Start-Process -FilePath $exe -ArgumentList '--headless' -WorkingDirectory $dir -PassThru -WindowStyle Hidden
    Start-Sleep -Seconds 2

    $second = Start-Process -FilePath $exe -ArgumentList '--headless' -WorkingDirectory $dir -PassThru -WindowStyle Hidden -Wait
    $secondCode = $second.ExitCode

    Stop-Process -Id $first.Id -Force -ErrorAction SilentlyContinue
    $first.WaitForExit(3000) | Out-Null

    $events = (Get-Content (Join-Path $dir 'logs\runner.jsonl')) -join ' | '
    "$label`: second exit=$secondCode"
    "$label`: runner=$events"
}

Test-Instance 'dotnet' (Join-Path $work 'inst\dotnet') (Join-Path $dotnetApp 'Cronlet.exe') -copyAll
Test-Instance 'rust' (Join-Path $work 'inst\rust') $rustExe
