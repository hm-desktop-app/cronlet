#requires -Version 7
# 用 path 依赖调用 rust-ver 库：pick_jitter 分布、时钟粒度、截断点与字形簇。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$probe = Join-Path $work 'probe-rust-dep'
Remove-Item -Recurse -Force $probe -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $probe 'src') | Out-Null
$cargoToml = (Get-Content -Raw (Join-Path $PSScriptRoot 'probe-rust-dep\Cargo.toml')).Replace('REPO', $repo.Replace('\', '/'))
[IO.File]::WriteAllText((Join-Path $probe 'Cargo.toml'), $cargoToml, [Text.UTF8Encoding]::new($false))
Copy-Item (Join-Path $PSScriptRoot 'probe-rust-dep\src\main.rs') (Join-Path $probe 'src')
Push-Location $probe
try {
    & cargo run --release --offline -q
    if ($LASTEXITCODE -ne 0) { throw 'cargo run failed' }
} finally { Pop-Location }
