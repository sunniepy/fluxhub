#requires -Version 5.1
<#
FluxHub Windows acceptance driver (docs/p3-windows-acceptance.md).

ASCII only, on purpose: PowerShell 5.1 decodes a BOM-less file with the ANSI
code page, so non-ASCII comments/output turn into mojibake on a default zh-CN box.
(This is a recorded trap, not a style choice.)

Usage:
    powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1
    powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1 -SkipShell
    powershell -ExecutionPolicy Bypass -File windows-shell\verify.ps1 -SkipBundle

Output:
    Console table + verify-report.json next to the repo root.
    Exit code 0 = no FAIL (PASS and UNSUPPORTED are both acceptable);
              1 = at least one FAIL; 2 = environment too broken to continue.

Every step reports one of three states, and "could not check" is never "pass":
    PASS / FAIL / UNSUPPORTED / SKIPPED
#>
[CmdletBinding()]
param(
    [string]$RepoRoot = "",
    [switch]$SkipShell,
    [switch]$SkipBundle
)

$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrEmpty($RepoRoot)) {
    $RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
}
$RepoRoot = (Resolve-Path $RepoRoot).Path
$KernelDir = Join-Path $RepoRoot 'src-tauri'
$ShellDir = Join-Path $RepoRoot 'windows-shell'

$script:Results = New-Object System.Collections.ArrayList

function Add-Result {
    param([string]$Id, [string]$Name, [string]$State, [string]$Detail)
    [void]$script:Results.Add([pscustomobject]@{
        id     = $Id
        name   = $Name
        state  = $State
        detail = $Detail
    })
    $color = switch ($State) {
        'PASS'        { 'Green' }
        'FAIL'        { 'Red' }
        'UNSUPPORTED' { 'Yellow' }
        default       { 'DarkGray' }
    }
    Write-Host ("[{0,-11}] {1,-34} {2}" -f $State, $Name, $Detail) -ForegroundColor $color
}

function Invoke-Native {
    # Runs a command, captures stdout/stderr, never throws on non-zero exit.
    param([string]$Exe, [string[]]$Arguments, [string]$WorkingDirectory)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = ($Arguments | ForEach-Object { $_ }) -join ' '
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEnd()
    $err = $p.StandardError.ReadToEnd()
    $p.WaitForExit()
    return [pscustomobject]@{ code = $p.ExitCode; out = $out; err = $err }
}

function Get-LastLine {
    param([string]$Text)
    $lines = ($Text -split "`r?`n") | Where-Object { $_.Trim().Length -gt 0 }
    if ($lines.Count -eq 0) { return '' }
    return $lines[-1].Trim()
}

Write-Host ""
Write-Host "FluxHub Windows acceptance" -ForegroundColor Cyan
Write-Host ("repo: {0}" -f $RepoRoot)
Write-Host ("host: {0}" -f [System.Environment]::OSVersion.VersionString)
Write-Host ""

# $IsWindows only exists on PS 6+; $env:OS works on 5.1 too.
if ($env:OS -ne 'Windows_NT') {
    Write-Host "WARNING: this is not a Windows host." -ForegroundColor Yellow
    Write-Host "         Only syntax and control flow are being exercised here." -ForegroundColor Yellow
    Write-Host "         MSVC / WebView2 / window-geometry checks will FAIL by design -" -ForegroundColor Yellow
    Write-Host "         that is the expected result on Linux, not a script bug." -ForegroundColor Yellow
    Write-Host ""
}

# ---------------------------------------------------------------- 1. toolchain
try {
    $rustc = Invoke-Native 'rustc' @('--version') $RepoRoot
    $cargo = Invoke-Native 'cargo' @('--version') $RepoRoot
    if ($rustc.code -eq 0 -and $cargo.code -eq 0) {
        Add-Result 'toolchain' 'rustc / cargo' 'PASS' ("{0} / {1}" -f $rustc.out.Trim(), $cargo.out.Trim())
    }
    else {
        Add-Result 'toolchain' 'rustc / cargo' 'FAIL' 'rustc or cargo not runnable from PATH'
    }
}
catch {
    Add-Result 'toolchain' 'rustc / cargo' 'FAIL' ("cannot spawn rustc/cargo: {0}" -f $_.Exception.Message)
}

