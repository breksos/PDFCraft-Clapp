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

$out = Join-Path $PSScriptRoot 'out'
[void](New-Item -ItemType Directory -Force $out)
$manifest = Get-Content (Join-Path $pkg 'clatch.json') -Raw | ConvertFrom-Json

$clatch = Get-Command clatch -ErrorAction SilentlyContinue
$clatch = if ($clatch) { $clatch.Source } else { Join-Path $env:LOCALAPPDATA 'Clatch\bin\clatch.exe' }
if (Test-Path $clatch) {
    & $clatch validate $pkg
    if ($LASTEXITCODE -ne 0) { throw 'the package does not meet the contract' }
    Push-Location $out
    try { & $clatch pack $pkg } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw 'packing failed' }
} else {
    # No launcher on this machine (a CI runner): check what clappkit's docs/format.md has a launcher refuse at install, then zip.
    foreach ($part in ($manifest.connector.cliBin -split '/')) {
        if ($part -notmatch '^[A-Za-z0-9._-]+$' -or $part -eq '..') { throw "connector.cliBin has an unsafe part: '$part'" }
    }
    if ($manifest.id -notmatch '^[A-Za-z0-9._-]+$') { throw "id is not path-segment safe: $($manifest.id)" }
    $launch = [string]$manifest.launch.windows
    if (-not $launch -or $launch -match '^/|\.\.|//|:|\\') { throw "launch.windows is not a safe relative path: '$launch'" }
    if (@($manifest.launch.PSObject.Properties.Name | Where-Object { $_ -in 'macos', 'linux' }).Count) { throw 'launch names another OS' }
    foreach ($file in $launch, "$($manifest.connector.cliBin).exe", $manifest.icon, $manifest.banner) {
        if (-not (Test-Path (Join-Path $pkg $file))) { throw "the manifest names a file the package lacks: $file" }
    }
    # Pictures (format.md section 9): icon square 512..1024 px and at most 1 MiB, banner 3440x512 and at most 2 MiB.
    Add-Type -AssemblyName System.Drawing
    foreach ($pic in @(@($manifest.icon, 1MB), @($manifest.banner, 2MB))) {
        $path = Join-Path $pkg $pic[0]
        $img = [Drawing.Image]::FromFile($path)
        try {
            $ok = if ($pic[0] -eq $manifest.icon) { $img.Width -eq $img.Height -and $img.Width -ge 512 -and $img.Width -le 1024 }
                  else { $img.Width -ge 3440 -and $img.Height -ge 512 -and $img.Width * 32 -eq $img.Height * 215 }
            if (-not $ok) { throw "$($pic[0]) is $($img.Width)x$($img.Height), which format.md does not allow" }
        } finally { $img.Dispose() }
        if ((Get-Item $path).Length -gt $pic[1]) { throw "$($pic[0]) is over its size limit" }
    }
    # The manifest at the root, entries named with '/', deflated.
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $zipPath = Join-Path $out "$($manifest.id)-windows-x64.clapp"
    if (Test-Path $zipPath) { Remove-Item $zipPath -Force }
    $zip = [IO.Compression.ZipFile]::Open($zipPath, 'Create')
    try {
        $base = (Resolve-Path $pkg).Path.TrimEnd('\') + '\'
        foreach ($f in Get-ChildItem $pkg -Recurse -File) {
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $f.FullName, $f.FullName.Substring($base.Length).Replace('\', '/'), 'Optimal')
        }
    } finally { $zip.Dispose() }
}
Get-ChildItem $out -File | Select-Object Name, Length
