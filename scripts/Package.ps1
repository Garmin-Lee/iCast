param([string]$ToolchainRoot = $env:NM_TOOLCHAIN, [switch]$RebuildNative)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceParent = Split-Path -Parent $projectRoot
$outputs = Join-Path $workspaceParent 'outputs'
$target = Join-Path $outputs 'iCast'

# Activate Cargo and portable MSVC if needed
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path -LiteralPath $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }
if (-not $ToolchainRoot -and -not (Get-Command link.exe -ErrorAction SilentlyContinue)) {
    $fallbackMsvc = Join-Path $workspaceParent 'work\toolchain\portable-msvc\msvc'
    if (Test-Path -LiteralPath $fallbackMsvc -PathType Container) { $ToolchainRoot = $fallbackMsvc }
}
if ($ToolchainRoot) {
    $tools = (Resolve-Path -LiteralPath $ToolchainRoot).Path
    $msvc = Get-ChildItem -LiteralPath (Join-Path $tools 'VC\Tools\MSVC') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    $sdk = Get-ChildItem -LiteralPath (Join-Path $tools 'Windows Kits\10\Include') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    $env:PATH = (Join-Path $msvc.FullName 'bin\Hostx64\x64') + ';' + (Join-Path $tools ('Windows Kits\10\bin\' + $sdk.Name + '\x64')) + ';' + $env:PATH
    $env:INCLUDE = (Join-Path $msvc.FullName 'include') + ';' + (($sdk.FullName + '\ucrt'),($sdk.FullName + '\shared'),($sdk.FullName + '\um'),($sdk.FullName + '\winrt'),($sdk.FullName + '\cppwinrt') -join ';')
    $env:LIB = (Join-Path $msvc.FullName 'lib\x64') + ';' + (Join-Path $tools ('Windows Kits\10\Lib\' + $sdk.Name + '\ucrt\x64')) + ';' + (Join-Path $tools ('Windows Kits\10\Lib\' + $sdk.Name + '\um\x64'))
}

# Read version from root Cargo.toml
$cargoToml = Get-Content -LiteralPath (Join-Path $projectRoot 'Cargo.toml') -Raw -Encoding UTF8
if ($cargoToml -notmatch 'version\s*=\s*"(\d+\.\d+\.\d+)"') { throw 'Could not parse workspace version from Cargo.toml' }
$version = $Matches[1]

# Prepare pinned native + wireless runtimes
& (Join-Path $PSScriptRoot 'PrepareRuntime.ps1') -ToolchainRoot $ToolchainRoot -Rebuild:$RebuildNative

# Build Rust release binaries (remap local paths so public binaries contain no local user paths)
Push-Location -LiteralPath $projectRoot
$prevRustFlags = $env:RUSTFLAGS
try {
    $cargoHome = Join-Path $env:USERPROFILE '.cargo'
    $env:RUSTFLAGS = "--remap-path-prefix=$projectRoot=icast --remap-path-prefix=$cargoHome=cargo"
    & cargo build --release --workspace
    if ($LASTEXITCODE -ne 0) { throw 'Cargo release build failed' }
} finally {
    $env:RUSTFLAGS = $prevRustFlags
    Pop-Location
}

$releaseBin = Join-Path $projectRoot 'target\release'
$runtimeDir = Join-Path $projectRoot 'build\runtime'
$kernelOut = Join-Path $projectRoot 'build\kernel-out'
$runtimeList = Get-Content -LiteralPath (Join-Path $projectRoot 'build\runtime-files.txt')

# Populate dev kernel-out for local testing
New-Item -ItemType Directory -Force $kernelOut | Out-Null
foreach ($rel in $runtimeList) {
    $dst = Join-Path $kernelOut $rel
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
    Copy-Item -LiteralPath (Join-Path $runtimeDir $rel) -Destination $dst -Force
}
Copy-Item -LiteralPath (Join-Path $releaseBin 'icast-core.exe') -Destination $kernelOut -Force
Copy-Item -LiteralPath (Join-Path $releaseBin 'icast-recovery.exe') -Destination $kernelOut -Force

# Check running processes in output folder
$running = Get-Process -Name iCast, icast-core, icast-recovery -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$target*" }
if ($running) { throw 'iCast is currently running from the output folder; close it first.' }

if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
New-Item -ItemType Directory -Force $target | Out-Null

# Main Tauri desktop executable
Copy-Item -LiteralPath (Join-Path $releaseBin 'iCast.exe') -Destination (Join-Path $target 'iCast.exe') -Force

# Kernel and pinned runtimes (strict allowlist; never ship logs or settings.json)
$kernelTarget = Join-Path $target 'resources\kernel'
New-Item -ItemType Directory -Force $kernelTarget | Out-Null
foreach ($rel in $runtimeList) {
    $src = Join-Path $runtimeDir $rel
    $dst = Join-Path $kernelTarget $rel
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dst)) | Out-Null
    Copy-Item -LiteralPath $src -Destination $dst -Force
}
Copy-Item -LiteralPath (Join-Path $releaseBin 'icast-core.exe') -Destination $kernelTarget -Force
Copy-Item -LiteralPath (Join-Path $releaseBin 'icast-recovery.exe') -Destination $kernelTarget -Force
$uiLicenseDst = Join-Path $kernelTarget 'licenses'
New-Item -ItemType Directory -Force $uiLicenseDst | Out-Null
foreach ($lic in 'LICENSE-hls.js.txt', 'LICENSE-mpegts.js.txt') {
    $licPath = Join-Path $projectRoot ("apps\desktop\ui\vendor\$lic")
    if (Test-Path -LiteralPath $licPath -PathType Leaf) {
        Copy-Item -LiteralPath $licPath -Destination (Join-Path $uiLicenseDst $lic) -Force
    }
}

# Root release documents & legal notices
foreach ($doc in 'LICENSE', 'NOTICE.md', 'THIRD_PARTY_NOTICES.md', 'README.md') {
    $docPath = Join-Path $projectRoot $doc
    if (-not (Test-Path -LiteralPath $docPath -PathType Leaf)) { throw "Missing release document: $doc" }
    Copy-Item -LiteralPath $docPath -Destination (Join-Path $target $doc) -Force
}

$zip = Join-Path $outputs "iCast-$version-win-x64.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -Path $target -DestinationPath $zip -CompressionLevel Optimal

# Post-package archive verification
$archive = [IO.Compression.ZipFile]::OpenRead($zip)
try {
    $entries = $archive.Entries | ForEach-Object { $_.FullName -replace '\\', '/' }
    $required = @(
        'iCast/iCast.exe',
        'iCast/LICENSE',
        'iCast/NOTICE.md',
        'iCast/THIRD_PARTY_NOTICES.md',
        'iCast/README.md',
        'iCast/resources/kernel/icast-core.exe',
        'iCast/resources/kernel/icast-recovery.exe',
        'iCast/resources/kernel/iPhoneMirror.Core.dll',
        'iCast/resources/kernel/iPhoneMirror.Driver.exe',
        'iCast/resources/kernel/Wireless/iPhoneMirror.WirelessHost.exe',
        'iCast/resources/kernel/Wireless/airplay2dll.dll',
        'iCast/resources/kernel/Wireless/dnssd.dll',
        'iCast/resources/kernel/Wireless/licenses/NOTICE-FDK-AAC.txt',
        'iCast/resources/kernel/Wireless/licenses/LICENSE-FFMPEG-LGPL-2.1.txt',
        'iCast/resources/kernel/licenses/LICENSE-hls.js.txt',
        'iCast/resources/kernel/licenses/LICENSE-mpegts.js.txt'
    )
    foreach ($req in $required) {
        if ($entries -notcontains $req) { throw "Archive verification failed: missing $req" }
    }
    $forbidden = $entries | Where-Object { $_ -match '(^|/)settings\.json$|(^|/)logs/|NativeMirror|NAudio' }
    if ($forbidden) { throw ("Archive verification failed: unexpected entries: " + ($forbidden -join ', ')) }
} finally {
    $archive.Dispose()
}

$hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
[IO.File]::WriteAllText("$zip.sha256", "$hash  iCast-$version-win-x64.zip`n", (New-Object Text.UTF8Encoding $false))

$sizeMb = [math]::Round(((Get-ChildItem $target -Recurse | Measure-Object Length -Sum).Sum / 1MB), 1)
$zipMb = [math]::Round(((Get-Item $zip).Length / 1MB), 1)
"Packaged: $target ($sizeMb MB)"
"Zip: $zip ($zipMb MB)"
"SHA-256: $hash"