$installed = $null
try {
    $installed = Invoke-Native 'rustup' @('target', 'list', '--installed') $RepoRoot
}
catch {
    $installed = $null
}
# Both Windows ABIs are buildable: MSVC (official Tauri path) and GNU/MinGW-w64
# (verified fallback on machines where the VS installer is blocked). Accept either
# installed target, but never accept "neither".
if ($installed -and $installed.out -match 'x86_64-pc-windows-msvc') {
    Add-Result 'target' 'windows target installed' 'PASS' 'x86_64-pc-windows-msvc'
}
elseif ($installed -and $installed.out -match 'x86_64-pc-windows-gnu') {
    Add-Result 'target' 'windows target installed' 'PASS' 'x86_64-pc-windows-gnu'
}
else {
    Add-Result 'target' 'windows target installed' 'FAIL' 'rustup target add x86_64-pc-windows-msvc or x86_64-pc-windows-gnu'
}

# MSVC linker: link.exe is normally NOT on PATH; ask vswhere instead.
# NOTE: ${env:ProgramFiles(x86)} is null off Windows, and Join-Path throws on a
# null parent - that aborted the whole run the first time this was smoke-tested
# on Linux. Read it as a plain variable and check for empty first.
$vswhere = $null
$pf86 = [System.Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
if (-not [string]::IsNullOrEmpty($pf86)) {
    $vswhere = Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe'
}
$msvcOk = $false
if ($vswhere -and (Test-Path $vswhere)) {
    $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
    if ($vsPath) {
        $msvcOk = $true
        Add-Result 'msvc' 'Windows linker toolchain' 'PASS' ("MSVC: " + $vsPath.Trim())
    }
}
if (-not $msvcOk) {
    # GNU fallback: MinGW-w64 gcc.exe acts as both compiler driver and linker for
    # the Rust x86_64-pc-windows-gnu target. Verify it is really callable.
    $gcc = Get-Command 'gcc.exe' -ErrorAction SilentlyContinue
    if ($gcc) {
        Add-Result 'msvc' 'Windows linker toolchain' 'PASS' ("GNU/MinGW-w64: " + $gcc.Source)
    }
    elseif ($vswhere -and (Test-Path $vswhere)) {
        Add-Result 'msvc' 'Windows linker toolchain' 'FAIL' 'VS installed but "Desktop development with C++" workload missing'
    }
    else {
        Add-Result 'msvc' 'Windows linker toolchain' 'FAIL' 'no VS C++ tools and no gcc.exe on PATH'
    }
}

# WebView2 runtime (present by default on Win10 1803+; trimmed images may lack it).
$wv2Keys = @(
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
    'HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
)
$wv2 = $null
foreach ($k in $wv2Keys) {
    if (Test-Path $k) {
        $wv2 = (Get-ItemProperty $k -ErrorAction SilentlyContinue).pv
        if ($wv2) { break }
    }
}
if ($wv2) {
    Add-Result 'webview2' 'WebView2 runtime' 'PASS' ("pv={0}" -f $wv2)
}
else {
    Add-Result 'webview2' 'WebView2 runtime' 'FAIL' 'install Evergreen WebView2 Runtime'
}

# ------------------------------------------------------- 2. kernel + selftest
$selftestJson = $null
$build = Invoke-Native 'cargo' @('build', '--release', '--no-default-features', '--bin', 'fluxhub_selftest') $KernelDir
if ($build.code -eq 0) {
    Add-Result 'kernel-build' 'kernel builds without platform feature' 'PASS' 'fluxhub_selftest built'

    # The binary lands in the workspace target dir when built from src-tauri, but a
    # lone `cargo build` inside src-tauri can also use src-tauri\target. And the
    # ".exe" suffix only exists on Windows - hardcoding it broke the first Linux
    # smoke test. Try both names in both locations; forward slashes work on both
    # platforms (Windows accepts them).
    $candidates = @()
    foreach ($name in @('fluxhub_selftest.exe', 'fluxhub_selftest')) {
        $candidates += (Join-Path $RepoRoot "target/release/$name")
        $candidates += (Join-Path $KernelDir "target/release/$name")
    }
    $exe = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
    if (-not $exe) {
        Add-Result 'selftest-run' 'selftest exits 0 with JSON' 'FAIL' ('binary not found, looked in: ' + ($candidates -join '; '))
    }
    else {
        $st = Invoke-Native $exe @() $RepoRoot
        if ($st.code -eq 0) {
            try {
                $selftestJson = $st.out | ConvertFrom-Json
                Add-Result 'selftest-run' 'selftest exits 0 with JSON' 'PASS' ("version {0}" -f $selftestJson.version)
            }
            catch {
                Add-Result 'selftest-run' 'selftest exits 0 with JSON' 'FAIL' 'stdout is not valid JSON'
            }
        }
        else {
            Add-Result 'selftest-run' 'selftest exits 0 with JSON' 'FAIL' ("exit {0}: {1}" -f $st.code, (Get-LastLine $st.err))
        }
    }
}
else {
    Add-Result 'kernel-build' 'kernel builds without platform feature' 'FAIL' (Get-LastLine $build.err)
}

if ($selftestJson) {
    # Matrix items 3 / 4: platform and renderer must be exactly the Windows values.
    if ($selftestJson.platform -eq 'windows-tauri') {
        Add-Result 'platform' 'host_info.platform' 'PASS' 'windows-tauri'
    }
    else {
        Add-Result 'platform' 'host_info.platform' 'FAIL' ("got {0}, want windows-tauri" -f $selftestJson.platform)
    }
    if ($selftestJson.renderer -eq 'WebView2') {
        Add-Result 'renderer' 'host_info.renderer' 'PASS' 'WebView2'
    }
    else {
        Add-Result 'renderer' 'host_info.renderer' 'FAIL' ("got {0}, want WebView2" -f $selftestJson.renderer)
    }

    # Item 5: same plugin set as Linux.
    $count = $selftestJson.plugin_scan_all.count
    if ($count -ge 1 -and $selftestJson.plugin_scan_all.ok) {
        Add-Result 'plugins' 'plugin_scan_all' 'PASS' ("{0} plugins" -f $count)
    }
    else {
        Add-Result 'plugins' 'plugin_scan_all' 'FAIL' 'scan failed or returned nothing'
    }

    # Item 6: unknown command text is the shared wording.
    if ($selftestJson.unknown_command.error -eq 'unknown command: no_such_cmd') {
        Add-Result 'unknown-cmd' 'unknown command semantics' 'PASS' $selftestJson.unknown_command.error
    }
    else {
        Add-Result 'unknown-cmd' 'unknown command semantics' 'FAIL' ("got {0}" -f $selftestJson.unknown_command.error)
    }

    # Item 7: hit regions keep the same four keys.
    $keys = ($selftestJson.hit_regions.keys -join ',')
    if ($keys -eq 'accepted,applied,input_capture,ok') {
        Add-Result 'hit-regions' 'set_hit_regions shape' 'PASS' $keys
    }
    else {
        Add-Result 'hit-regions' 'set_hit_regions shape' 'FAIL' ("got {0}" -f $keys)
    }

    # Item 11: play_open must fail loudly, never pretend to succeed.
    if ($selftestJson.play_open.ok -eq $false) {
        Add-Result 'play-open' 'play_open is honest' 'PASS' $selftestJson.play_open.error
    }
    else {
        Add-Result 'play-open' 'play_open is honest' 'FAIL' 'reported ok=true without a player'
    }

    # Item 10: crash reporting is unix-only by design. Report it as such.
    if ($selftestJson.capabilities.crash_report -eq $false) {
        Add-Result 'crash-report' 'crash reporting' 'UNSUPPORTED' 'not implemented on Windows (by design)'
    }
    else {
        Add-Result 'crash-report' 'crash reporting' 'PASS' 'reported as available'
    }
}

# --------------------------------------------------------------- 3. shell build
$shellExe = Join-Path $ShellDir 'target/release/fluxhub.exe'
if ($SkipShell) {
    Add-Result 'shell-build' 'Tauri shell builds' 'SKIPPED' '-SkipShell'
}
else {
    $shell = Invoke-Native 'cargo' @('build', '--release') $ShellDir
    if ($shell.code -eq 0 -and (Test-Path $shellExe)) {
        Add-Result 'shell-build' 'Tauri shell builds' 'PASS' $shellExe
    }
    else {
        Add-Result 'shell-build' 'Tauri shell builds' 'FAIL' (Get-LastLine $shell.err)
    }
}

# ------------------------------------------- 4. window geometry and clean exit
if ((Test-Path $shellExe) -and -not $SkipShell) {
    Add-Type @"
using System;
using System.Runtime.InteropServices;
public class FhWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT r);
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr context);
}
"@
    # This PowerShell process is DPI-unaware by default, so GetClientRect on a
    # per-monitor-aware Tauri window returns virtualized (logical) pixels.
    # Declare PerMonitorV2 before measuring, otherwise a correct 1400x875 window
    # is misreported as 1120x700 and the geometry check fails for the wrong side.
    [void][FhWin32]::SetProcessDpiAwarenessContext([IntPtr](-4))
    $proc = Start-Process -FilePath $shellExe -PassThru
    $deadline = (Get-Date).AddSeconds(25)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Milliseconds 200
        $proc.Refresh()
        if ($proc.HasExited) { break }
        # R63: tao 的隐藏消息泵窗口（Tao Thread Event Target）也是可见顶层窗口，
        # 只判 MainWindowHandle 非零会在主窗显示前提前退出循环并把 WM_CLOSE 发给错误窗口。
        # 主窗按 visible:false 创建、RunEvent::Ready 后再显示，这里等标题为 FluxHub 的主窗。
        if ($proc.MainWindowHandle -ne [IntPtr]::Zero -and $proc.MainWindowTitle -eq 'FluxHub') { break }
    }
    $proc.Refresh()

    if ($proc.HasExited) {
        Add-Result 'window' 'window appears' 'FAIL' ("process exited early, code {0}" -f $proc.ExitCode)
    }
    elseif ($proc.MainWindowHandle -eq [IntPtr]::Zero) {
        Add-Result 'window' 'window appears' 'FAIL' 'no main window within 25s'
        try { $proc.Kill() } catch { }
    }
    else {
        Add-Result 'window' 'window appears' 'PASS' 'main window mapped'
        $rect = New-Object 'FhWin32+RECT'
        [void][FhWin32]::GetClientRect($proc.MainWindowHandle, [ref]$rect)
        $w = $rect.Right - $rect.Left
        $h = $rect.Bottom - $rect.Top
        $dpi = 96
        try { $dpi = [FhWin32]::GetDpiForWindow($proc.MainWindowHandle) } catch { }
        if ($dpi -le 0) { $dpi = 96 }
        $scale = $dpi / 96.0
        $wantW = [int](1120 * $scale)
        $wantH = [int](700 * $scale)
        # Allow a few px for frame/rounding; a wrong DPI handling shows up as a
        # factor-of-2 miss, not as 4 pixels.
        if ([Math]::Abs($w - $wantW) -le 8 -and [Math]::Abs($h - $wantH) -le 8) {
            Add-Result 'geometry' 'client area 1120x700 (logical)' 'PASS' ("{0}x{1}px at dpi {2}" -f $w, $h, $dpi)
        }
        else {
            Add-Result 'geometry' 'client area 1120x700 (logical)' 'FAIL' ("{0}x{1}px at dpi {2}, want ~{3}x{4}" -f $w, $h, $dpi, $wantW, $wantH)
        }

        [void]$proc.CloseMainWindow()
        if ($proc.WaitForExit(5000)) {
            Add-Result 'exit' 'closes within 5s' 'PASS' ("exit code {0}" -f $proc.ExitCode)
        }
        else {
            Add-Result 'exit' 'closes within 5s' 'FAIL' 'still running after WM_CLOSE, killed'
            try { $proc.Kill() } catch { }
        }
    }
}
else {
    Add-Result 'window' 'window appears' 'SKIPPED' 'shell binary not built'
    Add-Result 'geometry' 'client area 1120x700 (logical)' 'SKIPPED' 'shell binary not built'
    Add-Result 'exit' 'closes within 5s' 'SKIPPED' 'shell binary not built'
}

