# Builds PdfCraft for Windows and packs it as a clapp: clapp/out/com.breksos.pdfcraft-windows-x64.clapp.
param(
    # The cargo profile to build and take the programs from.
    [string]$CargoProfile = 'release',
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
if (-not $SkipBuild) {
    Push-Location $root
    try { cargo build --locked --profile $CargoProfile -p pdfcraft -p pdfcraft-agent } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
}
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$built = Join-Path $target $CargoProfile

# The folder that becomes the package: only what is listed here goes in.
$pkg = Join-Path $PSScriptRoot 'pkg'
if (Test-Path $pkg) { Remove-Item $pkg -Recurse -Force }
foreach ($dir in 'bin', 'assets', 'licenses') { [void](New-Item -ItemType Directory -Force (Join-Path $pkg $dir)) }
Copy-Item (Join-Path $PSScriptRoot 'clatch.json') $pkg
Copy-Item (Join-Path $PSScriptRoot 'assets\*.png') (Join-Path $pkg 'assets')
Copy-Item (Join-Path $built 'pdfcraft.exe'), (Join-Path $built 'pdfcraft-agent.exe') (Join-Path $pkg 'bin')
Get-ChildItem $root -File | Where-Object { $_.Name -match '^(LICENSE|NOTICE|ATTRIBUTION\.md|THIRD)' } | Copy-Item -Destination (Join-Path $pkg 'licenses')

$clatch = Get-Command clatch -ErrorAction SilentlyContinue
$clatch = if ($clatch) { $clatch.Source } else { Join-Path $env:LOCALAPPDATA 'Clatch\bin\clatch.exe' }
& $clatch validate $pkg
if ($LASTEXITCODE -ne 0) { throw 'the package does not meet the contract' }
$out = Join-Path $PSScriptRoot 'out'
[void](New-Item -ItemType Directory -Force $out)
Push-Location $out
try { & $clatch pack $pkg } finally { Pop-Location }
if ($LASTEXITCODE -ne 0) { throw 'packing failed' }
Get-ChildItem $out -File | Select-Object Name, Length
