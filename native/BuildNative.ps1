param(
    [string]$ToolchainRoot,
    [string]$BuildDirectory = (Join-Path (Split-Path -Parent $PSScriptRoot) 'build\build-native'),
    [switch]$RunProtocolTests
)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
New-Item -ItemType Directory -Force -Path $BuildDirectory | Out-Null
$buildRoot = (Resolve-Path -LiteralPath $BuildDirectory).Path

if (-not $ToolchainRoot -and -not (Get-Command cl.exe -ErrorAction SilentlyContinue)) {
    $fallbackMsvc = Join-Path (Split-Path -Parent $projectRoot) 'work\toolchain\portable-msvc\msvc'
    if (Test-Path -LiteralPath $fallbackMsvc -PathType Container) { $ToolchainRoot = $fallbackMsvc }
}
if ($ToolchainRoot) {
    $tools = (Resolve-Path -LiteralPath $ToolchainRoot).Path
    $msvc = Get-ChildItem -LiteralPath (Join-Path $tools 'VC\Tools\MSVC') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    $sdk = Get-ChildItem -LiteralPath (Join-Path $tools 'Windows Kits\10\Include') -Directory | Sort-Object Name -Descending | Select-Object -First 1
    $compilerBin = Join-Path $msvc.FullName 'bin\Hostx64\x64'
    $sdkBin = Join-Path $tools ('Windows Kits\10\bin\' + $sdk.Name + '\x64')
    $env:PATH = $compilerBin + ';' + $sdkBin + ';' + $env:PATH
    $env:INCLUDE = (Join-Path $msvc.FullName 'include') + ';' + (($sdk.FullName + '\ucrt'),($sdk.FullName + '\shared'),($sdk.FullName + '\um'),($sdk.FullName + '\winrt'),($sdk.FullName + '\cppwinrt') -join ';')
    $env:LIB = (Join-Path $msvc.FullName 'lib\x64') + ';' + (Join-Path $tools ('Windows Kits\10\Lib\' + $sdk.Name + '\ucrt\x64')) + ';' + (Join-Path $tools ('Windows Kits\10\Lib\' + $sdk.Name + '\um\x64'))
}

$compiler = (Get-Command cl.exe -ErrorAction Stop).Source
$resourceCompiler = (Get-Command rc.exe -ErrorAction Stop).Source
$archive = Join-Path $projectRoot 'build\deps\iPhoneMirror-v1.8.3-source.zip'
if ((Get-FileHash -LiteralPath $archive).Hash -ne '0E04279CA4A37D5B26CFF1F23D241855AD3CDD22018DEFEAA7CB29440A82C2B4') { throw 'Source archive mismatch' }

Expand-Archive -LiteralPath $archive -DestinationPath $buildRoot -Force
$sourceRoot = Join-Path $buildRoot 'iPhoneMirror-1.8.3'
$core = Join-Path $sourceRoot 'src\Core'
$patches = Join-Path $PSScriptRoot 'patches'

Copy-Item -LiteralPath (Join-Path $patches 'WirelessReceiverHub.cpp') -Destination (Join-Path $core 'src\Capture\WirelessReceiverHub.cpp') -Force
Copy-Item -LiteralPath (Join-Path $patches 'D3D11PreviewRenderer.cpp') -Destination (Join-Path $core 'src\Renderer\D3D11PreviewRenderer.cpp') -Force
Copy-Item -LiteralPath (Join-Path $patches 'CaptureSession.cpp') -Destination (Join-Path $core 'src\Capture\CaptureSession.cpp') -Force
Copy-Item -LiteralPath (Join-Path $patches 'CoreApi.cpp') -Destination (Join-Path $core 'src\CoreApi.cpp') -Force
Copy-Item -LiteralPath (Join-Path $patches 'UsbRecoveryHandoff.h') -Destination (Join-Path $core 'src\Capture\UsbRecoveryHandoff.h') -Force
Copy-Item -LiteralPath (Join-Path $patches 'UsbConfigurationRestorePolicy.h') -Destination (Join-Path $core 'src\Capture\UsbConfigurationRestorePolicy.h') -Force
Copy-Item -LiteralPath (Join-Path $patches 'UsbConfigurationRestorePolicyTests.cpp') -Destination (Join-Path $core 'tests\UsbConfigurationRestorePolicyTests.cpp') -Force
Copy-Item -LiteralPath (Join-Path $patches 'WirelessHost.cpp') -Destination (Join-Path $sourceRoot 'src\WirelessHost\WirelessHost.cpp') -Force

$objects = Join-Path $buildRoot 'obj'
$bin = Join-Path $buildRoot 'bin'
New-Item -ItemType Directory -Force -Path $objects,$bin | Out-Null

$relativeSources = @('CoreApi.cpp','Logging.cpp','Protocol\Plist.cpp','Protocol\QuickTimePacket.cpp','Protocol\QuickTimeSession.cpp','Transport\Socket.cpp','Transport\UsbMuxClient.cpp','Transport\QtUsbTransport.cpp','Transport\LibUsb0Transport.cpp','Device\AppleUsbDiscovery.cpp','Device\DeviceManager.cpp','Capture\CaptureSession.cpp','Capture\WirelessReceiverHub.cpp','Capture\WirelessCaptureSession.cpp','Media\H264.cpp','Media\CoreMedia.cpp','Media\MediaFoundationDecoder.cpp','Audio\WasapiRenderer.cpp','Renderer\D3D11PreviewRenderer.cpp')
$sources = $relativeSources | ForEach-Object { Join-Path $core ('src\' + $_) }
$includes = @((Join-Path $core 'include'),(Join-Path $core 'src'),(Join-Path $sourceRoot 'src\WirelessHost'),(Join-Path $sourceRoot 'third_party\libusb\include'),(Join-Path $sourceRoot 'third_party\libusb-win32\include')) | ForEach-Object { '/I' + $_ }
$definitions = @('/DUNICODE','/D_UNICODE','/DWIN32_LEAN_AND_MEAN','/DNOMINMAX','/DNDEBUG')
$libraries = @('kernel32.lib','user32.lib','gdi32.lib','shell32.lib','oleaut32.lib','uuid.lib','comdlg32.lib','ws2_32.lib','bcrypt.lib','setupapi.lib','cfgmgr32.lib','advapi32.lib','mfplat.lib','mf.lib','mfuuid.lib','wmcodecdspuuid.lib','d3d11.lib','d3dcompiler.lib','dcomp.lib','dxgi.lib','ole32.lib','avrt.lib','winhttp.lib','delayimp.lib',(Join-Path $sourceRoot 'third_party\libusb\lib\x64\libusb-1.0.lib'),(Join-Path $sourceRoot 'third_party\libusb-win32\lib\x64\libusb0-dynamic.lib'))

$resource = Join-Path $objects 'core.res'
& $resourceCompiler /nologo "/fo$resource" (Join-Path $core 'resources\iPhoneMirror.Core.rc')
if ($LASTEXITCODE -ne 0) { throw 'Native resources failed to compile' }

$common = @('/nologo','/std:c++20','/O2','/MT','/EHsc','/utf-8','/permissive-','/W3') + $definitions + $includes
Push-Location -LiteralPath $objects
try {
    & $compiler @common /DIPHONEMIRROR_CORE_EXPORTS /LD /MP2 @sources /link /INCREMENTAL:NO "/OUT:$bin\iPhoneMirror.Core.dll" "/IMPLIB:$objects\iPhoneMirror.Core.lib" /DELAYLOAD:libusb0.dll $resource @libraries
    if ($LASTEXITCODE -ne 0) { throw 'Native core compilation failed' }

    $wirelessHostSrc = Join-Path $sourceRoot 'src\WirelessHost'
    $wirelessHostFlags = @('/nologo','/std:c++20','/O2','/MT','/EHsc','/utf-8','/permissive-','/W4','/I' + $wirelessHostSrc) + $definitions
    & $compiler @wirelessHostFlags /MP2 (Join-Path $wirelessHostSrc 'WirelessHost.cpp') (Join-Path $wirelessHostSrc 'DlnaRenderer.cpp') /link /INCREMENTAL:NO "/OUT:$bin\iPhoneMirror.WirelessHost.exe" bcrypt.lib ws2_32.lib winhttp.lib
    if ($LASTEXITCODE -ne 0) { throw 'Wireless host compilation failed' }

    $runtimeDir = Join-Path $projectRoot 'build\runtime'
    foreach ($name in @('libusb-1.0.dll','libusb0.dll','msvcp140.dll','vcruntime140.dll','vcruntime140_1.dll')) {
        Copy-Item -LiteralPath (Join-Path $runtimeDir $name) -Destination $bin -Force
    }
    if ($RunProtocolTests) {
        & $compiler @common (Join-Path $core 'tests\UsbConfigurationRestorePolicyTests.cpp') /link /INCREMENTAL:NO "/OUT:$bin\iPhoneMirror.UsbConfigurationRestorePolicy.Tests.exe"
        if ($LASTEXITCODE -ne 0) { throw 'USB restore policy tests compilation failed' }
        & (Join-Path $bin 'iPhoneMirror.UsbConfigurationRestorePolicy.Tests.exe')
        if ($LASTEXITCODE -ne 0) { throw 'USB restore policy tests failed' }

        $testObjects = $relativeSources | Where-Object { $_ -ne 'CoreApi.cpp' -and $_ -ne 'Renderer\D3D11PreviewRenderer.cpp' -and $_ -ne 'Device\DeviceManager.cpp' } | ForEach-Object { Join-Path $objects (([IO.Path]::GetFileNameWithoutExtension($_)) + '.obj') }
        & $compiler @common (Join-Path $core 'tests\CoreTests.cpp') @testObjects /link /INCREMENTAL:NO "/OUT:$bin\iPhoneMirror.Core.Tests.exe" /DELAYLOAD:libusb0.dll (Join-Path $objects 'iPhoneMirror.Core.lib') @libraries
        if ($LASTEXITCODE -ne 0) { throw 'Native tests compilation failed' }
        Copy-Item -LiteralPath (Join-Path $core 'tests\fixtures') -Destination $bin -Recurse -Force
        $testTemp = Join-Path $buildRoot 'test-temp'
        New-Item -ItemType Directory -Force -Path $testTemp | Out-Null
        $env:TEMP = $testTemp; $env:TMP = $testTemp
        Push-Location -LiteralPath $bin
        try {
            & (Join-Path $bin 'iPhoneMirror.Core.Tests.exe')
            if ($LASTEXITCODE -ne 0) { throw 'Native protocol tests failed' }
        } finally { Pop-Location }
    }
} finally { Pop-Location }
Write-Output "Built native core: $bin\iPhoneMirror.Core.dll"
Write-Output "Built wireless host: $bin\iPhoneMirror.WirelessHost.exe"
