param([string]$ToolchainRoot = $env:NM_TOOLCHAIN, [switch]$Rebuild)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem

$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceParent = Split-Path -Parent $projectRoot
$cache = Join-Path $projectRoot 'build\deps'
$runtime = Join-Path $projectRoot 'build\runtime'
$legacyCache = Join-Path $workspaceParent 'NativeMirror-NT\build\deps'
New-Item -ItemType Directory -Force $cache, $runtime | Out-Null

function Get-PinnedArchive([string]$Name, [string]$Url, [string]$Hash) {
    $file = Join-Path $cache $Name
    if (-not (Test-Path -LiteralPath $file)) {
        $legacy = Join-Path $legacyCache $Name
        if ((Test-Path -LiteralPath $legacy) -and ((Get-FileHash -LiteralPath $legacy).Hash -eq $Hash)) {
            Copy-Item -LiteralPath $legacy -Destination $file -Force
        } else {
            $part = "$file.download"
            & curl.exe --fail --silent --show-error --location --proto '=https' --retry 2 -o $part $Url
            if ($LASTEXITCODE -ne 0 -or (Get-FileHash -LiteralPath $part).Hash -ne $Hash) {
                throw "Download failed or hash mismatch: $Name"
            }
            Move-Item -LiteralPath $part -Destination $file -Force
        }
    }
    if ((Get-FileHash -LiteralPath $file).Hash -ne $Hash) { throw "SHA-256 mismatch: $Name" }
}

Get-PinnedArchive 'runtime.zip' 'https://github.com/RayrenSX/iPhoneMirror/releases/download/v1.8.3/iPhoneMirror-v1.8.3-win-x64.zip' '97C5DED39A9437069CB24FD4EE59FE9775C1EBCF2700E3FD6305C9E424396BF0'
Get-PinnedArchive 'iPhoneMirror-v1.8.3-source.zip' 'https://codeload.github.com/RayrenSX/iPhoneMirror/zip/refs/tags/v1.8.3' '0E04279CA4A37D5B26CFF1F23D241855AD3CDD22018DEFEAA7CB29440A82C2B4'

function Copy-ArchiveFiles([string]$Archive, [string]$Prefix, [string[]]$Names) {
    $zip = [IO.Compression.ZipFile]::OpenRead((Join-Path $cache $Archive))
    try {
        foreach ($name in $Names) {
            $entry = $zip.GetEntry($Prefix + $name)
            if (-not $entry -or $entry.Length -le 0) { throw "Missing dependency: $name" }
            $dest = Join-Path $runtime $name
            [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest)) | Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $dest, $true)
        }
    } finally { $zip.Dispose() }
}

$runtimeFiles = @(
    'iPhoneMirror.Driver.exe','iPhoneMirror.UsbConfigurationSwitch.exe','libusb-1.0.dll','libusb0.dll',
    'msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll','LICENSE','DRIVER_DEPENDENCIES.md',
    'licenses/libusb-COPYING.txt','licenses/libusb-win32-COPYING-LGPL.txt','licenses/WPF-UI-LICENSE.md','licenses/WPF-UI-ThirdPartyNotices.txt',
    'Wireless/iPhoneMirror.WirelessHost.exe','Wireless/airplay2dll.dll','Wireless/dnssd.dll','Wireless/avcodec-58.dll',
    'Wireless/avutil-56.dll','Wireless/swresample-3.dll','Wireless/swscale-5.dll','Wireless/msvcp140.dll',
    'Wireless/vcruntime140.dll','Wireless/vcruntime140_1.dll','Wireless/licenses/LICENSE-FFMPEG-LGPL-2.1.txt',
    'Wireless/licenses/LICENSE-MIT.txt','Wireless/licenses/LICENSE-PLAYFAIR-GPL-3.0.md','Wireless/licenses/NOTICE-FDK-AAC.txt',
    'Wireless/licenses/SHA256SUMS.txt','Wireless/licenses/SOURCE.md'
)
Copy-ArchiveFiles 'runtime.zip' 'iPhoneMirror-v1.8.3-win-x64/' $runtimeFiles

$wireless = Join-Path $runtime 'Wireless'
foreach ($line in Get-Content -LiteralPath (Join-Path $wireless 'licenses\SHA256SUMS.txt')) {
    if ($line -notmatch '^([a-f0-9]{64})\s+bin/x64/([a-z0-9_-]+\.dll)$') { throw 'Invalid wireless manifest' }
    if ((Get-FileHash (Join-Path $wireless $Matches[2])).Hash -ne $Matches[1]) { throw 'Wireless library mismatch' }
}
if ((Get-FileHash (Join-Path $wireless 'iPhoneMirror.WirelessHost.exe')).Hash -ne '9D2CB0FFD211ABC6175DE3A3BCEBF3C8C7EEA0F3A69EC02996FA8C0359376CA2') { throw 'Wireless host mismatch' }
if ((Get-FileHash (Join-Path $runtime 'iPhoneMirror.Driver.exe')).Hash -ne '87C44380C84268309924C5777E87232B27D249B2F78F351259EF516DE8B8EE65') { throw 'Driver helper mismatch' }

$nativeDir = Join-Path $projectRoot 'build\build-native'
$coreDll = Join-Path $nativeDir 'bin\iPhoneMirror.Core.dll'
$wirelessHostExe = Join-Path $nativeDir 'bin\iPhoneMirror.WirelessHost.exe'
$stamp = Join-Path $nativeDir 'inputs.txt'
$inputs = (Get-ChildItem (Join-Path $projectRoot 'native') -File -Recurse | Sort-Object FullName | Get-FileHash | ForEach-Object { $_.Hash }) -join ','
$expectedStamp = if ((Test-Path $coreDll) -and (Test-Path $wirelessHostExe)) {
    "$inputs,$((Get-FileHash $coreDll).Hash),$((Get-FileHash $wirelessHostExe).Hash)"
} else { '' }
if ($Rebuild -or !(Test-Path $coreDll) -or !(Test-Path $wirelessHostExe) -or !(Test-Path $stamp) -or ([IO.File]::ReadAllText($stamp) -ne $expectedStamp)) {
    & (Join-Path $projectRoot 'native\BuildNative.ps1') -ToolchainRoot $ToolchainRoot -BuildDirectory $nativeDir -RunProtocolTests
    $expectedStamp = "$inputs,$((Get-FileHash $coreDll).Hash),$((Get-FileHash $wirelessHostExe).Hash)"
    [IO.File]::WriteAllText($stamp, $expectedStamp)
}
Copy-Item -LiteralPath $coreDll -Destination $runtime -Force
Copy-Item -LiteralPath $wirelessHostExe -Destination (Join-Path $wireless 'iPhoneMirror.WirelessHost.exe') -Force
& (Join-Path $wireless 'iPhoneMirror.WirelessHost.exe') --check-runtime
if ($LASTEXITCODE -ne 0) { throw "Built wireless host failed runtime preflight ($LASTEXITCODE)" }
$runtimeFiles += 'iPhoneMirror.Core.dll'
$runtimeFiles | Set-Content -LiteralPath (Join-Path $projectRoot 'build\runtime-files.txt') -Encoding ASCII
Write-Output "Runtime prepared: $runtime"
