#requires -Version 5.1
<#
FluxHub Windows release driver.

One command per change:
    version bump -> sync every manifest -> rebuild frontend bundle ->
    build MSI -> uninstall previous FluxHub -> install new MSI ->
    verify installed version, desktop shortcut, start menu shortcuts.

Usage:
    powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1
    powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Bump minor
    powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Version 0.7.0
    powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -Bump none
    powershell -ExecutionPolicy Bypass -File windows-shell\release.ps1 -SkipInstall

Default is -Bump patch: every run produces a strictly newer MSI, so an old
build can never stay installed next to (or instead of) the new one.

ASCII only, on purpose: PowerShell 5.1 decodes a BOM-less file with the ANSI
code page, so non-ASCII text turns into mojibake on a default zh-CN box.

Exit code 0 = all checks passed; 1 = at least one check failed.
#>
[CmdletBinding()]
param(
    [ValidateSet('patch', 'minor', 'major', 'none')]
    [string]$Bump = 'patch',
    [string]$Version = '',
    [switch]$SkipInstall
)

$ErrorActionPreference = 'Stop'

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$ShellDir = $PSScriptRoot
$ConfPath = Join-Path $ShellDir 'tauri.conf.json'
$ReportPath = Join-Path $RepoRoot 'release-report.json'
$Utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$script:Checks = New-Object System.Collections.ArrayList
$script:Failed = 0

function Add-Check {
    param([string]$Id, [string]$Name, [bool]$Ok, [string]$Detail)
    [void]$script:Checks.Add([pscustomobject]@{
        id     = $Id
        name   = $Name
        passed = $Ok
        detail = $Detail
    })
    if (-not $Ok) { $script:Failed++ }
    $state = if ($Ok) { 'PASS' } else { 'FAIL' }
    $color = if ($Ok) { 'Green' } else { 'Red' }
    Write-Host ("[{0}] {1,-28} {2}" -f $state, $Name, $Detail) -ForegroundColor $color
}

function Invoke-Logged {
    # Runs a process, drains stdout/stderr asynchronously (no pipe deadlock),
    # optionally writes the combined output to a log file.
    param([string]$Exe, [string]$Arguments, [string]$WorkingDirectory, [string]$LogPath = '')
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = $Arguments
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $outTask = $p.StandardOutput.ReadToEndAsync()
    $errTask = $p.StandardError.ReadToEndAsync()
    $p.WaitForExit()
    $text = $outTask.Result + $errTask.Result
    if ($LogPath) { [IO.File]::WriteAllText($LogPath, $text, $Utf8NoBom) }
    return [pscustomobject]@{ code = $p.ExitCode; text = $text }
}

function Show-Tail {
    param([string]$Text, [int]$Lines = 20)
    $all = ($Text -split "`r?`n") | Where-Object { $_.Trim().Length -gt 0 }
    if ($all.Count -gt $Lines) { $all = $all[($all.Count - $Lines)..($all.Count - 1)] }
    foreach ($line in $all) { Write-Host ("    | " + $line) -ForegroundColor DarkGray }
}

# --------------------------------------------------------------- version

function Read-CurrentVersion {
    $versionPath = Join-Path $RepoRoot 'VERSION'
    if (-not (Test-Path $versionPath)) { throw "version source not found: $versionPath" }
    $v = ([IO.File]::ReadAllText($versionPath)).Trim()
    if ($v -match '^[0-9]+\.[0-9]+\.[0-9]+$') { return $v }
    throw "invalid version in $versionPath : '$v'"
}

function Get-NextVersion {
    param([string]$Current, [string]$Kind)
    $p = $Current.Split('.') | ForEach-Object { [int]$_ }
    switch ($Kind) {
        'major' { return ("{0}.0.0" -f ($p[0] + 1)) }
        'minor' { return ("{0}.{1}.0" -f $p[0], ($p[1] + 1)) }
        'patch' { return ("{0}.{1}.{2}" -f $p[0], $p[1], ($p[2] + 1)) }
        default { return $Current }
    }
}

