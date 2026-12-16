<#
.SYNOPSIS
    One-shot builder for the Windows MSI installer (and optional ZIP package).

.DESCRIPTION
    Steps: build frontend -> compile both Windows binaries -> produce MSI via cargo-wix.
    Run this on a Windows x86_64 machine with Rust, Node.js, WiX Toolset v3 and
    cargo-wix installed. See DEPLOY_WINDOWS.md for prerequisite setup.

.EXAMPLE
    .\build-windows.ps1
    .\build-windows.ps1 -ZipOnly
    .\build-windows.ps1 -SkipFrontendBuild
#>
param(
    [switch]$ZipOnly,
    [switch]$SkipFrontendBuild,
    [switch]$SkipTests,
    [switch]$SkipFfmpegDownload
)

# Static ffmpeg build (gyan.dev essentials) bundled with the installer so
# RTSP snapshot / stream probing works on machines without a system ffmpeg.
$FFmpegUrl  = 'https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip'
$FFmpegHash = ''  # optional SHA256 pin; left empty to accept the current release

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$ProjectRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$ProfileName = 'release'
# Build with the host's native target (x86_64-pc-windows-msvc on a Windows x64
# machine). This matches wix/main.wxs's "target\$(var.Profile)\..." paths and
# the existing GitHub Actions workflow -- do NOT pass --target here.
$TargetDir   = Join-Path $ProjectRoot ("target\{0}" -f $ProfileName)
$OutDir      = Join-Path $ProjectRoot 'release'
# Read the package version straight from Cargo.toml so the MSI/EXE filename
# always matches the binary's own version.
$Version = (Select-String -Path (Join-Path $ProjectRoot 'Cargo.toml') -Pattern '^version\s*=\s*"([^"]+)"' |
            Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { throw 'Could not read version from Cargo.toml' }

function Write-Step($msg) { Write-Host "`n=== $msg ===" -ForegroundColor Cyan }
function Write-Ok($msg)   { Write-Host "[OK] $msg" -ForegroundColor Green }
function Write-Warn($msg) { Write-Host "[WARN] $msg" -ForegroundColor Yellow }

# ---------------------------------------------------------------- prerequisites
Write-Step '1/4 Checking prerequisites'
foreach ($cmd in @('cargo', 'node', 'npm')) {
    if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) {
        throw "Required command not found: $cmd"
    }
}
Write-Ok ("Rust:  " + (cargo --version))
Write-Ok ("Node:  " + (node --version))

$hostTriple = & rustc -vV | Select-String '^host:' | ForEach-Object { ($_ -split '\s+')[1] }
if ($hostTriple -ne 'x86_64-pc-windows-msvc') {
    Write-Warn "Host target is '$hostTriple'; expected 'x86_64-pc-windows-msvc'. MSI paths in main.wxs assume native MSVC build."
}
Write-Ok "Host target: $hostTriple"

if (-not $ZipOnly) {
    # cargo-wix invokes candle.exe / light.exe from WiX Toolset v3. Locate its
    # bin dir (not always on PATH) and prepend it for this process.
    $wixBin = Get-ChildItem 'C:\Program Files (x86)\WiX Toolset v3.*\bin' -ErrorAction SilentlyContinue |
              Select-Object -First 1
    if (-not $wixBin) {
        $wixBin = Get-ChildItem 'C:\Program Files\WiX Toolset v3.*\bin' -ErrorAction SilentlyContinue |
                  Select-Object -First 1
    }
    if ($wixBin) {
        $env:PATH = "$($wixBin.FullName);$env:PATH"
        Write-Ok ("WiX bin: " + $wixBin.FullName)
    } else {
        Write-Warn 'WiX Toolset v3 bin directory not found in standard locations; relying on PATH.'
    }

    if (-not (Get-Command cargo-wix -ErrorAction SilentlyContinue)) {
        throw 'Missing cargo-wix. Install it with: cargo install cargo-wix'
    }
    foreach ($cmd in @('candle.exe', 'light.exe')) {
        if (-not (Get-Command $cmd -ErrorAction SilentlyContinue)) {
            throw "Missing '$cmd'. Install WiX Toolset v3 (https://github.com/wixtoolset/wix3/releases)."
        }
    }
    Write-Ok 'WiX Toolset and cargo-wix present'
}

# ---------------------------------------------------------------- frontend
if (-not $SkipFrontendBuild) {
    Write-Step '2/4 Building frontend'
    Push-Location (Join-Path $ProjectRoot 'frontend')
    try {
        if (-not (Test-Path 'node_modules')) { npm install }
        npm run build
    } finally { Pop-Location }
    Write-Ok 'frontend/dist built'
} else {
    Write-Step '2/4 Skipping frontend build'
}

