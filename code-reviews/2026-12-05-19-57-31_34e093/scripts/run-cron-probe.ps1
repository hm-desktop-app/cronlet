#requires -Version 7
# 跨语言 cron 对照：.NET(Cronos 0.13) vs rust-ver/src/cron.rs
# 构建产物全部落在 %TEMP%\cronlet-review-34e093，不写入仓库。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$out = Join-Path $work 'out'
New-Item -ItemType Directory -Force -Path $work, $out | Out-Null

# --- .NET 探针 ---
$dotnetDir = Join-Path $work 'cron-probe-dotnet'
Remove-Item -Recurse -Force $dotnetDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $dotnetDir | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'cron-probe-dotnet\*') $dotnetDir -Recurse
& dotnet build (Join-Path $dotnetDir 'CronProbe.csproj') -c Release -o (Join-Path $dotnetDir 'bin') --nologo -v q
if ($LASTEXITCODE -ne 0) { throw 'dotnet build failed' }
$dotnetProbe = Join-Path $dotnetDir 'bin\cron-probe-dotnet.exe'

# --- Rust 探针 ---
$rustDir = Join-Path $work 'cron-probe-rust'
Remove-Item -Recurse -Force $rustDir -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $rustDir 'src') | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'cron-probe-rust\Cargo.toml') $rustDir
Copy-Item (Join-Path $PSScriptRoot 'cron-probe-rust\src\main.rs') (Join-Path $rustDir 'src')
Copy-Item (Join-Path $repo 'rust-ver\src\cron.rs') (Join-Path $rustDir 'src')
Push-Location $rustDir
try {
    & cargo build --release --offline -q
    if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }
} finally { Pop-Location }
$rustProbe = Join-Path $rustDir 'target\release\cron-probe-rust.exe'

$cases = @(
    '*/5 * * * *',
    '*/0 * * * *',
    '0 0 31 2 *',
    '0 0 * * 7',
    '0 0 29 2 *',
    '0 0 1 * MON',
    '@weekly',
    '@daily',
    '@hourly',
    '@yearly',
    '@annually',
    '@midnight',
    '@DAILY',
    '@every 5m',
    '5/15 * * * *',
    '0 0 * JAN MON',
    '0 0 * * MON-FRI',
    '0 0 * * */2',
    '0 0 1-31 * MON',
    '0 0 * * 0-7',
    '0 0 * * 1-7',
    '0 0 ? * MON',
    '0 0 1 * ?',
    '0 0 1 1 *',
    '0 0 15 * 5',
    '0 0 29 2 MON',
    '0 0 * * 5-1',
    '60 * * * *',
    '0 0 * FOO *',
    '* * * * * *',
    '0 0 * * MON,wed',
    '0 0 * dec *',
    '0 0 1-31 * 0-6',
    '0 0 * * 0,7',
    '0  0  *  *  *',
    '0 0 1 1 0',
    '*/15 1-5 * * 1-5',
    '50-10 * * * *',
    '22-2 * * * *',
    '0 0 * 11-1 *',
    '0 0 * * 6-0',
    '0 0 * * SAT-SUN',
    '0 0 1 * SUN-SAT',
    '0 0 ? * *',
    '0 0 30 2 *',
    '0 0 31 * *',
    '0 0 1-7 * MON',
    '0 0 * * 7-0',
    '0 0 29 2 1'
)

function Normalize([string[]]$lines) {
    # PARSE_ERROR 的具体措辞两边不同，比较时只保留分类
    $lines | ForEach-Object {
        if ($_ -match "`tPARSE_ERROR`t") { ($_ -split "`t")[0] + "`tPARSE_ERROR" } else { $_ }
    }
}

function Compare-Run([string]$label, [string]$dotnetTz, [string]$rustTz, [string]$from, [string[]]$exprs) {
    $dotnetFile = Join-Path $out "$label.dotnet.txt"
    $rustFile = Join-Path $out "$label.rust.txt"

    & $dotnetProbe --tz $dotnetTz --from $from @exprs | Set-Content -Encoding utf8 $dotnetFile
    & $rustProbe --tz $rustTz --from $from @exprs | Set-Content -Encoding utf8 $rustFile

    $a = Normalize (Get-Content $dotnetFile)
    $b = Normalize (Get-Content $rustFile)
    $diff = Compare-Object $a $b -SyncWindow 0
    "=== $label (from=$from tz=$dotnetTz/$rustTz) ==="
    if (-not $diff) {
        'IDENTICAL'
    } else {
        $diff | ForEach-Object { "{0} {1}" -f $_.SideIndicator, $_.InputObject }
    }
    ''
}

Compare-Run 'A-main' 'China Standard Time' 'fixed8' '2026-12-05T11:57:31Z' $cases
Compare-Run 'B-strict' 'China Standard Time' 'fixed8' '2026-12-05T16:00:00Z' @('0 8 * * *', '0 */5 * * *', '@daily', '0 0 1 * MON')
Compare-Run 'C-dst-spring' 'Pacific Standard Time' 'dst' '2026-03-08T09:30:00Z' @('30 2 * * *', '0 2 * * *', '30 1 * * *', '0 3 * * *', '*/20 * * * *', '59 1 * * *', '0 2 8 3 *')
Compare-Run 'C2-dst-spring-after' 'Pacific Standard Time' 'dst' '2026-03-08T10:00:00Z' @('30 2 * * *', '0 2 * * *', '0 3 * * *', '*/20 * * * *')
Compare-Run 'D-dst-fall' 'Pacific Standard Time' 'dst' '2026-11-01T08:30:00Z' @('30 1 * * *', '0 1 * * *', '15 1 * * *', '0 2 * * *', '0 0 * * *', '59 1 * * *')
Compare-Run 'D2-dst-fall-later' 'Pacific Standard Time' 'dst' '2026-11-01T09:30:00Z' @('30 1 * * *', '0 1 * * *', '45 1 * * *')
Compare-Run 'E-leap' 'China Standard Time' 'fixed8' '2028-02-28T15:59:00Z' @('0 0 29 2 *', '0 0 28 2 *')

"输出目录: $out"