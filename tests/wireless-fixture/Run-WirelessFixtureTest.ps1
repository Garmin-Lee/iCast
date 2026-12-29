# Offline isolated Windows wireless media integration test runner for iCast.
# Compiles the C# 5 synthetic mock host and test runner into build\fixture\bin
# and exercises the real iPhoneMirror.Core.dll without modifying the target kernel directory.
param(
    [string]$KernelDir,
    [string]$WorkDir,
    [switch]$Rebuild,
    [switch]$KeepTemp
)

$ErrorActionPreference = 'Stop'

$scriptDir = $PSScriptRoot
$ntRoot = Split-Path -Parent (Split-Path -Parent $scriptDir)
$repoRoot = Split-Path -Parent $ntRoot

function Resolve-KernelDirectory {
    param([string]$Requested)

    $candidates = New-Object System.Collections.Generic.List[string]
    if (-not [string]::IsNullOrWhiteSpace($Requested)) {
        $candidates.Add($Requested)
        if (-not [System.IO.Path]::IsPathRooted($Requested)) {
            $candidates.Add((Join-Path $ntRoot $Requested))
            $candidates.Add((Join-Path $repoRoot $Requested))
        }
    } else {
        $candidates.Add((Join-Path $ntRoot 'build\kernel-out'))
    }

    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Container) {
            $full = (Resolve-Path -LiteralPath $candidate).Path
            $coreDll = Join-Path $full 'iPhoneMirror.Core.dll'
            if (Test-Path -LiteralPath $coreDll -PathType Leaf) {
                return $full
            }
        }
    }

    if ([string]::IsNullOrWhiteSpace($Requested)) {
        throw 'Build the NT kernel first or pass -KernelDir explicitly.'
    }
    throw "Could not locate iPhoneMirror.Core.dll under KernelDir '$Requested'."
}

function Needs-Compile {
    param([string]$OutputExe, [string[]]$Sources, [bool]$Force)
    if ($Force -or -not (Test-Path -LiteralPath $OutputExe -PathType Leaf)) {
        return $true
    }
    $exeTime = (Get-Item -LiteralPath $OutputExe).LastWriteTimeUtc
    foreach ($src in $Sources) {
        if ((Get-Item -LiteralPath $src).LastWriteTimeUtc -gt $exeTime) {
            return $true
        }
    }
    return $false
}

$resolvedKernelDir = Resolve-KernelDirectory -Requested $KernelDir

if ([string]::IsNullOrWhiteSpace($WorkDir)) {
    $resolvedWorkDir = Join-Path $ntRoot 'build\fixture'
} elseif ([System.IO.Path]::IsPathRooted($WorkDir)) {
    $resolvedWorkDir = $WorkDir
} else {
    $resolvedWorkDir = Join-Path (Get-Location).Path $WorkDir
}

$binDir = Join-Path $resolvedWorkDir 'bin'
$runsDir = Join-Path $resolvedWorkDir 'runs'
New-Item -ItemType Directory -Force -Path $binDir, $runsDir | Out-Null

$csc = Join-Path $env:WINDIR 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $csc -PathType Leaf)) {
    throw "Windows .NET Framework 64-bit csc.exe not found: $csc"
}

$ipcSrc = Join-Path $scriptDir 'IpcProtocol.cs'
$hostSrc = Join-Path $scriptDir 'MockWirelessHost.cs'
$testSrc = Join-Path $scriptDir 'WirelessIntegrationTest.cs'
$hostExe = Join-Path $binDir 'MockWirelessHost.exe'
$testExe = Join-Path $binDir 'WirelessIntegrationTest.exe'

$cscCommon = @('/nologo', '/platform:x64', '/optimize+', '/codepage:65001', '/warn:4', '/warnaserror+', '/target:exe', '/reference:System.dll', '/reference:System.Core.dll')

if (Needs-Compile -OutputExe $hostExe -Sources @($ipcSrc, $hostSrc) -Force $Rebuild.IsPresent) {
    & $csc @cscCommon "/out:$hostExe" $ipcSrc $hostSrc
    if ($LASTEXITCODE -ne 0) {
        throw "MockWirelessHost compilation failed (exit $LASTEXITCODE)."
    }
}

if (Needs-Compile -OutputExe $testExe -Sources @($ipcSrc, $testSrc) -Force $Rebuild.IsPresent) {
    & $csc @cscCommon "/out:$testExe" $ipcSrc $testSrc
    if ($LASTEXITCODE -ne 0) {
        throw "WirelessIntegrationTest compilation failed (exit $LASTEXITCODE)."
    }
}

$runId = [Guid]::NewGuid().ToString('N')
$runDir = Join-Path $runsDir $runId
$sysTemp = Join-Path $runDir 'sys-temp'
New-Item -ItemType Directory -Force -Path $sysTemp | Out-Null

$prevTemp = $env:TEMP
$prevTmp = $env:TMP
$exitCode = 1
try {
    $env:TEMP = $sysTemp
    $env:TMP = $sysTemp
    Write-Host "KernelDir: $resolvedKernelDir"
    Write-Host "RunTemp:   $runDir"
    & $testExe --kernel-dir $resolvedKernelDir --host-exe $hostExe --temp-dir $runDir
    $exitCode = $LASTEXITCODE
} finally {
    $env:TEMP = $prevTemp
    $env:TMP = $prevTmp
    if ($exitCode -eq 0 -and -not $KeepTemp.IsPresent) {
        $expected = [IO.Path]::GetFullPath((Join-Path $runsDir $runId))
        if ((Resolve-Path -LiteralPath $runDir).Path -ne $expected) { throw 'Unexpected test path' }
        Remove-Item -LiteralPath $expected -Recurse -Force
    } elseif ($exitCode -ne 0) {
        Write-Host "Preserved failed run diagnostics at: $runDir"
    }
}

exit $exitCode