# ---------------------------------------------------------------- ffmpeg
if (-not $SkipFfmpegDownload) {
    Write-Step 'Fetching bundled ffmpeg.exe'
    $ffmpegExe = Join-Path $TargetDir 'ffmpeg.exe'
    if (Test-Path $ffmpegExe) {
        Write-Ok "ffmpeg.exe already present: $ffmpegExe (use -SkipFfmpegDownload to reuse)"
    } else {
        New-Item -ItemType Directory -Force -Path $TargetDir | Out-Null
        $tmpRoot = Join-Path $env:TEMP "edge-agent-ffmpeg-$Version"
        $zipPath = Join-Path $tmpRoot 'ffmpeg.zip'
        New-Item -ItemType Directory -Force -Path $tmpRoot | Out-Null
        Write-Host "Downloading $FFmpegUrl" -ForegroundColor DarkGray
        Invoke-WebRequest -Uri $FFmpegUrl -OutFile $zipPath -UseBasicParsing
        if ($FFmpegHash) {
            $actual = (Get-FileHash -Algorithm SHA256 $zipPath).Hash
            if ($actual -ne $FFmpegHash) { throw "ffmpeg SHA256 mismatch: $actual" }
        }
        $expandRoot = Join-Path $tmpRoot 'expanded'
        if (Test-Path $expandRoot) { Remove-Item $expandRoot -Recurse -Force }
        Expand-Archive -Path $zipPath -DestinationPath $expandRoot -Force
        $srcExe = Get-ChildItem -Path $expandRoot -Recurse -Filter 'ffmpeg.exe' -File | Select-Object -First 1
        if (-not $srcExe) { throw 'ffmpeg.exe not found in downloaded archive' }
        Copy-Item $srcExe.FullName $ffmpegExe -Force
        Write-Ok ("ffmpeg.exe staged: " + (Split-Path $srcExe.FullName -Leaf))
        Remove-Item $tmpRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
} else {
    Write-Step 'Skipping ffmpeg download'
    $ffmpegExe = Join-Path $TargetDir 'ffmpeg.exe'
}
if (-not (Test-Path $ffmpegExe)) {
    throw "ffmpeg.exe missing at $ffmpegExe - required for RTSP snapshot. Re-run without -SkipFfmpegDownload."
}

# ---------------------------------------------------------------- binaries
Write-Step '3/4 Compiling Windows binaries'
Push-Location $ProjectRoot
try {
    cargo build --release --bin edge-agent --bin edge-agent-tray
} finally { Pop-Location }
$agentExe = Join-Path $TargetDir 'edge-agent.exe'
$trayExe  = Join-Path $TargetDir 'edge-agent-tray.exe'
foreach ($exe in @($agentExe, $trayExe)) {
    if (-not (Test-Path $exe)) { throw "Expected binary missing: $exe" }
    Write-Ok ("built " + (Split-Path $exe -Leaf))
}

New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

# ---------------------------------------------------------------- package
if ($ZipOnly) {
    Write-Step '4/4 Building ZIP package'
    $stage = Join-Path $OutDir "edge-agent-$Version-windows-x86_64"
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    Copy-Item $agentExe   $stage -Force
    Copy-Item $trayExe    $stage -Force
    Copy-Item $ffmpegExe  $stage -Force
    $zip = Join-Path $OutDir "edge-agent-$Version-windows-x86_64.zip"
    if (Test-Path $zip) { Remove-Item $zip -Force }
    Compress-Archive -Path (Join-Path $stage '*') -DestinationPath $zip
    Write-Ok "ZIP package: $zip"
} else {
    Write-Step '4/4 Building MSI installer'
    Push-Location $ProjectRoot
    try {
        cargo wix --nocapture
    } finally { Pop-Location }

    $msi = Get-ChildItem -Path (Join-Path $ProjectRoot 'target\wix') -Filter '*.msi' -File |
           Sort-Object LastWriteTime -Descending | Select-Object -First 1
    if (-not $msi) { throw 'cargo wix produced no .msi' }
    $final = Join-Path $OutDir "edge-agent-$Version-windows-x86_64.msi"
    Copy-Item $msi.FullName $final -Force
    Write-Ok "MSI installer: $final"
}

Write-Host "`nDone. Output directory: $OutDir" -ForegroundColor Cyan