# -------------------------------------------------------------- 5. installer
if ($SkipBundle) {
    Add-Result 'bundle' 'msi/nsis bundle' 'SKIPPED' '-SkipBundle'
}
else {
    # Prefer cargo-tauri; fall back to the repo-local npm CLI (`npm i -D @tauri-apps/cli`)
    # so a checkout can build installers without a global `cargo install tauri-cli`.
    $tauri = Invoke-Native 'cargo' @('tauri', '--version') $ShellDir
    $useNpx = $false
    if ($tauri.code -ne 0) {
        $tauri = Invoke-Native 'cmd.exe' @('/c', 'npx', '--no-install', 'tauri', '--version') $RepoRoot
        $useNpx = $true
    }
    if ($tauri.code -ne 0) {
        Add-Result 'bundle' 'msi/nsis bundle' 'SKIPPED' 'tauri CLI not found (npm i -D @tauri-apps/cli, or cargo install tauri-cli)'
    }
    else {
        # MSI only: WiX is cached locally after the first run; the NSIS toolchain is
        # fetched from GitHub at bundle time and may be unreachable on some networks.
        if ($useNpx) {
            $bundle = Invoke-Native 'cmd.exe' @('/c', 'npx', '--no-install', 'tauri', 'build', '--bundles', 'msi') $ShellDir
        }
        else {
            $bundle = Invoke-Native 'cargo' @('tauri', 'build', '--bundles', 'msi') $ShellDir
        }
        $msi = @(Get-ChildItem (Join-Path $ShellDir 'target\release\bundle\msi') -Filter '*.msi' -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending)
        if ($bundle.code -eq 0 -and $msi.Count -gt 0) {
            $mb = [math]::Round($msi[0].Length / 1MB, 1)
            Add-Result 'bundle' 'msi/nsis bundle' 'PASS' ("{0} ({1} MiB); NSIS target needs a GitHub download at build time" -f $msi[0].Name, $mb)
        }
        else {
            Add-Result 'bundle' 'msi/nsis bundle' 'FAIL' (Get-LastLine $bundle.err)
        }
    }
}

