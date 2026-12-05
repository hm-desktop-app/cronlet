#requires -Version 7
# LineAssembler 超长行耗时探针；产物落在 %TEMP%。
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..')).Path
$work = Join-Path $env:TEMP 'cronlet-review-34e093'
$probe = Join-Path $work 'asm-probe-rust'
Remove-Item -Recurse -Force $probe -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path (Join-Path $probe 'src') | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'asm-probe-rust\Cargo.toml') $probe
Copy-Item (Join-Path $PSScriptRoot 'asm-probe-rust\src\main.rs') (Join-Path $probe 'src')
Copy-Item (Join-Path $repo 'rust-ver\src\assembler.rs') (Join-Path $probe 'src')
Push-Location $probe
try {
    & cargo run --release --offline -q
    if ($LASTEXITCODE -ne 0) { throw 'cargo run failed' }
} finally { Pop-Location }
