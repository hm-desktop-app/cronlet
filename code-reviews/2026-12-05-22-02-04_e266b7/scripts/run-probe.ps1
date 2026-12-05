$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../../..')).Path
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('cronlet-review-probe-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path (Join-Path $scratch 'src') -Force | Out-Null

$repoToml = $repo.Replace('\', '/')
@"
[package]
name = "cronlet-review-probe"
version = "0.0.0"
edition = "2024"

[dependencies]
chrono = { version = "=0.4.45", default-features = false, features = ["clock", "std"] }
cronlet = { path = "$repoToml" }
"@ | Set-Content -LiteralPath (Join-Path $scratch 'Cargo.toml') -Encoding utf8
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'probe.rs') -Destination (Join-Path $scratch 'src/main.rs')

Write-Output "Scratch directory $scratch"
cargo run --release --offline --manifest-path (Join-Path $scratch 'Cargo.toml') -- $scratch
if ($LASTEXITCODE -ne 0) {
    throw "Probe exited with code $LASTEXITCODE"
}