function Sync-Version {
    param([string]$OldVersion, [string]$NewVersion)
    # VERSION is the single source of truth; every derived manifest is stamped by
    # scripts\sync-version.mjs (never hand-edited here, so release and local builds
    # cannot drift).
    $versionPath = Join-Path $RepoRoot 'VERSION'
    $disk = ([IO.File]::ReadAllText($versionPath)).Trim()
    if ($disk -ne $NewVersion) {
        [IO.File]::WriteAllText($versionPath, ($NewVersion + "`n"), $Utf8NoBom)
        Write-Host ("version: {0} -> {1} (VERSION)" -f $OldVersion, $NewVersion) -ForegroundColor Cyan
    }
    else {
        Write-Host ("version unchanged: {0}" -f $NewVersion) -ForegroundColor DarkGray
    }

    $syncLog = Join-Path $ShellDir 'target\release\sync-version.log'
    New-Item -ItemType Directory -Force -Path (Split-Path $syncLog -Parent) | Out-Null
    $sv = Invoke-Logged 'cmd.exe' '/c node scripts\sync-version.mjs' $RepoRoot $syncLog
    if ($sv.code -ne 0) {
        Show-Tail $sv.text 20
        throw 'version sync failed (scripts\sync-version.mjs)'
    }
    $summary = @(($sv.text -split "`r?`n") | Where-Object { $_.Trim().Length -gt 0 }) | Select-Object -Last 1
    if ($summary) { Write-Host ([string]$summary).Trim() -ForegroundColor DarkGray }
}

# --------------------------------------------------------------- toolchain

function Initialize-BuildEnv {
    # node/npm: elevated shells (UAC) often miss the per-user toolchain dir,
    # so locate a bundled or system node and prepend it to PATH.
    $npm = Get-Command 'npm.cmd' -ErrorAction SilentlyContinue
    if (-not $npm) { $npm = Get-Command 'npm' -ErrorAction SilentlyContinue }
    if (-not $npm) {
        $nodeDirs = @()
        $wbRoot = Join-Path $env:USERPROFILE '.workbuddy\binaries\node\versions'
        $wbCur = Join-Path $wbRoot 'current'
        if (Test-Path (Join-Path $wbCur 'npm.cmd')) { $nodeDirs += $wbCur }
        if (Test-Path $wbRoot) {
            $nodeDirs += @(Get-ChildItem $wbRoot -Directory -ErrorAction SilentlyContinue | Sort-Object Name -Descending | ForEach-Object { $_.FullName })
        }
        $nodeDirs += @((Join-Path $env:ProgramFiles 'nodejs'))
        foreach ($d in $nodeDirs) {
            if ((Test-Path (Join-Path $d 'npm.cmd')) -or (Test-Path (Join-Path $d 'npm.exe'))) {
                if ($env:PATH -notlike "*$d*") { $env:PATH = "$d;$env:PATH" }
                Write-Host ("node: {0}" -f $d) -ForegroundColor DarkGray
                break
            }
        }
    }
    $npm = Get-Command 'npm.cmd' -ErrorAction SilentlyContinue
    if (-not $npm) { $npm = Get-Command 'npm' -ErrorAction SilentlyContinue }
    if (-not $npm) { throw 'npm not found in PATH, %USERPROFILE%\.workbuddy\binaries\node\versions or Program Files\nodejs' }

    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if ((Test-Path (Join-Path $cargoBin 'cargo.exe')) -and ($env:PATH -notlike "*$cargoBin*")) {
        $env:PATH = "$cargoBin;$env:PATH"
    }

    $cargo = Get-Command 'cargo.exe' -ErrorAction SilentlyContinue
    if (-not $cargo) { throw 'cargo.exe not found in PATH or %USERPROFILE%\.cargo\bin' }

    if ([string]::IsNullOrEmpty($env:RUSTUP_TOOLCHAIN)) {
        $pf86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
        $vswhere = $null
        if (-not [string]::IsNullOrEmpty($pf86)) {
            $vswhere = Join-Path $pf86 'Microsoft Visual Studio\Installer\vswhere.exe'
        }
        $hasMsvc = $false
        if ($vswhere -and (Test-Path $vswhere)) {
            $vsPath = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath 2>$null
            if ($vsPath) { $hasMsvc = $true }
        }
        if (-not $hasMsvc) {
            $gcc = 'C:\msys64\mingw64\bin\gcc.exe'
            if (Test-Path $gcc) {
                $env:RUSTUP_TOOLCHAIN = 'stable-x86_64-pc-windows-gnu'
                $mingw = Split-Path $gcc -Parent
                if ($env:PATH -notlike "*$mingw*") { $env:PATH = "$mingw;$env:PATH" }
                Write-Host ("toolchain: {0} (MSVC linker absent, GNU fallback)" -f $env:RUSTUP_TOOLCHAIN) -ForegroundColor DarkGray
            }
        }
    }
    if ($env:RUSTUP_TOOLCHAIN) {
        Write-Host ("toolchain: {0}" -f $env:RUSTUP_TOOLCHAIN) -ForegroundColor DarkGray
    }
}

