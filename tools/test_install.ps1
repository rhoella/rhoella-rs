# Hermetic smoke test for install.ps1 (rhoella/rhoella-rs).
#
# Runs under PowerShell 5.1 and 7 (pwsh; on a Linux/macOS runner the
# functional cases pass an explicit -Target). It parses install.ps1, then
# exercises against a local fake release layout (RHOELLA_RELEASE_BASE):
#   - the download -> sha256 verification -> extract -> install path;
#   - the tampered-archive failure (checksum mismatch, nothing installed);
#   - -DryRun (prints the plan, creates nothing, fetches nothing);
#   - the unsupported-OS error when run on a non-Windows host without -Target.
# No network, no Rust build.

$ErrorActionPreference = 'Stop'

$root = Split-Path -Parent $PSScriptRoot
$installer = Join-Path $root 'install.ps1'
$passed = 0
$failed = 0
function Ok([string]$Message) {
    $script:passed++
    Write-Host "ok: $Message"
}
function Bad([string]$Message) {
    $script:failed++
    Write-Host "FAIL: $Message"
}

# --- 1. syntax --------------------------------------------------------------

$tokens = $null
$errors = $null
[void][System.Management.Automation.Language.Parser]::ParseFile($installer, [ref]$tokens, [ref]$errors)
if ($errors.Count -eq 0) {
    Ok 'install.ps1 parses'
} else {
    Bad ('install.ps1 parse errors: ' + (($errors | ForEach-Object { $_.Message }) -join '; '))
}

$pwsh = (Get-Process -Id $PID).Path
$work = Join-Path ([IO.Path]::GetTempPath()) ('rhoella-install-test-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work -Force | Out-Null

function Invoke-Installer {
    param([string[]]$Arguments, [string]$ReleaseBase)
    $log = Join-Path $work ('out-' + [Guid]::NewGuid().ToString('N') + '.txt')
    $saved = $env:RHOELLA_RELEASE_BASE
    try {
        $env:RHOELLA_RELEASE_BASE = $ReleaseBase
        $env:RHOELLA_VERSION = $null
        $env:RHOELLA_INSTALL_DIR = $null
        $env:RHOELLA_TARGET = $null
        & $pwsh -NoProfile -File $installer @Arguments *> $log
        $code = $LASTEXITCODE
    } finally {
        $env:RHOELLA_RELEASE_BASE = $saved
    }
    return @{ Code = $code; Output = (Get-Content -LiteralPath $log -Raw -ErrorAction SilentlyContinue) }
}

try {
    $ver = '0.0.0-test'
    $target = 'x86_64-pc-windows-msvc'
    $name = "rhoella-$ver-$target"
    $mk = Join-Path $work 'mk'
    $dir = Join-Path $mk $name
    $rel = Join-Path $work "release/v$ver"
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    New-Item -ItemType Directory -Path $rel -Force | Out-Null
    foreach ($b in @('rhoella.exe', 'rhoella-lsp.exe', 'rhoella-mcp.exe')) {
        Set-Content -LiteralPath (Join-Path $dir $b) -Value "fake $b"
    }
    Set-Content -LiteralPath (Join-Path $dir 'README.md') -Value 'readme'
    & tar -czf (Join-Path $rel "$name.tar.gz") -C $mk $name
    if ($LASTEXITCODE -ne 0) { Bad 'could not build the fake release archive' }
    $hash = (Get-FileHash -Algorithm SHA256 -Path (Join-Path $rel "$name.tar.gz")).Hash.ToLowerInvariant()
    Set-Content -LiteralPath (Join-Path $rel "$name.tar.gz.sha256") -Value "$hash  $name.tar.gz"
    $releaseRoot = Join-Path $work 'release'

    # --- 2. install ---------------------------------------------------------
    $bin = Join-Path $work 'bin'
    $r = Invoke-Installer -Arguments @('-Version', $ver, '-InstallDir', $bin, '-Target', $target) -ReleaseBase $releaseRoot
    if ($r.Code -eq 0 -and (Test-Path -LiteralPath (Join-Path $bin 'rhoella.exe')) -and
        (Test-Path -LiteralPath (Join-Path $bin 'rhoella-lsp.exe')) -and
        (Test-Path -LiteralPath (Join-Path $bin 'rhoella-mcp.exe'))) {
        Ok 'install.ps1 installs the three binaries from a verified archive'
    } else {
        Bad "install.ps1 install failed (exit $($r.Code)): $($r.Output)"
    }

    # --- 3. tampered archive ------------------------------------------------
    $tamper = Join-Path $work "tamper/v$ver"
    New-Item -ItemType Directory -Path $tamper -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $rel "$name.tar.gz") -Destination (Join-Path $tamper "$name.tar.gz")
    Copy-Item -LiteralPath (Join-Path $rel "$name.tar.gz.sha256") -Destination (Join-Path $tamper "$name.tar.gz.sha256")
    Add-Content -LiteralPath (Join-Path $tamper "$name.tar.gz") -Value 'tampered'
    $binTamper = Join-Path $work 'bin-tamper'
    $r = Invoke-Installer -Arguments @('-Version', $ver, '-InstallDir', $binTamper, '-Target', $target) -ReleaseBase (Join-Path $work 'tamper')
    if ($r.Code -ne 0 -and $r.Output -match 'checksum mismatch' -and -not (Test-Path -LiteralPath (Join-Path $binTamper 'rhoella.exe'))) {
        Ok 'install.ps1 rejects a tampered archive'
    } else {
        Bad "tampered archive: exit $($r.Code), output: $($r.Output)"
    }

    # --- 4. -DryRun ---------------------------------------------------------
    $binDry = Join-Path $work 'bin-dry'
    $r = Invoke-Installer -Arguments @('-Version', '9.9.9', '-InstallDir', $binDry, '-Target', $target, '-DryRun') -ReleaseBase 'http://127.0.0.1:1/releases'
    if ($r.Code -eq 0 -and $r.Output -match "rhoella-9\.9\.9-$([Regex]::Escape($target))\.tar\.gz" -and $r.Output -match 'would install' -and -not (Test-Path -LiteralPath $binDry)) {
        Ok 'install.ps1 -DryRun prints the plan without downloading'
    } else {
        Bad "-DryRun: exit $($r.Code), output: $($r.Output)"
    }

    # --- 5. unsupported OS (non-Windows host, no -Target) -------------------
    $isWindowsHost = ($env:OS -eq 'Windows_NT')
    if (-not $isWindowsHost) {
        $r = Invoke-Installer -Arguments @('-Version', $ver, '-InstallDir', (Join-Path $work 'bin-unsupported')) -ReleaseBase $releaseRoot
        if ($r.Code -eq 2 -and $r.Output -match 'unsupported operating system') {
            Ok 'install.ps1 refuses a non-Windows host without -Target'
        } else {
            Bad "unsupported OS: exit $($r.Code), output: $($r.Output)"
        }
    }
} finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}

Write-Host "install.ps1 tests: $passed passed, $failed failed"
if ($failed -gt 0) { exit 1 }
exit 0
