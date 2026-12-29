param([string]$ToolchainRoot = $env:NM_TOOLCHAIN)
$ErrorActionPreference = 'Stop'
$projectRoot = Split-Path -Parent $PSScriptRoot
$workspaceParent = Split-Path -Parent $projectRoot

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

Push-Location -LiteralPath $projectRoot
try {
    Write-Host '=== 1. Cargo workspace unit tests ==='
    & cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw 'cargo test failed' }

    $kernelOut = Join-Path $projectRoot 'build\kernel-out'
    $coreExe = Join-Path $kernelOut 'icast-core.exe'
    if (Test-Path -LiteralPath $coreExe) {
        Write-Host '=== 2. Headless core --self-test ==='
        & $coreExe --self-test
        if ($LASTEXITCODE -ne 0) { throw 'icast-core --self-test failed' }
    }

    $fixtureScript = Join-Path $projectRoot 'tests\wireless-fixture\Run-WirelessFixtureTest.ps1'
    if ((Test-Path -LiteralPath $fixtureScript) -and (Test-Path -LiteralPath (Join-Path $kernelOut 'iPhoneMirror.Core.dll'))) {
        Write-Host '=== 3. Offline wireless IPC integration fixture ==='
        & powershell -NoProfile -ExecutionPolicy Bypass -File $fixtureScript -KernelDir $kernelOut
        if ($LASTEXITCODE -ne 0) { throw 'Wireless fixture integration test failed' }
    }
} finally { Pop-Location }

Write-Host '=== ALL VERIFICATION CHECKS PASSED ==='