# --------------------------------------------------------------- install helpers

function Get-FluxUninstallEntries {
    $roots = @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    $seen = @{}
    $rows = @()
    foreach ($root in $roots) {
        $items = Get-ItemProperty $root -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -eq 'FluxHub' }
        foreach ($it in $items) {
            $code = [string]$it.PSChildName
            if (-not $seen.ContainsKey($code)) {
                $seen[$code] = $true
                $rows += $it
            }
        }
    }
    return $rows
}

function Stop-FluxProcesses {
    Get-Process -Name 'fluxhub', 'fluxhub-pet', 'mpv' -ErrorAction SilentlyContinue | ForEach-Object {
        try { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue } catch {}
    }
    Start-Sleep -Milliseconds 600
}

function Get-ShortcutRoots {
    $desktops = @([Environment]::GetFolderPath('Desktop'), [Environment]::GetFolderPath('CommonDesktopDirectory')) | Where-Object { $_ } | Select-Object -Unique
    $programs = @([Environment]::GetFolderPath('Programs'), [Environment]::GetFolderPath('CommonPrograms')) | Where-Object { $_ } | Select-Object -Unique
    return [pscustomobject]@{ Desktops = $desktops; Programs = $programs }
}

function Remove-StaleShortcuts {
    $roots = Get-ShortcutRoots
    $removed = @()
    foreach ($d in $roots.Desktops) {
        $lnk = Join-Path $d 'FluxHub.lnk'
        if (Test-Path $lnk) { Remove-Item $lnk -Force; $removed += $lnk }
    }
    foreach ($p in $roots.Programs) {
        $folder = Join-Path $p 'FluxHub'
        if (Test-Path $folder) { Remove-Item $folder -Recurse -Force; $removed += $folder }
    }
    return $removed
}

function Read-AnsiZ {
    param([byte[]]$Bytes, [int]$Offset)
    $end = $Offset
    while ($end -lt $Bytes.Length -and $Bytes[$end] -ne 0) { $end++ }
    return [Text.Encoding]::Default.GetString($Bytes, $Offset, $end - $Offset)
}

function Get-LnkTarget {
    # Reads LinkInfo.LocalBasePath + CommonPathSuffix straight from the .lnk
    # bytes. No WScript.Shell COM: that COM object is not reliably available
    # on this machine, and shortcut verification must not depend on it.
    param([string]$LnkPath)
    $b = [IO.File]::ReadAllBytes($LnkPath)
    if ($b.Length -lt 76) { return '' }
    $flags = [BitConverter]::ToUInt32($b, 20)
    $pos = 76
    if (($flags -band 0x1) -ne 0) {
        $idSize = [BitConverter]::ToUInt16($b, $pos)
        $pos += 2 + $idSize
    }
    if (($flags -band 0x2) -eq 0) { return '' }
    if ($pos + 28 -gt $b.Length) { return '' }
    $liSize = [BitConverter]::ToUInt32($b, $pos)
    $localOff = [BitConverter]::ToUInt32($b, $pos + 16)
    $suffixOff = [BitConverter]::ToUInt32($b, $pos + 24)
    $local = ''
    $suffix = ''
    if ($localOff -gt 0 -and ($pos + $localOff) -lt $b.Length) { $local = Read-AnsiZ $b ($pos + $localOff) }
    if ($suffixOff -gt 0 -and ($pos + $suffixOff) -lt $b.Length) { $suffix = Read-AnsiZ $b ($pos + $suffixOff) }
    return ($local + $suffix)
}

