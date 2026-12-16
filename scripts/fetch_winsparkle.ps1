# Fetches WinSparkle, the Windows app's updater, pinned and checked, into
# target/winsparkle/<version> once, and prints the path to <arch>/WinSparkle.dll.
# Places COPYING and COPYING.expat beside each DLL for windows/package.ps1.
#
#   scripts/fetch_winsparkle.ps1 [-Arch x64|arm64] [-TargetDir PATH]
param(
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = $(if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }),
    [string]$TargetDir
)
$ErrorActionPreference = 'Stop'

$version = '0.9.4'
$sha256 = '6037df37fc263bd1650a1c4949681a9d40ffe991d01f35892a406cb5d103c976'
$url = "https://github.com/vslavik/winsparkle/releases/download/v$version/WinSparkle-$version.zip"

$repoRoot = Split-Path $PSScriptRoot -Parent
if (-not $TargetDir) {
    $TargetDir = Join-Path $repoRoot 'target'
}
$out = Join-Path $TargetDir "winsparkle/$version"
$marker = Join-Path $out '.complete'

if (-not (Test-Path -LiteralPath $marker)) {
    if (Test-Path -LiteralPath $out) {
        Remove-Item -LiteralPath $out -Recurse -Force
    }
    New-Item -ItemType Directory -Force -Path $out | Out-Null
    $archivePart = Join-Path $out "WinSparkle-$version.zip.part"
    $archive = Join-Path $out "WinSparkle-$version.zip"
    $ProgressPreference = 'SilentlyContinue'
    Invoke-WebRequest -Uri $url -OutFile $archivePart -UseBasicParsing
    $actual = (Get-FileHash -LiteralPath $archivePart -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $sha256) {
        Remove-Item -LiteralPath $archivePart -Force -ErrorAction SilentlyContinue
        throw "WinSparkle checksum mismatch: expected $sha256, got $actual"
    }
    Move-Item -LiteralPath $archivePart -Destination $archive -Force
    $unpacked = Join-Path $out 'unpacked'
    Expand-Archive -LiteralPath $archive -DestinationPath $unpacked -Force
    $srcRoot = Join-Path $unpacked "WinSparkle-$version"
    foreach ($pair in @(@('x64', 'x64/Release/WinSparkle.dll'), @('arm64', 'ARM64/Release/WinSparkle.dll'))) {
        $archDir = Join-Path $out $pair[0]
        New-Item -ItemType Directory -Force -Path $archDir | Out-Null
        Copy-Item -LiteralPath (Join-Path $srcRoot $pair[1]) -Destination (Join-Path $archDir 'WinSparkle.dll')
        Copy-Item -LiteralPath (Join-Path $srcRoot 'COPYING') -Destination (Join-Path $archDir 'COPYING')
        Copy-Item -LiteralPath (Join-Path $srcRoot 'COPYING.expat') -Destination (Join-Path $archDir 'COPYING.expat')
    }
    Copy-Item -LiteralPath (Join-Path $srcRoot 'bin/winsparkle-tool.exe') -Destination (Join-Path $out 'winsparkle-tool.exe')
    Remove-Item -LiteralPath $unpacked -Recurse -Force
    Remove-Item -LiteralPath $archive -Force
    New-Item -ItemType File -Path $marker | Out-Null
}

Write-Output (Join-Path $out "$Arch\WinSparkle.dll")
