$ErrorActionPreference = 'Stop'
Set-Location (Split-Path -Parent $PSScriptRoot)

$env:CARGO_INCREMENTAL = '0'
$env:CARGO_PROFILE_RELEASE_STRIP = 'symbols'

cargo build --release --locked --package atelje-app --bin atelje
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

python scripts/package-windows.py
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$version = python -c "import tomllib; print(tomllib.load(open('Cargo.toml', 'rb'))['workspace']['package']['version'])"
$payload = (Resolve-Path 'dist\windows').Path
$uninstall = (Resolve-Path 'dist\windows-uninstall.nsh').Path

$makensis = (Get-Command makensis -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source)
if (-not $makensis) {
  $makensis = @(
    'C:\Program Files (x86)\NSIS\makensis.exe'
    'C:\Program Files\NSIS\makensis.exe'
  ) | Where-Object { Test-Path $_ } | Select-Object -First 1
}
if (-not $makensis) {
  throw 'NSIS makensis.exe was not found.'
}

& $makensis /WX "/DAPP_VERSION=$version" "/DPAYLOAD_DIR=$payload" "/DUNINSTALL_FILES=$uninstall" build\windows.nsi
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