function Test-SamePath {
    param([string]$A, [string]$B)
    if (-not $A -or -not $B) { return $false }
    $na = [IO.Path]::GetFullPath($A).TrimEnd('\')
    $nb = [IO.Path]::GetFullPath($B).TrimEnd('\')
    return [string]::Equals($na, $nb, [StringComparison]::OrdinalIgnoreCase)
}

# --------------------------------------------------------------- main

Write-Host ''
Write-Host 'FluxHub Windows release' -ForegroundColor Cyan
Write-Host ("repo: {0}" -f $RepoRoot)
Write-Host ''

Initialize-BuildEnv

$oldVersion = Read-CurrentVersion
if ($Version -and $Version -notmatch '^[0-9]+\.[0-9]+\.[0-9]+$') {
    throw "invalid -Version '$Version' (want x.y.z)"
}
$newVersion = if ($Version) { $Version } elseif ($Bump -ne 'none') { Get-NextVersion $oldVersion $Bump } else { $oldVersion }
Sync-Version $oldVersion $newVersion

$buildLog = Join-Path $ShellDir 'target\release\build-release.log'
New-Item -ItemType Directory -Force -Path (Split-Path $buildLog -Parent) | Out-Null

    # 1. Front-end bundle: regenerated BEFORE the Rust/MSI build, otherwise the
    #    exe embeds the previous bundle (the "old UI" symptom).
    Write-Host ''
    Write-Host '[1/5] frontend: npm run check (tsc + vite build -> src-tauri/assets)' -ForegroundColor Cyan
    $fe = Invoke-Logged 'cmd.exe' '/c npm run check' $RepoRoot (Join-Path $ShellDir 'target\release\frontend-release.log')
    if ($fe.code -ne 0) {
        Add-Check 'frontend' 'frontend check + build' $false ("exit {0}; log: windows-shell\target\release\frontend-release.log" -f $fe.code)
        Show-Tail $fe.text 25
        throw 'frontend build failed'
    }
    Add-Check 'frontend' 'frontend check + build' $true 'tsc --noEmit + vite build -> src-tauri/assets'

    # 1b. Read-only contract probes sit in front of the MSI build on purpose: a
    #     broken probe must stop the release before any installer is produced (REL-004).
    Write-Host ''
    Write-Host '[1b/5] gates: probe:win + probe:playlist' -ForegroundColor Cyan
    $probeWinLog = Join-Path $ShellDir 'target\release\probe-win.log'
    $pw = Invoke-Logged 'cmd.exe' '/c node scripts\probe-windows-contract.mjs' $RepoRoot $probeWinLog
    if ($pw.code -ne 0) {
        Add-Check 'probe-win' 'windows contract probe (probe:win)' $false ("exit {0}; log: windows-shell\target\release\probe-win.log" -f $pw.code)
        Show-Tail $pw.text 25
        throw 'probe:win failed'
    }
    $pwSummary = @(($pw.text -split "`r?`n") | Where-Object { $_ -match '\d+ passed / \d+ failed' }) | Select-Object -Last 1
    if (-not $pwSummary) { $pwSummary = 'probe:win passed' }
    Add-Check 'probe-win' 'windows contract probe (probe:win)' $true ([string]$pwSummary).Trim()

    $probePlaylistLog = Join-Path $ShellDir 'target\release\probe-playlist.log'
    $pp = Invoke-Logged 'cmd.exe' '/c node scripts\playlist-probe.mjs' $RepoRoot $probePlaylistLog
    if ($pp.code -ne 0) {
        Add-Check 'probe-playlist' 'playlist probe (probe:playlist)' $false ("exit {0}; log: windows-shell\target\release\probe-playlist.log" -f $pp.code)
        Show-Tail $pp.text 25
        throw 'probe:playlist failed'
    }
    $ppSummary = @(($pp.text -split "`r?`n") | Where-Object { $_ -match 'ALL PASS|^\d+ FAILED' }) | Select-Object -Last 1
    if (-not $ppSummary) { $ppSummary = @(($pp.text -split "`r?`n") | Where-Object { $_.Trim().Length -gt 0 }) | Select-Object -Last 1 }
    if (-not $ppSummary) { $ppSummary = 'probe:playlist passed' }
    Add-Check 'probe-playlist' 'playlist probe (probe:playlist)' $true ([string]$ppSummary).Trim()

    # 1c. Desktop pet (independent Tauri shell): its own SPA (`src/pet` → single-file
    #     pet-shell/dist/index.html) is regenerated here and embedded by tauri-build; the exe
    #     is built before the MSI because tauri.conf.json bundles it as a resource.
    Write-Host ''
    Write-Host '[1c/5] pet: npm run build:pet + cargo build --release (pet-shell)' -ForegroundColor Cyan
    $petDir = Join-Path $RepoRoot 'pet-shell'
    $petFrontLog = Join-Path $ShellDir 'target\release\pet-frontend.log'
    $pfront = Invoke-Logged 'cmd.exe' '/c npm run build:pet' $RepoRoot $petFrontLog
    if ($pfront.code -ne 0 -or -not (Test-Path (Join-Path $petDir 'dist\index.html'))) {
        Add-Check 'pet-frontend' 'desktop pet frontend (build:pet)' $false ("exit {0}; log: windows-shell\target\release\pet-frontend.log" -f $pfront.code)
        Show-Tail $pfront.text 25
        throw 'pet frontend build failed'
    }
    Add-Check 'pet-frontend' 'desktop pet frontend (build:pet)' $true ("pet-shell/dist/index.html {0:N0} KiB" -f ((Get-Item (Join-Path $petDir 'dist\index.html')).Length / 1KB))

    $petExe = Join-Path $petDir 'target\release\fluxhub-pet.exe'
    $petLog = Join-Path $ShellDir 'target\release\pet-build.log'
    $pb = Invoke-Logged 'cargo.exe' 'build --release --offline' $petDir $petLog
    if ($pb.code -ne 0 -or -not (Test-Path $petExe)) {
        Add-Check 'pet-build' 'desktop pet build (pet-shell)' $false ("exit {0}; log: windows-shell\target\release\pet-build.log" -f $pb.code)
        Show-Tail $pb.text 25
        throw 'pet build failed'
    }
    Add-Check 'pet-build' 'desktop pet build (pet-shell)' $true ("fluxhub-pet.exe {0:N0} KiB" -f ((Get-Item $petExe).Length / 1KB))

    # 2. MSI build
    Write-Host ''
    Write-Host ("[2/5] msi: npx tauri build --bundles msi (version {0})" -f $newVersion) -ForegroundColor Cyan
    $bd = Invoke-Logged 'cmd.exe' '/c npx --no-install tauri build --bundles msi' $ShellDir $buildLog
    if ($bd.code -ne 0) {
        Add-Check 'msi-build' 'MSI build' $false ("exit {0}; log: windows-shell\target\release\build-release.log" -f $bd.code)
        Show-Tail $bd.text 30
        throw 'MSI build failed'
    }

    $msiDir = Join-Path $ShellDir 'target\release\bundle\msi'
    $msi = @(Get-ChildItem $msiDir -Filter ("FluxHub_{0}_*.msi" -f $newVersion) -ErrorAction SilentlyContinue) | Select-Object -First 1
    if (-not $msi) {
        Add-Check 'msi-build' 'MSI build' $false ("no FluxHub_{0}_*.msi under {1}" -f $newVersion, $msiDir)
        Show-Tail $bd.text 30
        throw 'MSI artifact missing'
    }
    $mb = [math]::Round($msi.Length / 1MB, 2)
    Add-Check 'msi-build' 'MSI build' $true ("{0} ({1} MiB)" -f $msi.Name, $mb)

    # 3. Keep only the current MSI in the bundle folder (no previous installer left around)
    $stale = @(Get-ChildItem $msiDir -Filter 'FluxHub_*.msi' | Where-Object { $_.Name -ne $msi.Name })
    foreach ($s in $stale) { Remove-Item $s.FullName -Force }
    Add-Check 'msi-stale' 'stale MSI removed' $true ("kept 1, removed {0}" -f $stale.Count)

    if ($SkipInstall) {
        # Build-only runs stop before the install/verify section, so the report has
        # to be written here; otherwise the file keeps an older machine run (REL-003).
        $skipReport = [pscustomobject]@{
            at         = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ssK')
            mode       = 'build-only'
            version    = $newVersion
            previous   = @($oldVersion)
            msi        = $msi.Name
            msiMiB     = $mb
            msiSha256  = (Get-FileHash -Algorithm SHA256 -Path $msi.FullName).Hash
            installDir = ''
            checks     = @($script:Checks)
            failed     = $script:Failed
        }
        $skipJson = $skipReport | ConvertTo-Json -Depth 6
        [IO.File]::WriteAllText($ReportPath, $skipJson, $Utf8NoBom)
        Write-Host ''
        Write-Host ("Done (build only): {0}" -f $msi.FullName) -ForegroundColor Green
        Write-Host ("report: {0}" -f $ReportPath)
        exit 0
    }

    # 4. Uninstall previous version(s) cleanly, then install fresh. A fresh install
    #    makes WiX create both shortcuts unconditionally (desktop + start menu),
    #    and guarantees no old-version registry entry / file stays behind.
    Write-Host ''
    Write-Host '[3/5] uninstall previous FluxHub (if any)' -ForegroundColor Cyan
    Stop-FluxProcesses
    $prev = @(Get-FluxUninstallEntries)
    $removedVersions = @()
    $uninstallOk = $true
    $uninstallDetail = @()
    foreach ($entry in $prev) {
        $code = [string]$entry.PSChildName
        $ver = [string]$entry.DisplayVersion
        if ($code -notmatch '^\{') { continue }
        $r = Invoke-Logged 'msiexec.exe' ("/x {0} /qn /norestart" -f $code) $RepoRoot ''
        $removedVersions += $ver
        $uninstallDetail += ("{0}: exit {1}" -f $ver, $r.code)
        if ($r.code -ne 0 -and $r.code -ne 1605 -and $r.code -ne 3010) { $uninstallOk = $false }
    }
    Start-Sleep -Milliseconds 500
    $left = @(Get-FluxUninstallEntries)
    if ($left.Count -gt 0) { $uninstallOk = $false }
    if ($prev.Count -eq 0) { $uninstallDetail = 'nothing installed' }
    Add-Check 'uninstall' 'previous version removed' $uninstallOk (($uninstallDetail -join '; ') + "; remaining=$($left.Count)")

    $staleShortcuts = Remove-StaleShortcuts

    Write-Host ''
    Write-Host ("[4/5] install {0}" -f $msi.Name) -ForegroundColor Cyan
    $installLog = Join-Path $ShellDir 'target\release\msi-install.log'
    $inst = Invoke-Logged 'msiexec.exe' ("/i `"{0}`" /qn /norestart /l*v `"{1}`"" -f $msi.FullName, $installLog) $RepoRoot ''
    $installOk = ($inst.code -eq 0 -or $inst.code -eq 3010)
    Add-Check 'install' 'msiexec /i exit code' $installOk ("exit {0}; log: windows-shell\target\release\msi-install.log" -f $inst.code)
    if (-not $installOk) {
        Show-Tail $inst.text 15
    }

    # 5. Verify installed state / shortcuts
    Write-Host ''
    Write-Host '[5/5] verify installed version + shortcuts' -ForegroundColor Cyan
    $entries = @(Get-FluxUninstallEntries)
    Add-Check 'installed-count' 'exactly one FluxHub entry' ($entries.Count -eq 1) ("count={0}" -f $entries.Count)

    $entry = $entries | Select-Object -First 1
    $installedVersion = if ($entry) { [string]$entry.DisplayVersion } else { '' }
    Add-Check 'installed-version' 'ARP DisplayVersion' ($installedVersion -eq $newVersion) ("got '{0}', want '{1}'" -f $installedVersion, $newVersion)

    $installLocation = if ($entry -and $entry.InstallLocation) { [string]$entry.InstallLocation } else { '' }
    if (-not $installLocation) { $installLocation = 'C:\Program Files\FluxHub' }
    $installDir = [IO.Path]::GetFullPath($installLocation).TrimEnd('\')
    $installedExe = Join-Path $installDir 'fluxhub.exe'
    $builtExe = Join-Path $ShellDir 'target\release\fluxhub.exe'
    Add-Check 'installed-exe' 'installed fluxhub.exe present' (Test-Path $installedExe) $installedExe

    if ((Test-Path $installedExe) -and (Test-Path $builtExe)) {
        # The Tauri bundler patches a 3-byte marker inside the exe when it packages
        # the MSI (__TAURI_BUNDLE_TYPE_VAR_UNK -> __TAURI_BUNDLE_TYPE_VAR_MSI), so
        # the installed exe is byte-identical to the MSI payload, not to the raw
        # cargo output. Verify against the MSI payload, then prove the payload is
        # this build (modulo that documented marker).
        $extractDir = Join-Path $ShellDir 'target\release\msi-verify'
        if (Test-Path $extractDir) { Remove-Item $extractDir -Recurse -Force }
        $ex = Invoke-Logged 'msiexec.exe' ("/a `"{0}`" /qn TARGETDIR=`"{1}`"" -f $msi.FullName, $extractDir) $RepoRoot ''
        $payloadExe = @(Get-ChildItem $extractDir -Recurse -Filter 'fluxhub.exe' -ErrorAction SilentlyContinue) | Select-Object -First 1
        if ($ex.code -eq 0 -and $payloadExe) {
            $h1 = (Get-FileHash $installedExe -Algorithm SHA256).Hash
            $h2 = (Get-FileHash $payloadExe.FullName -Algorithm SHA256).Hash
            Add-Check 'installed-hash' 'installed exe == MSI payload' ($h1 -eq $h2) ("sha256 {0}..." -f $h1.Substring(0, 16))

            $latin1 = [Text.Encoding]::GetEncoding(28591)
            $payloadText = $latin1.GetString([IO.File]::ReadAllBytes($payloadExe.FullName))
            $builtText = $latin1.GetString([IO.File]::ReadAllBytes($builtExe))
            $normalized = $builtText.Replace('__TAURI_BUNDLE_TYPE_VAR_UNK', '__TAURI_BUNDLE_TYPE_VAR_MSI')
            Add-Check 'payload-build' 'MSI payload == new build' ($payloadText -ceq $normalized) 'Tauri bundle-type marker normalized (UNK -> MSI)'
        }
        else {
            Add-Check 'installed-hash' 'installed exe == MSI payload' $false ("msiexec /a exit {0}; payload exe missing" -f $ex.code)
        }
        if (Test-Path $extractDir) { Remove-Item $extractDir -Recurse -Force }
    }
    else {
        Add-Check 'installed-hash' 'installed exe == MSI payload' $false 'missing exe'
    }

    $mpvInstalled = Join-Path $installDir 'tools\mpv\mpv.exe'
    Add-Check 'installed-mpv' 'bundled mpv under install dir' (Test-Path $mpvInstalled) $mpvInstalled

    $ffmpegInstalled = Join-Path $installDir 'tools\ffmpeg\ffmpeg.exe'
    Add-Check 'installed-ffmpeg' 'bundled ffmpeg under install dir' (Test-Path $ffmpegInstalled) $ffmpegInstalled

    $roots = Get-ShortcutRoots

    # Desktop shortcut: Common Desktop for per-machine MSI (user desktop also accepted if redirected)
    $desktopHits = @()
    foreach ($d in $roots.Desktops) {
        $lnk = Join-Path $d 'FluxHub.lnk'
        if (Test-Path $lnk) {
            $desktopHits += [pscustomobject]@{ Path = $lnk; Target = (Get-LnkTarget $lnk) }
        }
    }
    if ($desktopHits.Count -eq 0) {
        Add-Check 'desktop-shortcut' 'desktop shortcut' $false 'FluxHub.lnk not found on Desktop'
    }
    else {
        $okTarget = $true
        $detail = @()
        foreach ($h in $desktopHits) {
            $same = Test-SamePath $h.Target $installedExe
            if (-not $same) { $okTarget = $false }
            $detail += ("{0} -> {1}" -f $h.Path, $h.Target)
        }
        Add-Check 'desktop-shortcut' 'desktop shortcut -> installed exe' $okTarget ($detail -join '; ')
    }

    # Start menu shortcuts: Programs\FluxHub\FluxHub.lnk + Uninstall FluxHub.lnk
    $menuHits = @()
    foreach ($p in $roots.Programs) {
        $folder = Join-Path $p 'FluxHub'
        $lnk = Join-Path $folder 'FluxHub.lnk'
        $un = Join-Path $folder 'Uninstall FluxHub.lnk'
        if (Test-Path $lnk) {
            $menuHits += [pscustomobject]@{
                Path = $lnk
                Target = (Get-LnkTarget $lnk)
                Uninstall = (Test-Path $un)
                UninstallTarget = $(if (Test-Path $un) { Get-LnkTarget $un } else { '' })
            }
        }
    }
    if ($menuHits.Count -eq 0) {
        Add-Check 'startmenu-shortcut' 'start menu shortcut' $false 'FluxHub\FluxHub.lnk not found'
    }
    else {
        $okTarget = $true
        $detail = @()
        foreach ($h in $menuHits) {
            $same = Test-SamePath $h.Target $installedExe
            if (-not $same) { $okTarget = $false }
            $detail += ("{0} -> {1}" -f $h.Path, $h.Target)
        }
        Add-Check 'startmenu-shortcut' 'start menu shortcut -> installed exe' $okTarget ($detail -join '; ')
    }

    # Tauri's WiX template puts the uninstall shortcut in INSTALLDIR (not the start menu)
    $unLnk = Join-Path $installDir 'Uninstall FluxHub.lnk'
    $unTarget = if (Test-Path $unLnk) { Get-LnkTarget $unLnk } else { '' }
    Add-Check 'uninstall-shortcut' 'uninstall shortcut -> msiexec' (($unTarget -match 'msiexec\.exe')) ("{0} -> {1}" -f $unLnk, $unTarget)

    # Report
    $report = [pscustomobject]@{
        at              = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ssK')
        mode            = 'machine'
        version         = $newVersion
        previous        = @($oldVersion)
        removedVersions = @($removedVersions)
        staleShortcuts  = @($staleShortcuts)
        msi             = $msi.Name
        msiMiB          = $mb
        installDir      = $installDir
        checks          = @($script:Checks)
        failed          = $script:Failed
    }
    $json = $report | ConvertTo-Json -Depth 6
    [IO.File]::WriteAllText($ReportPath, $json, $Utf8NoBom)

    Write-Host ''
    if ($script:Failed -eq 0) {
        Write-Host ("RELEASE OK  v{0}  {1}" -f $newVersion, $installedExe) -ForegroundColor Green
        Write-Host ("report: {0}" -f $ReportPath)
        Write-Host ("start:  {0}" -f $installedExe)
        exit 0
    }
    else {
        Write-Host ("RELEASE FAILED ({0} check(s))  see {1}" -f $script:Failed, $ReportPath) -ForegroundColor Red
        exit 1
    }
