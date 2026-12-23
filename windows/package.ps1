param(
    [string]$WinSparkleDll,
    [string]$AppcastUrl,
    [string]$EdPublicKey,
    [string]$Iscc,
    # The architecture of the executables: the build machine's unless given.
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = $(if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') { 'arm64' } else { 'x64' }),
    # CI builds the engine and app in parallel jobs and places them first.
    [switch]$Prebuilt
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root
if ([bool]$AppcastUrl -ne [bool]$EdPublicKey) { throw 'Supply both AppcastUrl and EdPublicKey.' }
if ($AppcastUrl -and -not $WinSparkleDll) { throw 'Configured updates require WinSparkleDll.' }
if ($AppcastUrl -and ([uri]$AppcastUrl).Scheme -ne 'https') { throw 'AppcastUrl must use HTTPS.' }
if ($EdPublicKey -and [Convert]::FromBase64String($EdPublicKey).Length -ne 32) { throw 'EdPublicKey must encode 32 bytes.' }
$env:NEGS_APPCAST_URL = $AppcastUrl
$env:NEGS_ED_PUBLIC_KEY = $EdPublicKey
function Build([string[]]$Arguments) {
    # Windows PowerShell 5 wraps redirected native stderr as ErrorRecord,
    # including harmless compiler warnings. The process exit code is decisive.
    $ErrorActionPreference = 'Continue'
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed.' }
}
if ($Prebuilt) {
    foreach ($path in @('app/target/release/Negs.exe', 'target/release/spektrafilm-native.exe', 'target/release/spektrafilm.exe', 'target/release/spektrafilm-f64.exe')) {
        if (-not (Test-Path -LiteralPath $path)) { throw "Missing prebuilt $path" }
    }
} else {
    # Separate invocations prevent f64 feature unification changing the preview.
    Build @('build', '--release', '--locked', '-p', 'spektrafilm-native')
    Build @('build', '--release', '--locked', '-p', 'spektrafilm-cli', '--bin', 'spektrafilm')
    Build @('build', '--release', '--locked', '-p', 'spektrafilm-cli', '--features', 'precision-f64', '--bin', 'spektrafilm-f64')
    Build @('build', '--release', '--locked', '--manifest-path', 'app/Cargo.toml')
}
# A fresh staging directory makes repeated packaging safe and reproducible.
$stage = Join-Path $root ('target/windows-package-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage | Out-Null
Copy-Item -LiteralPath app/target/release/Negs.exe -Destination $stage
foreach ($name in @('spektrafilm-native.exe', 'spektrafilm.exe', 'spektrafilm-f64.exe')) {
    Copy-Item -LiteralPath (Join-Path 'target/release' $name) -Destination $stage
}
Copy-Item -LiteralPath data -Destination $stage -Recurse
Copy-Item -LiteralPath LICENSE -Destination $stage
# The fonts built into the executables, under the SIL Open Font License 1.1:
# Newsreader (the interface) and Barlow Condensed (film borders).
Copy-Item -LiteralPath app/fonts/OFL-Newsreader.txt -Destination $stage
Copy-Item -LiteralPath crates/spektrafilm-io/fonts/OFL-BarlowCondensed.txt -Destination $stage
# The vendored RAW decoders compiled into the engine (vendor/README.md).
foreach ($pair in @(@('vendor/rawler/LICENSE', 'rawler-LICENSE.txt'), @('vendor/libraw/LICENSE.LGPL', 'LibRaw-LICENSE.LGPL.txt'),
                    @('vendor/libraw/LICENSE.CDDL', 'LibRaw-LICENSE.CDDL.txt'), @('vendor/libraw/COPYRIGHT', 'LibRaw-COPYRIGHT.txt'),
                    @('vendor/libheif/COPYING', 'libheif-COPYING.txt'), @('vendor/libde265/COPYING', 'libde265-COPYING.txt'),
                    @('vendor/x265/COPYING', 'x265-COPYING.txt'))) {
    Copy-Item -LiteralPath $pair[0] -Destination (Join-Path $stage $pair[1])
}
$gitRoot = $root.Replace('\', '/')
& git -c "safe.directory=$gitRoot" archive --format=zip "--output=$(Join-Path $stage 'source.zip')" HEAD
if ($LASTEXITCODE -ne 0) { throw 'Source archive failed.' }
$output = Join-Path $root 'target/windows-dist'
New-Item -ItemType Directory -Force -Path $output | Out-Null
# Portable builds omit WinSparkle.dll so they never run the per-user installer
# over %LOCALAPPDATA%\Programs\Negs; updates::configured() stays false there.
Compress-Archive -Path (Join-Path $stage '*') -DestinationPath (Join-Path $output 'Negs-portable.zip') -Force
if ($WinSparkleDll) {
    Copy-Item -LiteralPath $WinSparkleDll -Destination (Join-Path $stage 'WinSparkle.dll')
    $dllDir = Split-Path $WinSparkleDll -Parent
    $license = Join-Path $dllDir 'COPYING'
    if (-not (Test-Path -LiteralPath $license)) { throw 'Place the WinSparkle COPYING license beside the DLL.' }
    Copy-Item -LiteralPath $license -Destination (Join-Path $stage 'WinSparkle-COPYING')
    $expatLicense = Join-Path $dllDir 'COPYING.expat'
    if (Test-Path -LiteralPath $expatLicense) {
        Copy-Item -LiteralPath $expatLicense -Destination (Join-Path $stage 'WinSparkle-COPYING.expat')
    }
}
if ($Iscc) {
    & $Iscc "/DStageDir=$stage" "/DOutputDir=$output" "/DArch=$Arch" (Join-Path $PSScriptRoot 'installer.iss')
    if ($LASTEXITCODE -ne 0) { throw 'Installer compilation failed.' }
}
Write-Output "Package ($Arch): $output"
Write-Output "Staging: $stage"
