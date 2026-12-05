#requires -Version 7
# 配置接受度对照：同一份 config.toml 分别喂给 .NET 版与 Rust 版（--headless），
# 比较退出码、config-error 文案、生成模板与日志。全部落在 %TEMP%，不碰 live 目录与注册表。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$out = Join-Path $work 'config-out'
New-Item -ItemType Directory -Force -Path $out | Out-Null

$dotnetApp = Join-Path $work 'dotnet-app'
$rustExe = Join-Path $repo 'rust-ver\target\release\cronlet.exe'
if (-not (Test-Path $rustExe)) { throw "先构建 rust-ver: cargo build --release ($rustExe)" }
if (-not (Test-Path (Join-Path $dotnetApp 'Cronlet.exe'))) {
    New-Item -ItemType Directory -Force -Path $dotnetApp | Out-Null
    Copy-Item (Join-Path $repo 'artifacts\bin\Cronlet\release\*') $dotnetApp -Recurse
}

$valid = @'
upcoming = 10
[[tasks]]
name = "a"
command = "echo hi"
cron = "*/5 * * * *"
'@

$cases = @(
    @{ name = '01-missing';        text = $null; encoding = 'utf8' }
    @{ name = '02-plain';          text = $valid; encoding = 'utf8' }
    @{ name = '03-utf8-bom';       text = $valid; encoding = 'utf8bom' }
    @{ name = '04-utf16le';        text = $valid; encoding = 'utf16' }
    @{ name = '05-crlf';           text = $valid; encoding = 'crlf' }
    @{ name = '06-empty-file';     text = ''; encoding = 'utf8' }
    @{ name = '07-no-tasks';       text = "upcoming = 3`n"; encoding = 'utf8' }
    @{ name = '08-duplicate-key';  text = "upcoming = 1`nupcoming = 2`n"; encoding = 'utf8' }
    @{ name = '09-unknown-top';    text = "autostrat = true`n$valid"; encoding = 'utf8' }
    @{ name = '10-unknown-task';   text = $valid.Replace('cron =', "enabeld = false`ncron ="); encoding = 'utf8' }
    @{ name = '11-bad-type';       text = $valid.Replace('name = "a"', 'name = 1'); encoding = 'utf8' }
    @{ name = '12-bad-name';       text = $valid.Replace('name = "a"', 'name = "a b"'); encoding = 'utf8' }
    @{ name = '13-long-name';      text = $valid.Replace('name = "a"', ('name = "' + ('x' * 129) + '"')); encoding = 'utf8' }
    @{ name = '14-dup-name';       text = ($valid + "`n[[tasks]]`nname = `"A`"`ncommand = `"echo hi`"`ncron = `"*/5 * * * *`"`n"); encoding = 'utf8' }
    @{ name = '15-upcoming-0';     text = $valid.Replace('upcoming = 10', 'upcoming = 0'); encoding = 'utf8' }
    @{ name = '16-six-field';      text = $valid.Replace('*/5 * * * *', '* * * * * *'); encoding = 'utf8' }
    @{ name = '17-impossible';     text = $valid.Replace('*/5 * * * *', '0 0 31 2 *'); encoding = 'utf8' }
    @{ name = '18-disabled-impossible'; text = ($valid.Replace('*/5 * * * *', '0 0 31 2 *') + "`nenabled = false`n"); encoding = 'utf8' }
    @{ name = '19-question-mark';  text = $valid.Replace('*/5 * * * *', '0 0 ? * *'); encoding = 'utf8' }
    @{ name = '20-wrap-range';     text = $valid.Replace('*/5 * * * *', '0 0 * * 5-1'); encoding = 'utf8' }
    @{ name = '21-leap-monday';    text = $valid.Replace('*/5 * * * *', '0 0 29 2 MON'); encoding = 'utf8' }
    @{ name = '22-task-table';     text = "[tasks]`nname = `"a`"`ncommand = `"echo hi`"`ncron = `"*/5 * * * *`"`n"; encoding = 'utf8' }
    @{ name = '23-tasks-not-array'; text = "tasks = 5`n"; encoding = 'utf8' }
    @{ name = '24-timeout-big';    text = $valid.Replace('cron =', "timeout = 2592001`ncron ="); encoding = 'utf8' }
    @{ name = '25-cwd-missing';    text = $valid.Replace('cron =', "cwd = 'S:\definitely\missing'`ncron ="); encoding = 'utf8' }
    @{ name = '26-no-name';        text = "[[tasks]]`ncommand = `"echo hi`"`ncron = `"*/5 * * * *`"`n"; encoding = 'utf8' }
    @{ name = '27-empty-command';  text = $valid.Replace('command = "echo hi"', 'command = ""'); encoding = 'utf8' }
    @{ name = '28-notify-string';  text = "notify_if = [`"x`"]`n$valid"; encoding = 'utf8' }
    @{ name = '29-bad-overlap';    text = $valid.Replace('cron =', "overlap = `"restart`"`ncron ="); encoding = 'utf8' }
    @{ name = '30-tab-fields';     text = $valid.Replace('*/5 * * * *', "*/5`t*`t*`t*`t*"); encoding = 'utf8' }
)

function Write-Config([string]$path, $text, [string]$encoding) {
    if ($null -eq $text) { return }
    if ($encoding -eq 'crlf') { $text = $text -replace "`n", "`r`n" }
    switch ($encoding) {
        'utf8bom' { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($true)) }
        'utf16'   { [IO.File]::WriteAllText($path, $text, [Text.UnicodeEncoding]::new($false, $true)) }
        default   { [IO.File]::WriteAllText($path, $text, [Text.UTF8Encoding]::new($false)) }
    }
}

function Run-One([string]$appExe, [string]$dir, $text, [string]$encoding, [switch]$copyAll) {
    Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
    New-Item -ItemType Directory -Force -Path $dir | Out-Null
    # Rust 侧 target/release 里还有别人正在跑实例的 cronlet.lock，只复制 exe
    if ($copyAll) { Copy-Item (Join-Path (Split-Path $appExe) '*') $dir -Recurse } else { Copy-Item $appExe $dir }
    $exe = Join-Path $dir (Split-Path $appExe -Leaf)
    $configPath = Join-Path $dir 'config.toml'
    Write-Config $configPath $text $encoding

    $proc = Start-Process -FilePath $exe -ArgumentList '--headless' -WorkingDirectory $dir -PassThru -WindowStyle Hidden
    $state = 'UNKNOWN'
    $exit = $null
    $deadline = (Get-Date).AddSeconds(6)
    while ((Get-Date) -lt $deadline) {
        if ($proc.HasExited) { $exit = $proc.ExitCode; $state = "EXIT $exit"; break }
        $logPath = Join-Path $dir 'logs\runner.jsonl'
        if (Test-Path $logPath) {
            $content = Get-Content $logPath -Raw -ErrorAction SilentlyContinue
            if ($content -and $content.Contains('"event":"start"') -and $content.Contains('"event":"config-reload"') -eq $false) { $state = 'RUNNING'; break }
        }
        Start-Sleep -Milliseconds 100
    }
    if (-not $proc.HasExited) {
        Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        $proc.WaitForExit(3000) | Out-Null
        if ($null -eq $exit) { $state = 'RUNNING(killed)' }
    }

    $logPath = Join-Path $dir 'logs\runner.jsonl'
    $errorText = ''
    if (Test-Path $logPath) {
        $line = Get-Content $logPath | Where-Object { $_ -match 'config-error' } | Select-Object -Last 1
        if ($line) { $errorText = ($line -replace '.*"message":"', '') -replace '"}$', '' }
    }

    $template = ''
    if (Test-Path $configPath) {
        $bytes = [IO.File]::ReadAllBytes($configPath)
        $template = "$($bytes.Length):" + (Get-FileHash -InputStream ([IO.MemoryStream]::new($bytes)) -Algorithm SHA256).Hash.Substring(0, 12)
    }

    return [pscustomobject]@{ state = $state; error = $errorText; config = $template }
}

$rows = @()
foreach ($case in $cases) {
    $dotnet = Run-One (Join-Path $dotnetApp 'Cronlet.exe') (Join-Path $work "cfg\$($case.name)\dotnet") $case.text $case.encoding -copyAll
    $rust = Run-One $rustExe (Join-Path $work "cfg\$($case.name)\rust") $case.text $case.encoding
    $same = if ($dotnet.state -eq $rust.state) { 'same' } else { 'DIFF' }
    $rows += [pscustomobject]@{
        case = $case.name
        dotnet = $dotnet.state
        rust = $rust.state
        verdict = $same
        dotnetError = $dotnet.error
        rustError = $rust.error
        dotnetConfig = $dotnet.config
        rustConfig = $rust.config
    }
}

$rows | Format-List | Out-String -Width 400
$rows | Export-Csv (Join-Path $out 'config-matrix.csv') -NoTypeInformation -Encoding utf8
"CSV: $(Join-Path $out 'config-matrix.csv')"
