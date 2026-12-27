#requires -Version 5.1
<#
FluxHub per-user install / overwrite without elevation.

Why: the Tauri MSI is authored perMachine, so msiexec /x and /i need an
elevated token. This script does the whole job with the normal user token:

  1. tries the real machine-wide MSI uninstall (msiexec /x). It succeeds
     only if the process already carries an elevated token; otherwise the
     exit code is recorded and the run continues without elevation;
  2. extracts the exact MSI payload with an administrative install
     (msiexec /a, no elevation required);
  3. swaps it into %LOCALAPPDATA%\Programs\FluxHub (old folder moved aside,
     new folder renamed in, backup deleted) - an overwrite install;
  4. recreates per-user Desktop / Start Menu shortcuts with a small binary
     .lnk writer (no WScript.Shell COM, which is locked down on this box);
  5. registers a user-scope Uninstall entry (HKCU) plus a self-contained
     copy of this script, so the app can be uninstalled without elevation.

When the script is started from an elevated shell it switches to full
machine mode: remove every FluxHub entry, then msiexec /i the MSI.

Usage:
    powershell -ExecutionPolicy Bypass -File windows-shell\user-install.ps1
    powershell -ExecutionPolicy Bypass -File windows-shell\user-install.ps1 -Uninstall
    powershell -ExecutionPolicy Bypass -File windows-shell\user-install.ps1 -Msi <path.msi>

Exit code 0 = all checks passed.
ASCII only (Windows PowerShell 5.1 reads BOM-less files with the ANSI code page).
#>
[CmdletBinding()]
param(
    [string]$Msi = '',
    [string]$InstallDir = '',
    [switch]$Uninstall,
    [switch]$KeepBackup
)

$ErrorActionPreference = 'Stop'