# ------------------------------------------------------------------- 6. report
# Two files on purpose:
#   verify-report.json    - full run, for a human / artifact
#   verify-selftest.json  - the selftest payload only, so the Linux side can run
#                           `python3 scripts/selftest_diff.py linux.json verify-selftest.json`
# Written as UTF-8 WITHOUT BOM: PS 5.1's `Set-Content -Encoding UTF8` emits a BOM,
# and Python's json.load then fails on the leading \ufeff.
function Write-Utf8NoBom {
    param([string]$Path, [string]$Text)
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Text, $enc)
}

$reportPath = Join-Path $RepoRoot 'verify-report.json'
$payload = [pscustomobject]@{
    generated_at = (Get-Date).ToString('o')
    host         = [pscustomobject]@{
        os      = [System.Environment]::OSVersion.VersionString
        arch    = $env:PROCESSOR_ARCHITECTURE
        machine = $env:COMPUTERNAME
        psver   = $PSVersionTable.PSVersion.ToString()
    }
    selftest     = $selftestJson
    results      = $script:Results
}
Write-Utf8NoBom -Path $reportPath -Text ($payload | ConvertTo-Json -Depth 8)

if ($selftestJson) {
    $stPath = Join-Path $RepoRoot 'verify-selftest.json'
    Write-Utf8NoBom -Path $stPath -Text ($selftestJson | ConvertTo-Json -Depth 8)
    Write-Host ("selftest: {0}" -f $stPath)
}

$fail = @($script:Results | Where-Object { $_.state -eq 'FAIL' })
$skipped = @($script:Results | Where-Object { $_.state -eq 'SKIPPED' })
Write-Host ""
Write-Host ("report: {0}" -f $reportPath)
Write-Host ("{0} pass / {1} fail / {2} unsupported / {3} skipped" -f `
    @($script:Results | Where-Object { $_.state -eq 'PASS' }).Count, `
    $fail.Count, `
    @($script:Results | Where-Object { $_.state -eq 'UNSUPPORTED' }).Count, `
    $skipped.Count)
if ($fail.Count -gt 0) {
    Write-Host "FAILED" -ForegroundColor Red
    foreach ($f in $fail) { Write-Host ("  - {0}: {1}" -f $f.name, $f.detail) -ForegroundColor Red }
    exit 1
}
Write-Host "OK" -ForegroundColor Green
exit 0
