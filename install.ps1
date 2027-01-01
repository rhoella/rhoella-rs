<#
.SYNOPSIS
Installs the rhoella CLI (rhoella, rhoella-lsp, rhoella-mcp) on Windows.

.DESCRIPTION
rhoella CLI installer for Windows x64 and arm64 (rhoella/rhoella-rs).

Downloads the release archive for this architecture
(rhoella-<version>-<target>.tar.gz), verifies its published .sha256 and
installs rhoella.exe, rhoella-lsp.exe and rhoella-mcp.exe into an install
directory (default %LOCALAPPDATA%\Programs\rhoella). On Linux and macOS
use install.sh.

    irm https://raw.githubusercontent.com/rhoella/rhoella-rs/main/install.ps1 | iex

Environment: RHOELLA_VERSION, RHOELLA_INSTALL_DIR, RHOELLA_TARGET,
RHOELLA_RELEASE_BASE (default
https://github.com/rhoella/rhoella-rs/releases/download; a local directory
path or file:// URL is accepted).

.PARAMETER Version
Release version to install (default: latest; "v0.3.82" is accepted).

.PARAMETER InstallDir
Install directory (default: %LOCALAPPDATA%\Programs\rhoella).

.PARAMETER Target
Release target override (default: detected from the OS architecture).

.PARAMETER DryRun
Print what would be downloaded and installed, then exit.
#>
#Requires -Version 5.1
[CmdletBinding()]
param(
    [string]$Version = $env:RHOELLA_VERSION,
    [string]$InstallDir = $env:RHOELLA_INSTALL_DIR,
    [string]$Target = $env:RHOELLA_TARGET,
    [switch]$DryRun
)

$ErrorActionPreference = 'Stop'

function Fail([string]$Message, [int]$Code = 1) {
    Write-Error -Message "rhoella: $Message" -ErrorAction Continue
    exit $Code
}

# Windows PowerShell 5.1 (.NET Framework) may default to TLS 1.0.
try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch { }

$ReleaseBase = $env:RHOELLA_RELEASE_BASE
if ([string]::IsNullOrEmpty($ReleaseBase)) {
    $ReleaseBase = 'https://github.com/rhoella/rhoella-rs/releases/download'
}

# --- 1. resolve the version -----------------------------------------------

if ([string]::IsNullOrEmpty($Version) -or $Version -eq 'latest' -or $Version -eq 'main') {
    $finalUri = $null
    try {
        $resp = Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/rhoella/rhoella-rs/releases/latest'
        $base = $resp.BaseResponse
        if ($base.PSObject.Properties['ResponseUri'] -and $base.ResponseUri) {
            $finalUri = $base.ResponseUri.AbsoluteUri
        } elseif ($base.PSObject.Properties['RequestMessage'] -and $base.RequestMessage) {
            $finalUri = $base.RequestMessage.RequestUri.AbsoluteUri
        }
    } catch {
        Fail "could not resolve the latest rhoella release ($($_.Exception.Message)); pass -Version or set RHOELLA_VERSION" 1
    }
    if ($finalUri) {
        $Version = ($finalUri -split '/tag/')[-1]
    }
}
if ($Version) { $Version = $Version -replace '^v', '' }
if ([string]::IsNullOrEmpty($Version) -or $Version -notmatch '^\d+\.\d+\.\d+') {
    Fail "could not resolve the rhoella release version (pass -Version or set RHOELLA_VERSION)" 1
}

# --- 2. detect the release target -----------------------------------------

if ([string]::IsNullOrEmpty($Target)) {
    $onWindows = ($env:OS -eq 'Windows_NT')
    if (-not $onWindows) {
        try {
            $onWindows = [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform([System.Runtime.InteropServices.OSPlatform]::Windows)
        } catch { }
    }
    if (-not $onWindows) {
        Fail 'unsupported operating system: install.ps1 installs the rhoella CLI on Windows (on Linux and macOS use install.sh)' 2
    }
    $arch = $null
    try {
        $arch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()
    } catch { }
    if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    switch -Regex ("$arch") {
        '^X64$|^AMD64$' { $Target = 'x86_64-pc-windows-msvc' }
        '^Arm64$|^ARM64$' { $Target = 'aarch64-pc-windows-msvc' }
        default { Fail "unsupported Windows architecture: $arch" 2 }
    }
}

# --- 3. resolve the install directory -------------------------------------

if ([string]::IsNullOrEmpty($InstallDir)) {
    if ($env:LOCALAPPDATA) {
        $InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\rhoella'
    } elseif ($env:HOME) {
        $InstallDir = Join-Path $env:HOME '.local\bin'
    } else {
        Fail 'cannot choose an install directory (pass -InstallDir or set RHOELLA_INSTALL_DIR)' 2
    }
}

# --- 4. plan ----------------------------------------------------------------

$isLocal = $false
$localBase = $ReleaseBase
if ($ReleaseBase -match '^file://') {
    $isLocal = $true
    $localBase = $ReleaseBase.Substring(7)
} elseif ($ReleaseBase -notmatch '^[A-Za-z][A-Za-z0-9+.-]*://') {
    $isLocal = $true
}
$archiveName = "rhoella-$Version-$Target.tar.gz"
if ($isLocal) {
    $archiveUrl = Join-Path (Join-Path $localBase "v$Version") $archiveName
} else {
    $archiveUrl = "$ReleaseBase/v$Version/$archiveName"
}
$shaUrl = "$archiveUrl.sha256"

if ($DryRun) {
    Write-Host "rhoella: version $Version, target $Target"
    Write-Host "rhoella: would download $archiveUrl"
    Write-Host "rhoella: would verify $shaUrl"
    Write-Host "rhoella: would install rhoella, rhoella-lsp, rhoella-mcp into $InstallDir"
    exit 0
}

# --- 5. tool checks ---------------------------------------------------------

if (-not $isLocal -and -not (Get-Command Invoke-WebRequest -ErrorAction SilentlyContinue)) {
    Fail 'Invoke-WebRequest is required to download the release archive' 1
}
if (-not (Get-Command tar -ErrorAction SilentlyContinue)) {
    Fail 'tar is required (Windows 10 1803 or later ships tar.exe)' 1
}

# --- 6. download, verify, unpack -------------------------------------------

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('rhoella-install-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null

function Get-ReleaseFile([string]$Source, [string]$Destination) {
    if ($isLocal) {
        Copy-Item -LiteralPath $Source -Destination $Destination -Force
    } else {
        Invoke-WebRequest -UseBasicParsing -Uri $Source -OutFile $Destination
    }
}

try {
    $archive = Join-Path $tmp $archiveName
    Write-Host "rhoella: downloading $archiveUrl"
    try {
        Get-ReleaseFile $archiveUrl $archive
        Get-ReleaseFile $shaUrl ($archive + '.sha256')
    } catch {
        Fail "download failed: $($_.Exception.Message)" 1
    }

    $want = ((Get-Content -LiteralPath ($archive + '.sha256') -TotalCount 1) -split '\s+')[0].ToLowerInvariant()
    if ($want.Length -ne 64) {
        Fail "malformed sha256 file for $archiveName" 1
    }
    $got = (Get-FileHash -Algorithm SHA256 -Path $archive).Hash.ToLowerInvariant()
    if ($want -ne $got) {
        Fail "checksum mismatch for $archiveName (expected $want, got $got)" 1
    }

    & tar -xzf $archive -C $tmp
    if ($LASTEXITCODE -ne 0) {
        Fail "could not extract $archiveName" 1
    }
    $srcDir = Join-Path $tmp "rhoella-$Version-$Target"
    $bins = @('rhoella.exe', 'rhoella-lsp.exe', 'rhoella-mcp.exe')
    foreach ($b in $bins) {
        if (-not (Test-Path -LiteralPath (Join-Path $srcDir $b))) {
            Fail "the $archiveName archive did not contain $b" 1
        }
    }

    New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
    foreach ($b in $bins) {
        $from = Join-Path $srcDir $b
        $to = Join-Path $InstallDir $b
        $stage = Join-Path $InstallDir (".$b.tmp." + $PID)
        Copy-Item -LiteralPath $from -Destination $stage -Force
        Move-Item -LiteralPath $stage -Destination $to -Force
    }

    Write-Host "rhoella: installed rhoella, rhoella-lsp and rhoella-mcp into $InstallDir"
    foreach ($spec in @(@('rhoella.exe', 'version'), @('rhoella-lsp.exe', '--version'), @('rhoella-mcp.exe', '--version'))) {
        $exe = Join-Path $InstallDir $spec[0]
        try {
            & $exe $spec[1]
        } catch {
            Write-Warning "rhoella: could not run $($spec[0]): $($_.Exception.Message)"
        }
    }

    $sep = [string][IO.Path]::PathSeparator
    $onPath = @(($env:PATH -split ([Regex]::Escape($sep))) | Where-Object { $_.TrimEnd('\', '/') -ieq $InstallDir.TrimEnd('\', '/') })
    if ($onPath.Count -eq 0) {
        Write-Host "rhoella: note: $InstallDir is not on your PATH — add it, e.g.: setx PATH `"%PATH%;$InstallDir`""
    }
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