$ScriptPath = $PSCommandPath
$HelperDir = Join-Path $env:LOCALAPPDATA 'FluxHubUser'
$HelperScript = Join-Path $HelperDir 'user-install.ps1'
$ArpKey = 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\FluxHub'
if (-not $InstallDir) { $InstallDir = Join-Path $env:LOCALAPPDATA 'Programs\FluxHub' }
$InstallDir = [IO.Path]::GetFullPath($InstallDir).TrimEnd('\')

# Remove-UserDeploy recursively deletes -InstallDir (+ .new/.old), so a caller
# passing the data dir (%LOCALAPPDATA%\fluxhub) would wipe user data (REL-005).
# Plain string checks on purpose: no helper defined later in this file.
$installSuffix = '\Programs\FluxHub'
if (-not $InstallDir.EndsWith($installSuffix, [StringComparison]::OrdinalIgnoreCase)) {
    throw ("refusing unsafe -InstallDir: {0} (must end with {1})" -f $InstallDir, $installSuffix)
}
$dataDir = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'fluxhub')).TrimEnd('\')
if ([string]::Equals($InstallDir, $dataDir, [StringComparison]::OrdinalIgnoreCase) -or
    $InstallDir.StartsWith($dataDir + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw ("refusing unsafe -InstallDir: {0} (inside user data dir {1})" -f $InstallDir, $dataDir)
}

$script:Checks = New-Object System.Collections.ArrayList
$script:Failed = 0

function Add-Check {
    param([string]$Id, [string]$Name, [bool]$Ok, [string]$Detail)
    [void]$script:Checks.Add([pscustomobject]@{ id = $Id; name = $Name; passed = $Ok; detail = $Detail })
    if (-not $Ok) { $script:Failed++ }
    $state = if ($Ok) { 'PASS' } else { 'FAIL' }
    $color = if ($Ok) { 'Green' } else { 'Red' }
    Write-Host ("[{0}] {1,-24} {2}" -f $state, $Name, $Detail) -ForegroundColor $color
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    $pr = New-Object Security.Principal.WindowsPrincipal($id)
    return $pr.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Invoke-Proc {
    param([string]$Exe, [string]$Arguments, [int]$TimeoutMs = 180000)
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $Exe
    $psi.Arguments = $Arguments
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [System.Diagnostics.Process]::Start($psi)
    $o = $p.StandardOutput.ReadToEndAsync()
    $e = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutMs)) {
        try { $p.Kill() } catch {}
        return [pscustomobject]@{ code = -999; text = 'timeout' }
    }
    $p.WaitForExit()
    return [pscustomobject]@{ code = $p.ExitCode; text = ($o.Result + $e.Result) }
}

function Test-SamePath {
    param([string]$A, [string]$B)
    if (-not $A -or -not $B) { return $false }
    try {
        $na = [IO.Path]::GetFullPath($A).TrimEnd('\')
        $nb = [IO.Path]::GetFullPath($B).TrimEnd('\')
    } catch { return $false }
    return [string]::Equals($na, $nb, [StringComparison]::OrdinalIgnoreCase)
}

function Get-FluxEntries {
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
            $name = [string]$it.PSChildName
            $hive = 'HKCU'
            if ($it.PSPath -like '*HKEY_LOCAL_MACHINE*') { $hive = 'HKLM' }
            $k = $hive + '|' + $name
            if ($seen.ContainsKey($k)) { continue }
            $seen[$k] = $true
            $rows += [pscustomobject]@{
                Name            = $name
                Hive            = $hive
                DisplayVersion  = [string]$it.DisplayVersion
                InstallLocation = [string]$it.InstallLocation
            }
        }
    }
    return $rows
}

function Stop-Flux {
    Get-Process -Name 'fluxhub', 'fluxhub-pet', 'mpv' -ErrorAction SilentlyContinue | ForEach-Object {
        try { Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue } catch {}
    }
    Start-Sleep -Milliseconds 700
}

# ------------------------------------------------------------ .lnk writer

if (-not ('FluxHub.ShortcutWriter' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Runtime.InteropServices.ComTypes;

namespace FluxHub {
    [ComImport, Guid("000214F9-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IShellLinkW {
        void GetPath([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszFile, int cchMaxPath, IntPtr pfd, int fFlags);
        void GetIDList(out IntPtr ppidl);
        void SetIDList(IntPtr pidl);
        void GetDescription([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszName, int cchMaxName);
        void SetDescription([MarshalAs(UnmanagedType.LPWStr)] string pszName);
        void GetWorkingDirectory([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszDir, int cchMaxPath);
        void SetWorkingDirectory([MarshalAs(UnmanagedType.LPWStr)] string pszDir);
        void GetArguments([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszArgs, int cchMaxPath);
        void SetArguments([MarshalAs(UnmanagedType.LPWStr)] string pszArgs);
        void GetHotkey(out short pwHotkey);
        void SetHotkey(short wHotkey);
        void GetShowCmd(out int piShowCmd);
        void SetShowCmd(int iShowCmd);
        void GetIconLocation([Out, MarshalAs(UnmanagedType.LPWStr)] System.Text.StringBuilder pszIconPath, int cchIconPath, out int piIcon);
        void SetIconLocation([MarshalAs(UnmanagedType.LPWStr)] string pszIconPath, int iIcon);
        void SetRelativePath([MarshalAs(UnmanagedType.LPWStr)] string pszPathRel, int dwReserved);
        void Resolve(IntPtr hwnd, int fFlags);
        void SetPath([MarshalAs(UnmanagedType.LPWStr)] string pszFile);
    }

    [ComImport, Guid("0000010b-0000-0000-C000-000000000046"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IPersistFile {
        void GetClassID(out Guid pClassID);
        [PreserveSig] int IsDirty();
        void Load([MarshalAs(UnmanagedType.LPWStr)] string pszFileName, uint dwMode);
        void Save([MarshalAs(UnmanagedType.LPWStr)] string pszFileName, [MarshalAs(UnmanagedType.Bool)] bool fRemember);
        void SaveCompleted([MarshalAs(UnmanagedType.LPWStr)] string pszFileName);
        void GetCurFile([MarshalAs(UnmanagedType.LPWStr)] out string ppszFileName);
    }

    public static class ShortcutWriter {
        public static void Create(string lnkPath, string target, string args, string workDir, string desc, string iconPath, int iconIndex) {
            var link = (IShellLinkW)Activator.CreateInstance(Type.GetTypeFromCLSID(new Guid("00021401-0000-0000-C000-000000000046")));
            link.SetPath(target);
            if (!string.IsNullOrEmpty(args)) link.SetArguments(args);
            if (!string.IsNullOrEmpty(workDir)) link.SetWorkingDirectory(workDir);
            if (!string.IsNullOrEmpty(desc)) link.SetDescription(desc);
            if (!string.IsNullOrEmpty(iconPath)) link.SetIconLocation(iconPath, iconIndex);
            ((IPersistFile)link).Save(lnkPath, true);
        }
    }
}
'@
}

function New-FluxShortcut {
    # Official Shell Link COM object (CLSID 00021401-...): produces the same
    # binary .lnk Explorer writes, including the target IDList, so ShellExecute
    # and Start Menu pinning both accept it. Does not touch WScript.Shell.
    param(
        [string]$LnkPath,
        [string]$TargetPath,
        [string]$Arguments = '',
        [string]$WorkingDirectory = '',
        [string]$Description = '',
        [string]$IconPath = ''
    )
    $targetFull = [IO.Path]::GetFullPath($TargetPath)
    $icon = ''
    if ($IconPath) { $icon = [IO.Path]::GetFullPath($IconPath) }
    $dir = Split-Path $LnkPath -Parent
    if ($dir -and -not (Test-Path $dir)) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    [FluxHub.ShortcutWriter]::Create($LnkPath, $targetFull, $Arguments, $WorkingDirectory, $Description, $icon, 0)
}

function Read-AnsiZ {
    param([byte[]]$Bytes, [int]$Offset)
    $end = $Offset
    while ($end -lt $Bytes.Length -and $Bytes[$end] -ne 0) { $end++ }
    return [Text.Encoding]::Default.GetString($Bytes, $Offset, $end - $Offset)
}

function Get-LnkTarget {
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
    $localOff = [BitConverter]::ToUInt32($b, $pos + 16)
    $suffixOff = [BitConverter]::ToUInt32($b, $pos + 24)
    $local = ''
    $suffix = ''
    if ($localOff -gt 0 -and ($pos + $localOff) -lt $b.Length) { $local = Read-AnsiZ $b ($pos + $localOff) }
    if ($suffixOff -gt 0 -and ($pos + $suffixOff) -lt $b.Length) { $suffix = Read-AnsiZ $b ($pos + $suffixOff) }
    return ($local + $suffix)
}

function Get-LnkArgument {
    # Reads the Unicode StringData "Arguments" field (only what this script writes).
    param([string]$LnkPath)
    $b = [IO.File]::ReadAllBytes($LnkPath)
    $flags = [BitConverter]::ToUInt32($b, 20)
    $pos = 76
    if (($flags -band 0x1) -ne 0) {
        $idSize = [BitConverter]::ToUInt16($b, $pos)
        $pos += 2 + $idSize
    }
    if (($flags -band 0x2) -ne 0) {
        $liSize = [BitConverter]::ToUInt32($b, $pos)
        $pos += $liSize
    }
    $isUni = (($flags -band 0x80) -ne 0)
    $text = ''
    foreach ($bit in @(0x04, 0x08, 0x10, 0x20, 0x40)) {
        if (($flags -band $bit) -eq 0) { continue }
        $count = [BitConverter]::ToUInt16($b, $pos)
        $pos += 2
        if ($isUni) {
            $s = [Text.Encoding]::Unicode.GetString($b, $pos, $count * 2)
            $pos += $count * 2
        } else {
            $s = [Text.Encoding]::Default.GetString($b, $pos, $count)
            $pos += $count
        }
        if ($bit -eq 0x20) { $text = $s }
    }
    return $text
}

# ------------------------------------------------------------ uninstall

function Remove-UserDeploy {
    $removed = @()
    Stop-Flux

    $desk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'FluxHub.lnk'
    if (Test-Path $desk) {
        $t = Get-LnkTarget $desk
        if (Test-SamePath (Split-Path $t -Parent) $InstallDir) {
            Remove-Item $desk -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path $desk)) { $removed += $desk }
        }
    }

    $folder = Join-Path ([Environment]::GetFolderPath('Programs')) 'FluxHub'
    if (Test-Path $folder) {
        Remove-Item $folder -Recurse -Force -ErrorAction SilentlyContinue
        if (-not (Test-Path $folder)) { $removed += $folder }
    }

    if (Test-Path $ArpKey) {
        $loc = ''
        try { $loc = [string](Get-ItemProperty $ArpKey -ErrorAction Stop).InstallLocation } catch {}
        if (Test-SamePath $loc $InstallDir) {
            Remove-Item $ArpKey -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path $ArpKey)) { $removed += $ArpKey }
        }
    }

    foreach ($d in @($InstallDir, ($InstallDir + '.new'), ($InstallDir + '.old'))) {
        if (Test-Path $d) {
            Remove-Item $d -Recurse -Force -ErrorAction SilentlyContinue
            if (-not (Test-Path $d)) {
                if (Test-SamePath $d $InstallDir) { $removed += $d }
            }
        }
    }

    # helper copy: may be the script currently running, so best effort only
    if (Test-Path $HelperDir) {
        Remove-Item $HelperDir -Recurse -Force -ErrorAction SilentlyContinue
        if (-not (Test-Path $HelperDir)) { $removed += $HelperDir }
    }
    return $removed
}

function Invoke-Uninstall {
    Write-Host ''
    Write-Host 'FluxHub user uninstall (no elevation)' -ForegroundColor Cyan
    $admin = Test-Admin
    $removed = @(Remove-UserDeploy)
    # 桌宠开机自启项（仅当用户在桌宠/设置里显式勾选过才会存在）。
    try { Remove-ItemProperty -Path 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'FluxHubPet' -ErrorAction SilentlyContinue } catch {}

    Add-Check 'user-exe' 'user fluxhub.exe removed' (-not (Test-Path (Join-Path $InstallDir 'fluxhub.exe'))) $InstallDir
    $desk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'FluxHub.lnk'
    Add-Check 'user-shortcuts' 'user shortcuts removed' ((-not (Test-Path $desk)) -and (-not (Test-Path (Join-Path ([Environment]::GetFolderPath('Programs')) 'FluxHub')))) 'Desktop + Start Menu'
    Add-Check 'user-arp' 'HKCU Uninstall entry removed' (-not (Test-Path $ArpKey)) $ArpKey
    Write-Host ("    removed: {0}" -f ($removed -join '; ')) -ForegroundColor DarkGray

    $left = @(Get-FluxEntries)
    foreach ($en in $left) {
        if ($en.Name -match '^\{') {
            $r = Invoke-Proc 'msiexec.exe' ("/x {0} /qn /norestart" -f $en.Name) 120000
            Write-Host ("    machine {0} msi uninstall: exit {1}" -f $en.DisplayVersion, $r.code) -ForegroundColor DarkGray
        }
    }
    $left = @(Get-FluxEntries)
    if ($left.Count -eq 0) {
        Add-Check 'old-entries' 'no FluxHub entry left' $true 'registry clean'
    } else {
        $desc = ($left | ForEach-Object { "{0} {1} ({2})" -f $_.Hive, $_.DisplayVersion, $_.Name }) -join '; '
        Write-Host ("NOTE machine-wide entry left: {0}" -f $desc) -ForegroundColor Yellow
        Write-Host '     Removing it needs one elevated run (release.ps1 -Bump none or this script as admin).' -ForegroundColor Yellow
    }

    Write-Host ''
    if ($script:Failed -eq 0) { Write-Host 'User uninstall OK.' -ForegroundColor Green } else { Write-Host 'User uninstall FAILED.' -ForegroundColor Red }
    return $script:Failed
}

# ------------------------------------------------------------ install

function Resolve-MsiPath {
    param([string]$Path)
    if ($Path) {
        if (-not (Test-Path $Path)) { throw "MSI not found: $Path" }
        return (Resolve-Path $Path).Path
    }
    $cands = @(
        (Join-Path $PSScriptRoot 'target\release\bundle\msi'),
        (Join-Path (Split-Path $PSScriptRoot -Parent) 'windows-shell\target\release\bundle\msi')
    )
    foreach ($c in $cands) {
        if (Test-Path $c) {
            $f = Get-ChildItem $c -Filter 'FluxHub_*.msi' | Sort-Object LastWriteTime -Descending | Select-Object -First 1
            if ($f) { return $f.FullName }
        }
    }
    throw 'cannot locate FluxHub_*.msi; pass -Msi <path>'
}

function Invoke-MachineInstall {
    # Elevated path: real msiexec uninstall of every entry + msiexec /i.
    param([string]$MsiPath, [string]$Version)
    $old = @(Get-FluxEntries)
    foreach ($en in $old) {
        if ($en.Name -match '^\{') {
            $r = Invoke-Proc 'msiexec.exe' ("/x {0} /qn /norestart" -f $en.Name) 180000
            Add-Check 'msi-uninstall' ("uninstall {0}" -f $en.DisplayVersion) ($r.code -eq 0 -or $r.code -eq 1605 -or $r.code -eq 3010) ("exit {0}" -f $r.code)
        }
    }
    Stop-Flux
    Remove-UserDeploy | Out-Null
    $log = Join-Path $env:TEMP 'fluxhub-machine-install.log'
    $r = Invoke-Proc 'msiexec.exe' ("/i `"{0}`" /qn /norestart /l*v `"{1}`"" -f $MsiPath, $log) 300000
    Add-Check 'msi-install' 'msiexec /i exit code' ($r.code -eq 0 -or $r.code -eq 3010) ("exit {0}; log: {1}" -f $r.code, $log)
    $now = @(Get-FluxEntries)
    $hit = @($now | Where-Object { $_.Hive -eq 'HKLM' -and $_.DisplayVersion -eq $Version })
    Add-Check 'msi-version' 'machine ARP version' ($hit.Count -eq 1) ("want {0}" -f $Version)
}

function Invoke-UserInstall {
    $admin = Test-Admin
    $msiPath = Resolve-MsiPath $Msi
    $leaf = Split-Path $msiPath -Leaf
    if ($leaf -notmatch '^FluxHub_(\d+\.\d+\.\d+)_') { throw "cannot read version from $leaf" }
    $version = $Matches[1]
    Write-Host ''
    Write-Host 'FluxHub user install (no elevation)' -ForegroundColor Cyan
    Write-Host ("msi     : {0}" -f $msiPath)
    Write-Host ("version : {0}" -f $version)
    Write-Host ("target  : {0}" -f $InstallDir)
    Write-Host ("mode    : {0}" -f $(if ($admin) { 'elevated (machine MSI)' } else { 'user token (extract + overlay)' }))
    Write-Host ''

    if ($admin) {
        Write-Host '[1/1] elevated: msiexec uninstall + install' -ForegroundColor Cyan
        Invoke-MachineInstall -MsiPath $msiPath -Version $version
        return $script:Failed
    }

    $vParts = $version.Split('.') | ForEach-Object { [int]$_ }

    # 1. previous version: try the real MSI uninstall first, then clean our own kind
    Write-Host '[1/6] remove previous FluxHub' -ForegroundColor Cyan
    Stop-Flux
    $oldEntries = @(Get-FluxEntries)
    $machineLeft = @()
    foreach ($en in $oldEntries) {
        if ($en.Name -match '^\{') {
            $r = Invoke-Proc 'msiexec.exe' ("/x {0} /qn /norestart" -f $en.Name) 120000
            $okCode = ($r.code -eq 0 -or $r.code -eq 1605 -or $r.code -eq 3010)
            Write-Host ("    machine {0}: msiexec /x exit {1}{2}" -f $en.DisplayVersion, $r.code, $(if ($okCode) { '' } else { ' (needs admin - skipped)' }))
            if (-not $okCode) { $machineLeft += ("{0} (msiexec exit {1})" -f $en.DisplayVersion, $r.code) }
        }
    }
    $oldUser = @($oldEntries | Where-Object { $_.Hive -eq 'HKCU' })
    foreach ($en in $oldUser) { Write-Host ("    user    {0}: replaced by overwrite install" -f $en.DisplayVersion) }
    if ($oldEntries.Count -eq 0) { Write-Host '    nothing installed' }
    New-Item -ItemType Directory -Force -Path $HelperDir | Out-Null
    if (-not (Test-SamePath $ScriptPath $HelperScript)) { Copy-Item $ScriptPath $HelperScript -Force }

    # 2. extract exact MSI payload (administrative install needs no elevation)
    Write-Host ("[2/6] extract MSI payload: {0}" -f $leaf) -ForegroundColor Cyan
    $stage = Join-Path $env:TEMP ('fluxhub-extract-' + [Guid]::NewGuid().ToString('N').Substring(0, 8))
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    $exLog = Join-Path $stage 'extract.log'
    $ex = Invoke-Proc 'msiexec.exe' ("/a `"{0}`" /qn TARGETDIR=`"{1}`" /l*v `"{2}`"" -f $msiPath, $stage, $exLog) 240000
    $payloadExe = @(Get-ChildItem $stage -Recurse -Filter 'fluxhub.exe' -ErrorAction SilentlyContinue) | Select-Object -First 1
    if ($ex.code -ne 0 -or -not $payloadExe) { throw ("MSI extract failed (exit {0}); log: {1}" -f $ex.code, $exLog) }
    $payloadRoot = $payloadExe.DirectoryName
    $payloadRel = @('fluxhub.exe', 'WebView2Loader.dll', 'tools\mpv\mpv.exe', 'tools\mpv\d3dcompiler_43.dll')
    $missing = @($payloadRel | Where-Object { -not (Test-Path (Join-Path $payloadRoot $_)) })
    Add-Check 'payload-extract' 'MSI payload extracted' ($missing.Count -eq 0) $(if ($missing.Count -eq 0) { $payloadRoot } else { 'missing: ' + ($missing -join ', ') })
    if ($missing.Count -gt 0) { throw 'incomplete MSI payload' }

    # 3. overwrite install into the user-writable directory
    Write-Host ("[3/6] overwrite install -> {0}" -f $InstallDir) -ForegroundColor Cyan
    $newDir = $InstallDir + '.new'
    $oldDir = $InstallDir + '.old'
    $parentDir = Split-Path $InstallDir -Parent
    if (-not (Test-Path $parentDir)) { New-Item -ItemType Directory -Force -Path $parentDir | Out-Null }
    if (Test-Path $newDir) { Remove-Item $newDir -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $newDir | Out-Null
    Copy-Item -Path (Join-Path $payloadRoot '*') -Destination $newDir -Recurse -Force
    $hPayload = (Get-FileHash (Join-Path $payloadRoot 'fluxhub.exe') -Algorithm SHA256).Hash
    $hNew = (Get-FileHash (Join-Path $newDir 'fluxhub.exe') -Algorithm SHA256).Hash
    Add-Check 'staged-hash' 'staged exe == MSI payload' ($hPayload -eq $hNew) ("sha256 {0}..." -f $hNew.Substring(0, 16))
    if ($hPayload -ne $hNew) { throw 'staged copy hash mismatch' }

    $hadOld = Test-Path $InstallDir
    if (Test-Path $oldDir) { Remove-Item $oldDir -Recurse -Force -ErrorAction SilentlyContinue }
    if (Test-Path $oldDir) { throw "cannot clear old backup: $oldDir" }
    if ($hadOld) {
        Move-Item $InstallDir $oldDir -Force
        Write-Host '    previous user folder moved aside'
    }
    try {
        Move-Item $newDir $InstallDir -Force
    } catch {
        if ($hadOld -and (Test-Path $oldDir) -and -not (Test-Path $InstallDir)) { Move-Item $oldDir $InstallDir -Force }
        throw
    }
    $installedExe = Join-Path $InstallDir 'fluxhub.exe'
    $hInst = (Get-FileHash $installedExe -Algorithm SHA256).Hash
    Add-Check 'installed-hash' 'installed exe == MSI payload' ($hInst -eq $hPayload) ("sha256 {0}..." -f $hInst.Substring(0, 16))
    if ($hadOld -and -not $KeepBackup) {
        Remove-Item $oldDir -Recurse -Force -ErrorAction SilentlyContinue
        if (Test-Path $oldDir) { Write-Host ("    backup kept (locked): {0}" -f $oldDir) -ForegroundColor Yellow }
    }
    if ($KeepBackup -and $hadOld) { Write-Host ("    backup kept: {0}" -f $oldDir) -ForegroundColor DarkGray }

    # 4. self-contained helper copy for the uninstaller
    Write-Host '[4/6] copy uninstaller helper' -ForegroundColor Cyan
    if (-not (Test-SamePath $ScriptPath $HelperScript)) { Copy-Item $ScriptPath $HelperScript -Force }
    Add-Check 'helper-script' 'uninstaller helper present' (Test-Path $HelperScript) $HelperScript

    # 5. per-user shortcuts
    Write-Host '[5/6] per-user shortcuts' -ForegroundColor Cyan
    $deskLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'FluxHub.lnk'
    New-FluxShortcut -LnkPath $deskLnk -TargetPath $installedExe -WorkingDirectory $InstallDir -Description 'FluxHub IPTV player'
    $startDir = Join-Path ([Environment]::GetFolderPath('Programs')) 'FluxHub'
    $smLnk = Join-Path $startDir 'FluxHub.lnk'
    New-FluxShortcut -LnkPath $smLnk -TargetPath $installedExe -WorkingDirectory $InstallDir -Description 'FluxHub IPTV player'
    $psExe = Join-Path $env:WINDIR 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $unArgs = '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + $HelperScript + '" -Uninstall'
    $unLnk = Join-Path $startDir 'Uninstall FluxHub.lnk'
    New-FluxShortcut -LnkPath $unLnk -TargetPath $psExe -Arguments $unArgs -WorkingDirectory $HelperDir -Description 'Uninstall FluxHub' -IconPath $installedExe

    $tDesk = Get-LnkTarget $deskLnk
    Add-Check 'desktop-shortcut' 'desktop shortcut -> user exe' (Test-SamePath $tDesk $installedExe) $tDesk
    $tSm = Get-LnkTarget $smLnk
    Add-Check 'startmenu-shortcut' 'start menu shortcut -> user exe' (Test-SamePath $tSm $installedExe) $tSm
    $tUn = Get-LnkTarget $unLnk
    $aUn = Get-LnkArgument $unLnk
    Add-Check 'uninstall-shortcut' 'uninstall shortcut -> helper' ((Test-SamePath $tUn $psExe) -and ($aUn -match '-Uninstall') -and ($aUn -match 'user-install\.ps1')) ($tUn + ' ' + $aUn)

    # 6. user-scope ARP entry (HKCU)
    Write-Host '[6/6] register HKCU Uninstall entry' -ForegroundColor Cyan
    if (-not (Test-Path $ArpKey)) { New-Item -Path $ArpKey -Force | Out-Null }
    $sizeKb = [int][math]::Round(((Get-ChildItem $InstallDir -Recurse -File | Measure-Object Length -Sum).Sum) / 1KB)
    $unStr = 'powershell.exe -NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File "' + $HelperScript + '" -Uninstall'
    $vals = @{
        DisplayName          = 'FluxHub'
        DisplayVersion       = $version
        Publisher            = 'pyq'
        InstallLocation      = ($InstallDir + '\')
        DisplayIcon          = ($installedExe + ',0')
        UninstallString      = $unStr
        QuietUninstallString = $unStr
        InstallDate          = (Get-Date -Format 'yyyyMMdd')
        NoModify             = 1
        NoRepair             = 1
        EstimatedSize        = $sizeKb
        VersionMajor         = $vParts[0]
        VersionMinor         = $vParts[1]
    }
    foreach ($k in $vals.Keys) {
        $type = if ($vals[$k] -is [int]) { 'DWord' } else { 'String' }
        New-ItemProperty -Path $ArpKey -Name $k -Value $vals[$k] -PropertyType $type -Force | Out-Null
    }
    $arp = @(Get-FluxEntries | Where-Object { $_.Hive -eq 'HKCU' })
    $arpOk = ($arp.Count -eq 1 -and $arp[0].DisplayVersion -eq $version -and (Test-SamePath $arp[0].InstallLocation $InstallDir))
    Add-Check 'user-arp' 'HKCU Uninstall entry' $arpOk ("FluxHub {0} -> {1}" -f $(if ($arp.Count -gt 0) { $arp[0].DisplayVersion } else { '' }), $InstallDir)

    Remove-Item $stage -Recurse -Force -ErrorAction SilentlyContinue

    # report
    $reportDir = Split-Path $HelperDir -Parent
    $repoRoot = Split-Path $PSScriptRoot -Parent
    $reportPath = $null
    if (Test-Path (Join-Path $repoRoot 'windows-shell\tauri.conf.json')) { $reportPath = Join-Path $repoRoot 'user-install-report.json' }
    if ($reportPath) {
        $report = [pscustomobject]@{
            mode           = 'user'
            timestamp      = (Get-Date).ToString('yyyy-MM-ddTHH:mm:ssK')
            version        = $version
            msi            = $msiPath
            msiSha256      = (Get-FileHash $msiPath -Algorithm SHA256).Hash
            installDir     = $InstallDir
            exeSha256      = $hInst
            desktopShortcut = $deskLnk
            startMenuShortcut = $smLnk
            uninstallShortcut = $unLnk
            arpKey         = $ArpKey
            machineLeftover = @($machineLeft)
            checks         = @($script:Checks)
            failed         = $script:Failed
        }
        $json = $report | ConvertTo-Json -Depth 5
        [IO.File]::WriteAllText($reportPath, $json, (New-Object System.Text.UTF8Encoding($false)))
        Write-Host ("report  : {0}" -f $reportPath) -ForegroundColor DarkGray
    }

    Write-Host ''
    if ($machineLeft.Count -gt 0) {
        Write-Host ("NOTE machine-wide entry left untouched: {0}" -f ($machineLeft -join '; ')) -ForegroundColor Yellow
        Write-Host '     Old files stay under C:\Program Files\FluxHub; the per-user shortcuts above point to the new build.' -ForegroundColor Yellow
        Write-Host '     Removing that entry needs one elevated run of release.ps1 -Bump none.' -ForegroundColor Yellow
    }
    $verMsg = (Get-Item $installedExe).VersionInfo.FileVersion
    Write-Host ("Installed FluxHub {0} (exe file version {1}) at {2}" -f $version, $verMsg, $InstallDir) -ForegroundColor Green
    if ($script:Failed -eq 0) { Write-Host 'All user-install checks passed.' -ForegroundColor Green } else { Write-Host ("{0} check(s) FAILED." -f $script:Failed) -ForegroundColor Red }
    return $script:Failed
}

# ------------------------------------------------------------ main

if ($MyInvocation.InvocationName -ne '.') {
    if ($Uninstall) {
        $code = Invoke-Uninstall
    } else {
        $code = Invoke-UserInstall
    }
    exit $code
}
