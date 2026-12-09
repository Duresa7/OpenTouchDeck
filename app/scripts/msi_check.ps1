<#
.SYNOPSIS
Proves the Open TouchDeck MSI on a GitHub-hosted Windows runner: either that it installs for the current user and
uninstalls cleanly, or that an older Windows refuses it.

.DESCRIPTION
-Expect install            Checks installation, upgrades, upgrade rollback and full uninstall of a running app.
-Expect refuse-old-windows Runs on a Windows older than Windows 11 (build 22000) and checks the install is refused
                           with the message that names Windows 11, and that nothing was installed.

It writes summary.json and the msiexec logs to -ArtifactDir, with the runner's user name, PC name and profile
folder replaced. It refuses to run outside GitHub Actions: it writes the real per-user registry.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Msi,
    [Parameter(Mandatory)][ValidateSet('install', 'refuse-old-windows')][string]$Expect,
    [Parameter(Mandatory)][string]$ArtifactDir,
    # The version of td-app, such as 2.0.0. Needed for -Expect install.
    [string]$Version,
    # SHA-256 of the td-app.exe the package was built from. Needed for -Expect install.
    [string]$ExeSha256,
    # Released MSI with the startup deletion bug. Needed for -Expect install.
    [string]$PreviousMsi,
    # This build again with a higher patch version, never released: upgrades from this build onward. Needed for -Expect install.
    [string]$NextMsi,
    # The next-version MSI with a deferred failure for the upgrade rollback check. Needed for -Expect install.
    [string]$RollbackMsi
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

if ($env:GITHUB_ACTIONS -ne 'true') { throw 'msi_check.ps1 only runs on a GitHub Actions runner.' }

$productName = 'Open TouchDeck'
$manufacturer = 'Duresa Kadi'
$upgradeCode = '{FA97B489-E1B1-43CA-97AA-6D5FEE4A9836}'
$windows11Build = 22000
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\Open TouchDeck'
$installedExe = Join-Path $installDir 'td-app.exe'
$appKey = 'HKCU:\Software\Open TouchDeck'
$runKey = 'Software\Microsoft\Windows\CurrentVersion\Run'
$approvedKey = 'Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
$appId = 'io.github.duresa7.touchdeck'
$localRoot = Join-Path ([Environment]::GetFolderPath('LocalApplicationData')) $appId
$roamingRoot = Join-Path ([Environment]::GetFolderPath('ApplicationData')) $appId
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Open TouchDeck.lnk'
$newTarget = 'touchdeck:io.github.duresa7.touchdeck:app:brandfetch:api_key'
$legacyTarget = 'app:brandfetch:api_key.touchdeck'
$decoyTarget = 'touchdeck:io.github.duresa7.touchdeck-extra:app:brandfetch:api_key'
$legacyDecoyTarget = 'other-app:api_key.touchdeck'
# Inside the exact prefix, but not an ID the app ever writes.
$unownedDecoyTarget = 'touchdeck:io.github.duresa7.touchdeck:other:brandfetch:api_key'
$credentialBytes = [byte[]](65, 0, 37, 255)

$msiPath = (Resolve-Path -LiteralPath $Msi).Path
$null = New-Item -ItemType Directory -Force -Path $ArtifactDir
$ArtifactDir = (Resolve-Path -LiteralPath $ArtifactDir).Path
$checks = [Collections.Generic.List[string]]::new()

# A run that stops responding leaves no step log (#509). So each phase is printed and flushed as it starts, and
# kept in progress.txt and the step summary; msi_check_watchdog.ps1 samples memory and CPU beside the check.
$checkStarted = [DateTime]::UtcNow
$progressFile = Join-Path $ArtifactDir 'progress.txt'
$watchdogFile = Join-Path $ArtifactDir 'watchdog.txt'
# Each launched app runs in a Job Object with these caps. A passing run peaks far below the memory limit.
$appMemoryLimitMB = 2048
$appCpuPercent = 50
$appJobs = @{}

function Write-Phase([string]$Phase) {
    $line = '{0:HH:mm:ss}Z +{1}s {2}' -f [DateTime]::UtcNow, [int]([DateTime]::UtcNow - $checkStarted).TotalSeconds, $Phase
    Write-Host "phase: $line"
    [Console]::Out.Flush()
    Add-Content -LiteralPath $progressFile -Value $line -Encoding utf8
    if ($env:GITHUB_STEP_SUMMARY) { Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "- $line" -Encoding utf8 }
}

function Assert-That([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw "FAILED: $Message" }
    $checks.Add($Message)
    Write-Host "ok: $Message"
    [Console]::Out.Flush()
}

# Replaces the runner's profile folder, user name and PC name, so no log names an account or a machine.
function Protect-Text([string]$Text) {
    foreach ($pair in @(@($env:USERPROFILE, '%USERPROFILE%'), @($env:USERNAME, '%USERNAME%'), @($env:COMPUTERNAME, '%COMPUTERNAME%'))) {
        if ($pair[0]) { $Text = $Text -ireplace [regex]::Escape($pair[0]), $pair[1] }
    }
    $Text
}

# Each wait has its own limit, well inside the job's, so a hang fails here with evidence instead of the
# runner cancelling the job before the artifacts upload.
$msiexecTimeoutSeconds = 180
$appExitTimeoutSeconds = 30

# Prints and keeps what a stuck wait leaves behind: the processes that matter, with their parents and
# command lines, and the end of the msiexec log if there is one.
function Write-Diagnostics([string]$Name, [string]$Log) {
    $lines = [Collections.Generic.List[string]]::new()
    $lines.Add("Diagnostics for $Name at $([DateTime]::UtcNow.ToString('o'))")
    $lines.Add('Processes (msiexec, td-app):')
    Get-CimInstance Win32_Process -Filter "Name='msiexec.exe' OR Name='td-app.exe'" -ErrorAction SilentlyContinue |
        ForEach-Object { $lines.Add("  $($_.ProcessId) parent $($_.ParentProcessId) started $($_.CreationDate): $($_.CommandLine)") }
    if ($Log -and (Test-Path -LiteralPath $Log)) {
        $lines.Add("Last 80 lines of $(Split-Path -Leaf $Log):")
        Get-Content -LiteralPath $Log -Tail 80 | ForEach-Object { $lines.Add("  $_") }
    }
    $text = Protect-Text ($lines -join "`n")
    Set-Content -LiteralPath (Join-Path $ArtifactDir "diagnostics-$Name.txt") -Value $text -Encoding utf8
    Write-Host $text
}

# Runs msiexec silently with a verbose log. Returns its exit code and the log text; keeps a cleaned copy of
# the log. It waits for msiexec itself, not for every process msiexec leaves behind, and only so long.
function Invoke-Msiexec([string]$Name, [string[]]$Arguments) {
    $log = Join-Path $env:RUNNER_TEMP "msiexec-$Name.log"
    Write-Phase "msiexec ${Name}: start"
    $process = Start-Process -FilePath msiexec.exe -ArgumentList ($Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")) -PassThru
    if (-not $process.WaitForExit($msiexecTimeoutSeconds * 1000)) {
        Write-Diagnostics "msiexec-$Name" $log
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        throw "FAILED: msiexec $Name didn't finish within $msiexecTimeoutSeconds s."
    }
    $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
    Set-Content -LiteralPath (Join-Path $ArtifactDir "$Name.log") -Value (Protect-Text $text) -Encoding utf8
    Write-Phase "msiexec ${Name}: exited with $($process.ExitCode)"
    # The uninstall cleanup writes its steps to the user's temporary folder. Keep each run's copy.
    foreach ($folder in @($env:TEMP, (Join-Path $env:LOCALAPPDATA 'Temp'), (Join-Path $env:SystemRoot 'SystemTemp'), (Join-Path $env:SystemRoot 'Temp')) | Select-Object -Unique) {
        $trace = Join-Path $folder 'OpenTouchDeck-uninstall.log'
        if (Test-Path -LiteralPath $trace) {
            $steps = Protect-Text (Get-Content -LiteralPath $trace -Raw)
            Set-Content -LiteralPath (Join-Path $ArtifactDir "$Name-cleanup.log") -Value $steps -Encoding utf8
            Write-Host "Cleanup steps for $Name ($folder):`n$steps"
            Remove-Item -LiteralPath $trace -Force
        }
    }
    [pscustomobject]@{ ExitCode = $process.ExitCode; Log = $text }
}

function Get-ComProperty([object]$Object, [string]$Name, [object[]]$Arguments) {
    $Object.GetType().InvokeMember($Name, 'GetProperty', $null, $Object, $Arguments)
}
function Invoke-ComMethod([object]$Object, [string]$Name, [object[]]$Arguments) {
    $Object.GetType().InvokeMember($Name, 'InvokeMethod', $null, $Object, $Arguments)
}

# Reads MSI actions keyed by name, with their type or sequence number and their target or condition.
function Read-Actions([object]$Database, [string]$Query) {
    $view = Invoke-ComMethod $Database 'OpenView' @($Query)
    $null = Invoke-ComMethod $view 'Execute' $null
    $rows = @{}
    while ($record = Invoke-ComMethod $view 'Fetch' $null) {
        $rows[(Get-ComProperty $record 'StringData' @(1))] = [pscustomobject]@{
            Number = [int](Get-ComProperty $record 'IntegerData' @(2))
            Text = [string](Get-ComProperty $record 'StringData' @(3))
        }
    }
    $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($view)
    $rows
}

# The package's Property table and the "no elevation needed" bit of its summary, read through Windows Installer.
function Read-Package([string]$Path) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = Invoke-ComMethod $installer 'OpenDatabase' @($Path, 0)
    $view = Invoke-ComMethod $database 'OpenView' @('SELECT `Property`, `Value` FROM `Property`')
    $null = Invoke-ComMethod $view 'Execute' $null
    $properties = @{}
    while ($record = Invoke-ComMethod $view 'Fetch' $null) {
        $properties[(Get-ComProperty $record 'StringData' @(1))] = Get-ComProperty $record 'StringData' @(2)
    }
    # The Upgrade table rows that find an installed copy to replace.
    $view2 = Invoke-ComMethod $database 'OpenView' @('SELECT `UpgradeCode`, `VersionMin`, `VersionMax`, `Attributes`, `ActionProperty` FROM `Upgrade`')
    $null = Invoke-ComMethod $view2 'Execute' $null
    $upgrades = [Collections.Generic.List[object]]::new()
    while ($record = Invoke-ComMethod $view2 'Fetch' $null) {
        $upgrades.Add([pscustomobject]@{
            UpgradeCode    = Get-ComProperty $record 'StringData' @(1)
            VersionMin     = Get-ComProperty $record 'StringData' @(2)
            VersionMax     = Get-ComProperty $record 'StringData' @(3)
            Attributes     = [int](Get-ComProperty $record 'IntegerData' @(4))
            ActionProperty = Get-ComProperty $record 'StringData' @(5)
        })
    }
    $summary = Get-ComProperty $database 'SummaryInformation' @(0)
    # Summary property 15 is the word count: bit 8 marks a package that never asks for elevation.
    $wordCount = [int](Get-ComProperty $summary 'Property' @(15))
    $sequence = Read-Actions $database 'SELECT `Action`, `Sequence`, `Condition` FROM `InstallExecuteSequence`'
    $actions = Read-Actions $database 'SELECT `Action`, `Type`, `Target` FROM `CustomAction`'
    # Let go of the file before msiexec opens it.
    foreach ($object in @($summary, $view2, $view, $database, $installer)) { $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($object) }
    [pscustomobject]@{
        Properties = $properties; Upgrades = $upgrades; NoElevation = [bool]($wordCount -band 8)
        Sequence = $sequence; Actions = $actions
    }
}

# Windows Installer names a product's registry keys by its product code with the digits regrouped.
function ConvertTo-PackedCode([string]$Code) {
    $digits = $Code.Trim('{}').Replace('-', '')
    $order = 7, 6, 5, 4, 3, 2, 1, 0, 11, 10, 9, 8, 15, 14, 13, 12, 17, 16, 19, 18, 21, 20, 23, 22, 25, 24, 27, 26, 29, 28, 31, 30
    -join ($order | ForEach-Object { $digits[$_] })
}

# What Windows Installer says about a product for the current user, and the registry keys it left.
# State 5 is installed and -1 is unknown. AssignmentType 0 is "for the current user" and 1 is "for the whole PC".
function Get-Registration([string]$ProductCode) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $state = [int](Get-ComProperty $installer 'ProductState' @($ProductCode))
    $info = @{}
    if ($state -eq 5) {
        foreach ($name in 'AssignmentType', 'InstalledProductName', 'VersionString', 'Publisher') {
            $info[$name] = [string](Get-ComProperty $installer 'ProductInfo' @($ProductCode, $name))
        }
    }
    $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
    $packed = ConvertTo-PackedCode $ProductCode
    $uninstallRoots = @(
        'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall'
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall'
    )
    $uninstallKeys = @($uninstallRoots | ForEach-Object { "$_\$ProductCode" } | Where-Object { Test-Path -LiteralPath $_ })
    [pscustomobject]@{
        State            = $state
        Info             = $info
        # The uninstall entries Windows keeps for the product, wherever they are.
        UninstallKeys    = $uninstallKeys
        # Windows Installer publishes a product under one of these: the first for a user, the second for the PC.
        PublishedForUser = Test-Path -LiteralPath "HKCU:\Software\Microsoft\Installer\Products\$packed"
        PublishedForPc   = Test-Path -LiteralPath "HKLM:\SOFTWARE\Classes\Installer\Products\$packed"
    }
}

function Add-NativeFixtureMethods {
    Add-Type -TypeDefinition @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;

public static class MsiFixtures
{
    private const int NotFound = 1168;
    private const int Generic = 1;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct Credential
    {
        public int Flags, Type;
        public string Target, Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public int BlobSize;
        public IntPtr Blob;
        public int Persist, AttributeCount;
        public IntPtr Attributes;
        public string Alias, UserName;
    }

    [DllImport("advapi32.dll", EntryPoint = "CredWriteW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CredWrite(ref Credential credential, int flags);
    [DllImport("advapi32.dll", EntryPoint = "CredReadW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CredRead(string target, int type, int flags, out IntPtr credential);
    [DllImport("advapi32.dll", EntryPoint = "CredDeleteW", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CredDelete(string target, int type, int flags);
    [DllImport("advapi32.dll")]
    private static extern void CredFree(IntPtr credential);
    [DllImport("advapi32.dll", EntryPoint = "RegQueryValueExW", CharSet = CharSet.Unicode)]
    private static extern int RegQueryValueEx(SafeRegistryHandle key, string name, IntPtr reserved,
        out int type, [Out] byte[] data, ref int size);
    [DllImport("user32.dll", SetLastError = true)]
    private static extern IntPtr SendMessageTimeout(IntPtr window, uint message, IntPtr wParam, IntPtr lParam,
        uint flags, uint timeout, out IntPtr result);
    private delegate bool EnumWindowsProc(IntPtr window, IntPtr data);
    [DllImport("user32.dll")]
    private static extern bool EnumWindows(EnumWindowsProc proc, IntPtr data);
    [DllImport("user32.dll")]
    private static extern uint GetWindowThreadProcessId(IntPtr window, out uint pid);

    // Sends what Restart Manager sends before it closes an app for an install or uninstall: WM_QUERYENDSESSION to
    // each of the process's top-level windows, then WM_ENDSESSION, both with ENDSESSION_CLOSEAPP. Returns how many
    // windows got the messages.
    [DllImport("user32.dll")]
    private static extern bool IsWindowVisible(IntPtr window);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern int GetWindowText(IntPtr window, System.Text.StringBuilder text, int size);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    private static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string className, string title);
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool ShowWindowAsync(IntPtr window, int command);

    // Process.MainWindowHandle can be winit's event window, which exists before the app window does.
    public static IntPtr FindAppWindow(uint pid, string title)
    {
        var found = IntPtr.Zero;
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner != pid) return true;
            var text = new System.Text.StringBuilder(256);
            GetWindowText(window, text, text.Capacity);
            if (text.ToString() != title) return true;
            found = window;
            return false;
        }, IntPtr.Zero);
        return found;
    }

    public static bool ShowsWindow(uint pid, string title) => IsWindowVisible(FindAppWindow(pid, title));

    public static string HideAppWindow(IntPtr window, bool forceHide = false)
    {
        var taskbar = forceHide ? IntPtr.Zero : FindWindowEx(IntPtr.Zero, IntPtr.Zero, "Shell_TrayWnd", null);
        if (taskbar != IntPtr.Zero && FindWindowEx(taskbar, IntPtr.Zero, "TrayNotifyWnd", null) != IntPtr.Zero)
        {
            if (!PostMessage(window, 0x0010, IntPtr.Zero, IntPtr.Zero)) // WM_CLOSE
                throw new Win32Exception(Marshal.GetLastWin32Error());
            return "closed to the tray";
        }
        if (!ShowWindowAsync(window, 0)) // SW_HIDE
            throw new Win32Exception(Marshal.GetLastWin32Error());
        return "hidden without a notification area";
    }

    public static int EndSession(uint pid)
    {
        var windows = new System.Collections.Generic.List<IntPtr>();
        EnumWindows((window, data) => {
            uint owner;
            GetWindowThreadProcessId(window, out owner);
            if (owner == pid) windows.Add(window);
            return true;
        }, IntPtr.Zero);
        foreach (var window in windows)
        {
            IntPtr agreed;
            if (SendMessageTimeout(window, 0x0011, IntPtr.Zero, (IntPtr)1, 0x0002, 5000, out agreed) != IntPtr.Zero
                && agreed == IntPtr.Zero)
                throw new InvalidOperationException("The app refused WM_QUERYENDSESSION.");
        }
        // A window can close while the app quits, so a failed send here is expected.
        foreach (var window in windows)
        {
            IntPtr ignored;
            SendMessageTimeout(window, 0x0016, (IntPtr)1, (IntPtr)1, 0x0002, 5000, out ignored);
        }
        return windows.Count;
    }

    public static void WriteCredential(string target, byte[] bytes)
    {
        var blob = GCHandle.Alloc(bytes, GCHandleType.Pinned);
        try
        {
            var value = new Credential {
                Type = Generic, Target = target, Blob = blob.AddrOfPinnedObject(),
                BlobSize = bytes.Length, Persist = 2, UserName = "msi-check"
            };
            if (!CredWrite(ref value, 0)) throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        finally { blob.Free(); }
    }

    public static string ReadCredential(string target)
    {
        if (!CredRead(target, Generic, 0, out IntPtr pointer))
        {
            int error = Marshal.GetLastWin32Error();
            if (error == NotFound) return null;
            throw new Win32Exception(error);
        }
        try
        {
            Credential value = Marshal.PtrToStructure<Credential>(pointer);
            var bytes = new byte[value.BlobSize];
            Marshal.Copy(value.Blob, bytes, 0, bytes.Length);
            return Convert.ToBase64String(bytes);
        }
        finally { CredFree(pointer); }
    }

    public static void DeleteCredential(string target)
    {
        if (CredDelete(target, Generic, 0)) return;
        int error = Marshal.GetLastWin32Error();
        if (error != NotFound) throw new Win32Exception(error);
    }

    public static string ReadStartupValue(string path)
    {
        using (RegistryKey key = Registry.CurrentUser.OpenSubKey(path))
        {
            if (key == null) return null;
            int size = 0;
            int status = RegQueryValueEx(key.Handle, "Open TouchDeck", IntPtr.Zero, out int type, null, ref size);
            if (status == 2) return null;
            if (status != 0) throw new Win32Exception(status);
            var bytes = new byte[size];
            status = RegQueryValueEx(key.Handle, "Open TouchDeck", IntPtr.Zero, out type, bytes, ref size);
            if (status != 0) throw new Win32Exception(status);
            return type + ":" + Convert.ToBase64String(bytes, 0, size);
        }
    }
}

// A Job Object around one launched app. It caps the app's committed memory and CPU, so a runaway cannot starve
// the runner. When the app passes the memory limit, the job ends it and LimitHit turns true. Closing the job ends
// whatever is still in it, so a check that dies cannot leave the app running.
public sealed class AppJob : IDisposable
{
    public const int LimitExitCode = 509;
    private const int ExtendedLimitInformation = 9, AssociateCompletionPortInformation = 7, CpuRateControlInformation = 15;
    private const uint ProcessMemoryLimitFlag = 0x100, JobMemoryLimitFlag = 0x200, KillOnJobCloseFlag = 0x2000;
    private const uint ProcessMemoryLimitMessage = 9, JobMemoryLimitMessage = 10, ActiveProcessZeroMessage = 4;

    [StructLayout(LayoutKind.Sequential)]
    private struct BasicLimits
    {
        public long PerProcessUserTimeLimit, PerJobUserTimeLimit;
        public uint LimitFlags;
        public UIntPtr MinimumWorkingSetSize, MaximumWorkingSetSize;
        public uint ActiveProcessLimit;
        public UIntPtr Affinity;
        public uint PriorityClass, SchedulingClass;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct IoCounters { public ulong A, B, C, D, E, F; }
    [StructLayout(LayoutKind.Sequential)]
    private struct ExtendedLimits
    {
        public BasicLimits Basic;
        public IoCounters Io;
        public UIntPtr ProcessMemoryLimit, JobMemoryLimit, PeakProcessMemoryUsed, PeakJobMemoryUsed;
    }
    [StructLayout(LayoutKind.Sequential)]
    private struct CompletionPort { public IntPtr Key, Port; }
    [StructLayout(LayoutKind.Sequential)]
    private struct CpuRate { public uint ControlFlags, Rate; }

    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr CreateJobObject(IntPtr attributes, string name);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool SetInformationJobObject(IntPtr job, int infoClass, IntPtr info, int length);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool QueryInformationJobObject(IntPtr job, int infoClass, IntPtr info, int length, IntPtr returned);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool TerminateJobObject(IntPtr job, uint exitCode);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr OpenProcess(uint access, bool inherit, uint pid);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern IntPtr CreateIoCompletionPort(IntPtr file, IntPtr port, IntPtr key, uint threads);
    [DllImport("kernel32.dll", SetLastError = true)]
    private static extern bool GetQueuedCompletionStatus(IntPtr port, out uint message, out IntPtr key, out IntPtr overlapped, uint timeout);
    [DllImport("kernel32.dll")]
    private static extern bool CloseHandle(IntPtr handle);

    private IntPtr job, port;
    private volatile bool limitHit;
    public bool LimitHit { get { return limitHit; } }

    private static void Set<T>(IntPtr job, int infoClass, T value) where T : struct
    {
        int size = Marshal.SizeOf(typeof(T));
        IntPtr buffer = Marshal.AllocHGlobal(size);
        try
        {
            Marshal.StructureToPtr(value, buffer, false);
            if (!SetInformationJobObject(job, infoClass, buffer, size)) throw new Win32Exception(Marshal.GetLastWin32Error());
        }
        finally { Marshal.FreeHGlobal(buffer); }
    }

    // cpuPercent is of the whole machine, as a hard cap.
    public AppJob(uint pid, long memoryLimit, uint cpuPercent)
    {
        job = CreateJobObject(IntPtr.Zero, null);
        if (job == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
        try
        {
            var limits = new ExtendedLimits();
            limits.Basic.LimitFlags = ProcessMemoryLimitFlag | JobMemoryLimitFlag | KillOnJobCloseFlag;
            limits.ProcessMemoryLimit = limits.JobMemoryLimit = (UIntPtr)(ulong)memoryLimit;
            Set(job, ExtendedLimitInformation, limits);
            // JOB_OBJECT_CPU_RATE_CONTROL_ENABLE | JOB_OBJECT_CPU_RATE_CONTROL_HARD_CAP, in hundredths of a percent.
            Set(job, CpuRateControlInformation, new CpuRate { ControlFlags = 0x1 | 0x4, Rate = cpuPercent * 100 });
            port = CreateIoCompletionPort(new IntPtr(-1), IntPtr.Zero, IntPtr.Zero, 1);
            if (port == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            Set(job, AssociateCompletionPortInformation, new CompletionPort { Key = job, Port = port });
            // PROCESS_SET_QUOTA | PROCESS_TERMINATE
            IntPtr process = OpenProcess(0x0100 | 0x0001, false, pid);
            if (process == IntPtr.Zero) throw new Win32Exception(Marshal.GetLastWin32Error());
            try
            {
                if (!AssignProcessToJobObject(job, process)) throw new Win32Exception(Marshal.GetLastWin32Error());
            }
            finally { CloseHandle(process); }
        }
        catch
        {
            Dispose();
            throw;
        }
        var watch = new System.Threading.Thread(Watch) { IsBackground = true, Name = "msi-check app job" };
        watch.Start();
    }

    private void Watch()
    {
        IntPtr localPort = port, localJob = job;
        uint message;
        IntPtr key, overlapped;
        // Ends when Dispose closes the port.
        while (GetQueuedCompletionStatus(localPort, out message, out key, out overlapped, uint.MaxValue))
        {
            if (message == ProcessMemoryLimitMessage || message == JobMemoryLimitMessage)
            {
                limitHit = true;
                TerminateJobObject(localJob, LimitExitCode);
            }
            else if (message == ActiveProcessZeroMessage) return;
        }
    }

    // The most memory the app ever committed, in bytes.
    public long PeakMemory
    {
        get
        {
            if (job == IntPtr.Zero) return 0;
            int size = Marshal.SizeOf(typeof(ExtendedLimits));
            IntPtr buffer = Marshal.AllocHGlobal(size);
            try
            {
                if (!QueryInformationJobObject(job, ExtendedLimitInformation, buffer, size, IntPtr.Zero))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                var limits = (ExtendedLimits)Marshal.PtrToStructure(buffer, typeof(ExtendedLimits));
                return (long)(ulong)limits.PeakJobMemoryUsed;
            }
            finally { Marshal.FreeHGlobal(buffer); }
        }
    }

    public void Dispose()
    {
        if (job != IntPtr.Zero) { CloseHandle(job); job = IntPtr.Zero; }
        if (port != IntPtr.Zero) { CloseHandle(port); port = IntPtr.Zero; }
    }
}
'@
}

function Start-InstalledApp([string]$Name) {
    $null = New-Item -ItemType Directory -Force -Path $roamingRoot
    Set-Content -LiteralPath (Join-Path $roamingRoot 'app-settings.json') -Value '{"automatic_update_checks":false}'
    $errors = Join-Path $env:RUNNER_TEMP "msi-$Name-stderr.txt"
    Write-Phase "app ${Name}: start"
    $app = Start-Process -FilePath $installedExe -ArgumentList '--packaged' -RedirectStandardError $errors -PassThru
    try {
        try {
            $appJobs[$app.Id] = [AppJob]::new([uint32]$app.Id, [long]$appMemoryLimitMB * 1MB, [uint32]$appCpuPercent)
        } catch {
            Write-Host "::warning::$Name runs without its Job Object limits: $($_.Exception.Message)"
        }
        $deadline = [DateTime]::UtcNow.AddSeconds(60)
        do {
            Start-Sleep -Milliseconds 250
            $app.Refresh()
        } until ($app.HasExited -or $app.MainWindowHandle -ne 0 -or [DateTime]::UtcNow -ge $deadline)
        Write-Phase "app ${Name}: $(if ($app.HasExited) { "exited with $($app.ExitCode)" } elseif ($app.MainWindowHandle -ne 0) { 'has a main window' } else { 'no main window after 60 s' })"
        Assert-That (-not $app.HasExited -and $app.MainWindowHandle -ne 0) "$Name shows its installed app window."
        $run = Get-ItemPropertyValue -LiteralPath "HKCU:\$runKey" -Name $productName
        Assert-That ($run -eq ('"{0}" --packaged' -f $installedExe)) "$Name registers the app Run command on first launch."
        Assert-That (Test-Path -LiteralPath (Join-Path $localRoot 'startup-initialized')) "$Name writes the startup initialization marker."
        $app
    } catch {
        Finish-App $app $Name
        throw
    }
}

# The image section or an antivirus scan can hold the exe briefly after the process exits.
function Remove-LockedFile([string]$Path) {
    $deadline = [DateTime]::UtcNow.AddSeconds(10)
    while ($true) {
        try {
            Remove-Item -LiteralPath $Path -Force -ErrorAction Stop
            return
        } catch {
            if ([DateTime]::UtcNow -ge $deadline) {
                $running = @(Get-Process -Name 'td-app' -ErrorAction SilentlyContinue | ForEach-Object { "$($_.Id) $($_.Path)" })
                throw "$Path is still locked after 10 s. Running td-app processes: $(if ($running) { $running -join '; ' } else { 'none' }). $($_.Exception.Message)"
            }
            Start-Sleep -Milliseconds 250
        }
    }
}

function Finish-App([Diagnostics.Process]$App, [string]$Name) {
    $job = $appJobs[$App.Id]
    if (-not $App.HasExited) {
        Stop-Process -Id $App.Id -Force
        if (-not $App.WaitForExit($appExitTimeoutSeconds * 1000)) {
            Write-Diagnostics "app-exit-$Name" $null
            throw "FAILED: $Name didn't exit within $appExitTimeoutSeconds s of being stopped."
        }
    }
    $limitHit = $false
    if ($job) {
        $peak = [int]($job.PeakMemory / 1MB)
        $limitHit = $job.LimitHit
        $job.Dispose()
        $appJobs.Remove($App.Id)
        $summary.appPeakMemoryMB[$Name] = $peak
        Write-Phase "app ${Name}: ended with $($App.ExitCode), peak commit $peak MB"
    }
    $errors = Join-Path $env:RUNNER_TEMP "msi-$Name-stderr.txt"
    if (Test-Path -LiteralPath $errors) {
        $diagnostic = Protect-Text (Get-Content -LiteralPath $errors -Raw)
        Set-Content -LiteralPath (Join-Path $ArtifactDir "$Name-stderr.txt") -Value $diagnostic
        Write-Host $diagnostic
    }
    if ($limitHit) {
        throw "FAILED: $Name passed the $appMemoryLimitMB MB memory limit, so its Job Object ended it (peak commit $peak MB). The watchdog lines show how it grew."
    }
}

function Set-StartupState([string]$State) {
    if ($State -eq 'missing') {
        foreach ($key in $runKey, $approvedKey) {
            if ($null -ne [MsiFixtures]::ReadStartupValue($key)) {
                Remove-ItemProperty -LiteralPath "HKCU:\$key" -Name $productName
            }
        }
        return
    }
    if (-not (Test-Path -LiteralPath "HKCU:\$approvedKey")) {
        $null = New-Item -Path "HKCU:\$approvedKey" -Force
    }
    $value = if ($State -eq 'enabled') { [byte[]](2,0,0,0,0,0,0,0,0,0,0,0) } else { [byte[]](3,0,0,0,1,2,3,4,5,6,7,8) }
    $null = New-ItemProperty -LiteralPath "HKCU:\$approvedKey" -Name $productName -PropertyType Binary -Value $value -Force
}

function Write-DataFixtures {
    $files = @{}
    foreach ($root in $localRoot, $roamingRoot) {
        foreach ($name in 'layouts', 'editor-drafts-v1', 'assets', 'virtual-device', 'cache/catalog', 'packs', 'logs') {
            $dir = Join-Path $root "$name/msi-check"
            $null = New-Item -ItemType Directory -Force -Path $dir
            $file = Join-Path $dir 'fixture.txt'
            Set-Content -LiteralPath $file -Value "Open TouchDeck fixture in $name"
            $files[$file] = (Get-FileHash -LiteralPath $file).Hash
        }
    }
    $marker = Join-Path $localRoot 'startup-initialized'
    $files[$marker] = (Get-FileHash -LiteralPath $marker).Hash
    $files
}

function Assert-Uninstalled([string]$Name, [string]$Code) {
    $registration = Get-Registration $Code
    Assert-That ($registration.State -eq -1) "$Name removed the Windows Installer product."
    Assert-That (-not $registration.UninstallKeys -and -not $registration.PublishedForUser -and -not $registration.PublishedForPc) "$Name removed the uninstall entry and registration keys."
    Assert-That (-not (Test-Path -LiteralPath $installDir)) "$Name removed the private install folder."
    Assert-That (-not (Test-Path -LiteralPath $appKey)) "$Name removed the installer registry key."
    Assert-That (-not (Test-Path -LiteralPath $shortcut)) "$Name removed the Start menu shortcut."
    Assert-That (-not (Test-Path -LiteralPath $localRoot) -and -not (Test-Path -LiteralPath $roamingRoot)) "$Name left both default app data roots absent."
    Assert-That ($null -eq [MsiFixtures]::ReadStartupValue($runKey)) "$Name left the app Run value absent."
    Assert-That ($null -eq [MsiFixtures]::ReadStartupValue($approvedKey)) "$Name left the app StartupApproved value absent."
    Assert-That ($null -eq [MsiFixtures]::ReadCredential($newTarget)) "$Name left the prefixed credential absent."
    Assert-That ($null -eq [MsiFixtures]::ReadCredential($legacyTarget)) "$Name left the exact legacy credential absent."
}

$windows = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$build = [int]$windows.CurrentBuildNumber
$summary = [ordered]@{
    expect       = $Expect
    msi          = Split-Path -Leaf $msiPath
    msiSha256    = (Get-FileHash -LiteralPath $msiPath -Algorithm SHA256).Hash.ToLowerInvariant()
    windows      = $windows.ProductName
    windowsBuild = $build
    runnerImage  = "$env:ImageOS $env:ImageVersion"
}
Write-Host "Windows: $($windows.ProductName), build $build, runner image $($summary.runnerImage)"
if ($env:GITHUB_STEP_SUMMARY) {
    Add-Content -LiteralPath $env:GITHUB_STEP_SUMMARY -Value "### MSI check progress: $Expect`n" -Encoding utf8
}
# A separate process on the same console, so its samples keep streaming while this script is blocked.
$null = Start-Process -FilePath (Get-Process -Id $PID).Path -NoNewWindow -ArgumentList @(
    '-NoProfile', '-NonInteractive', '-File', "`"$(Join-Path $PSScriptRoot 'msi_check_watchdog.ps1')`"",
    '-ParentId', $PID, '-Trail', "`"$watchdogFile`"", '-Progress', "`"$progressFile`"",
    '-MemoryLimitMB', $appMemoryLimitMB, '-DeadlineSeconds', 540)
Write-Phase 'read the package'

$package = Read-Package $msiPath
$productCode = $package.Properties['ProductCode']
$summary.productCode = $productCode
$summary.productName = $package.Properties['ProductName']
$summary.productVersion = $package.Properties['ProductVersion']

if ($Expect -eq 'refuse-old-windows') {
    Assert-That ($build -lt $windows11Build) "This runner is older than Windows 11: build $build is below $windows11Build."
    $result = Invoke-Msiexec 'install-refused' @('/i', "`"$msiPath`"")
    Assert-That ($result.ExitCode -eq 1603) "msiexec refuses the install with exit code 1603 (got $($result.ExitCode))."
    Assert-That ($result.Log -match 'Open TouchDeck needs Windows 11') 'The log gives the reason: Open TouchDeck needs Windows 11.'
    Assert-That (-not (Test-Path -LiteralPath $installDir)) 'No install folder was created.'
    $registration = Get-Registration $productCode
    Assert-That ($registration.State -eq -1 -and -not $registration.UninstallKeys) 'Windows Installer registered nothing.'
    $summary.refusedExitCode = $result.ExitCode
    $summary.refusedMessage = ([regex]::Match($result.Log, 'Open TouchDeck needs Windows 11[^\r\n]*')).Value
}
else {
    if (-not $Version -or $ExeSha256 -notmatch '^[a-f0-9]{64}$' -or -not $PreviousMsi -or -not $NextMsi -or -not $RollbackMsi) {
        throw '-Expect install needs -Version, -ExeSha256, -PreviousMsi, -NextMsi and -RollbackMsi.'
    }
    $previousPath = (Resolve-Path -LiteralPath $PreviousMsi).Path
    $previous = Read-Package $previousPath
    $previousCode = $previous.Properties['ProductCode']
    Assert-That ($previousCode -ine $productCode -and $previous.Properties['UpgradeCode'] -ieq $upgradeCode) 'The released fixture is a related product with a different ProductCode.'
    Assert-That ($previous.Sequence.RemoveAppRun.Text -ceq 'REMOVE="ALL"' -and
        $previous.Sequence.RemoveAppStartupApproved.Text -ceq 'REMOVE="ALL"') 'The released fixture contains both startup deletions that also run during major upgrades.'
    $summary.previousMsi = Split-Path -Leaf $previousPath
    $summary.previousMsiSha256 = (Get-FileHash -LiteralPath $previousPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $summary.appPeakMemoryMB = [ordered]@{}
    Write-Phase 'compile the native fixtures'
    Add-NativeFixtureMethods
    Assert-That ($build -ge $windows11Build) "This runner counts as Windows 11: build $build is at least $windows11Build."

    # The package itself.
    $numbers = ($Version -split '[-+]')[0]
    Assert-That ($package.Properties['ProductName'] -ceq $productName) "ProductName is '$productName'."
    Assert-That ($package.Properties['Manufacturer'] -ceq $manufacturer) "Manufacturer is '$manufacturer'."
    Assert-That ($package.Properties['ProductVersion'] -ceq $numbers) "ProductVersion is $numbers, the program's version."
    Assert-That ($package.Properties['UpgradeCode'] -ieq $upgradeCode) 'UpgradeCode is the committed one.'
    # 0x200 is msidbUpgradeAttributesVersionMaxInclusive: an installed copy of this same MSI version is replaced too,
    # so the final 2.0.0 replaces 2.0.0-preview.1, which also installs as 2.0.0.
    $replaces = @($package.Upgrades | Where-Object {
            $_.UpgradeCode -ieq $upgradeCode -and $_.VersionMax -ceq $numbers -and ($_.Attributes -band 0x200) -and $_.ActionProperty -ceq 'WIX_UPGRADE_DETECTED'
        })
    Assert-That ($replaces.Count -eq 1) "The package replaces an installed copy up to and including version $numbers."
    Assert-That (-not $package.Properties.ContainsKey('ALLUSERS')) 'The package sets no ALLUSERS: it installs for the current user.'
    Assert-That $package.NoElevation 'The package is marked as never needing elevation.'
    Assert-That (-not (Test-Path -LiteralPath $installDir)) 'The install folder does not exist before the install.'
    Assert-That ($package.Properties['ARPHELPLINK'] -ceq 'https://github.com/Duresa7/OpenTouchDeck/issues') 'Installed apps links to the project issue tracker.'
    Assert-That ($package.Properties['ARPNOREPAIR'] -ceq '1') 'Installed apps hides Repair.'
    $sequence = $package.Sequence
    Assert-That (-not $package.Actions.ContainsKey('FailUpgrade')) 'The release MSI has no injected failure action.'
    $fullRemove = 'REMOVE~="ALL" AND NOT UPGRADINGPRODUCTCODE'
    Assert-That ($sequence.RemoveAppRun.Text -ceq $fullRemove -and $sequence.RemoveAppStartupApproved.Text -ceq $fullRemove) 'Outgoing startup actions run only on a full uninstall.'
    $cleanup = $sequence.UninstallCleanup
    Assert-That ($cleanup.Text -ceq "Installed AND $fullRemove AND TD_INSTALLED_EXE" -and
        $sequence.InstallInitialize.Number -lt $cleanup.Number -and $cleanup.Number -lt $sequence.RemoveFiles.Number -and
        $package.Actions.UninstallCleanup.Number -eq (0x400 + 18) -and
        $package.Actions.UninstallCleanup.Text -ceq '--uninstall-cleanup') 'The installed-exe cleanup is checked, deferred and impersonated before RemoveFiles.'
    Assert-That ($sequence.FindRelatedProducts.Number -lt $sequence.SnapshotStartup.Number -and
        $sequence.SnapshotStartup.Number -lt $sequence.InstallInitialize.Number -and
        $sequence.InstallInitialize.Number -lt $sequence.RemoveExistingProducts.Number -and
        $sequence.RemoveExistingProducts.Number -lt $sequence.RollbackStartup.Number -and
        $sequence.RollbackStartup.Number -lt $sequence.InstallFiles.Number -and
        $sequence.InstallFiles.Number -lt $sequence.RestoreStartup.Number -and
        $sequence.RestoreStartup.Number -lt $sequence.InstallFinalize.Number -and
        $sequence.InstallFinalize.Number -lt $sequence.ForgetStartup.Number -and
        $sequence.ForgetStartup.Number -lt $sequence.RestartUpdatedApp.Number -and
        $sequence.SnapshotStartup.Text -ceq 'WIX_UPGRADE_DETECTED AND NOT Installed' -and
        $sequence.RollbackStartup.Text -ceq $sequence.SnapshotStartup.Text -and
        $sequence.RestoreStartup.Text -ceq $sequence.SnapshotStartup.Text -and
        $sequence.ForgetStartup.Text -ceq $sequence.SnapshotStartup.Text -and
        $sequence.ForgetStartupOnError.Number -eq -3 -and
        $sequence.ForgetStartupOnError.Text -ceq $sequence.SnapshotStartup.Text -and
        $package.Actions.ForgetStartupOnError.Number -eq (0x40 + 2) -and
        $package.Actions.SnapshotStartup.Number -eq 2 -and
        $package.Actions.RollbackStartup.Number -eq (0x500 + 2) -and
        $package.Actions.RestoreStartup.Number -eq (0x400 + 2) -and
        $package.Actions.ForgetStartup.Number -eq (0x40 + 2)) 'The MSI removes the old product inside the transaction and retains the startup snapshot until commit or rollback.'

    # Beside Open TouchDeck 1.x: refuse, and leave its folder alone.
    $null = New-Item -ItemType Directory -Force -Path $installDir
    $marker = Join-Path $installDir 'Uninstall Open TouchDeck.exe'
    Set-Content -LiteralPath $marker -Value 'stand-in for the Open TouchDeck 1.x uninstaller'
    $result = Invoke-Msiexec 'install-beside-1x' @('/i', "`"$msiPath`"")
    Assert-That ($result.ExitCode -eq 1603) "With Open TouchDeck 1.x in the folder, msiexec refuses with exit code 1603 (got $($result.ExitCode))."
    Assert-That ($result.Log -match 'Open TouchDeck 1\.x is installed on this PC') 'The log gives the reason: Open TouchDeck 1.x is installed.'
    Assert-That ((Test-Path -LiteralPath $marker) -and -not (Test-Path -LiteralPath $installedExe)) 'The 1.x folder is untouched.'
    Remove-Item -LiteralPath $installDir -Recurse -Force

    # Install.
    $result = Invoke-Msiexec 'install' @('/i', "`"$msiPath`"")
    Assert-That ($result.ExitCode -eq 0) "msiexec installs with exit code 0 (got $($result.ExitCode))."
    Assert-That (Test-Path -LiteralPath $installedExe) 'td-app.exe is in %LOCALAPPDATA%\Programs\Open TouchDeck.'
    $installedHash = (Get-FileHash -LiteralPath $installedExe -Algorithm SHA256).Hash.ToLowerInvariant()
    Assert-That ($installedHash -eq $ExeSha256) 'The installed td-app.exe is byte for byte the built one.'
    & (Join-Path $PSScriptRoot 'check_exe.ps1') -Path $installedExe -Subsystem gui -Version $Version | Out-Host
    & (Join-Path $PSScriptRoot 'check_imports.ps1') -Path $installedExe | Out-Host
    Assert-That $true 'The installed program needs no Visual C++ runtime DLL.'
    Assert-That $true "The installed program carries ProductName '$productName', version $Version and the GUI subsystem."
    $registration = Get-Registration $productCode
    Assert-That ($registration.State -eq 5) 'Windows Installer lists the product as installed.'
    Assert-That ($registration.Info['AssignmentType'] -eq '0') 'It is installed for the current user, not for the whole PC (AssignmentType 0).'
    Assert-That ($registration.Info['InstalledProductName'] -ceq $productName -and $registration.Info['VersionString'] -ceq $numbers) "It is listed as '$productName' $numbers."
    Assert-That ($registration.Info['Publisher'] -ceq $manufacturer) "Its publisher is '$manufacturer'."
    Assert-That ((Get-ItemProperty -LiteralPath $appKey).InstallFolder.TrimEnd('\') -ieq $installDir) 'The component registered its install folder under HKCU.'
    $summary.installExitCode = $result.ExitCode
    $summary.installedExeSha256 = $installedHash
    $summary.assignmentType = $registration.Info['AssignmentType']
    # Recorded, not asserted: where Windows keeps these keys is its own business.
    $summary.uninstallKeys = @($registration.UninstallKeys | ForEach-Object { $_.Replace($productCode, '{ProductCode}') })
    $summary.publishedForUser = $registration.PublishedForUser
    $summary.publishedForPc = $registration.PublishedForPc

    Assert-That (Test-Path -LiteralPath $shortcut) 'The per-user Start menu shortcut exists.'
    Write-Phase 'read the shortcut through the shell'
    $shell = New-Object -ComObject Shell.Application
    $folder = $shell.Namespace((Split-Path $shortcut))
    $item = $folder.ParseName((Split-Path -Leaf $shortcut))
    Assert-That ($item.ExtendedProperty('System.AppUserModel.ID') -ceq 'io.github.duresa7.touchdeck') 'The shortcut carries the app AUMID.'
    Remove-Item Env:TOUCHDECK_APP_DATA_DIR, Env:TOUCHDECK_CONFIG_DIR -ErrorAction SilentlyContinue
    # Hosted runners have no guaranteed OpenGL device. Exercise the real winit window
    # with Slint's shipped software renderer.
    $env:SLINT_BACKEND = 'winit-software'
    $expectedCredential = [Convert]::ToBase64String($credentialBytes)
    $siblingFiles = foreach ($root in $localRoot, $roamingRoot) {
        $sibling = "$root-msi-decoy"
        $null = New-Item -ItemType Directory -Force -Path $sibling
        $file = Join-Path $sibling 'keep.txt'
        Set-Content -LiteralPath $file -Value 'Keep this directory'
        $file
    }
    $outside = Join-Path $env:RUNNER_TEMP 'msi-junction-decoy'
    $null = New-Item -ItemType Directory -Force -Path $outside
    $sentinel = Join-Path $outside 'keep.txt'
    Set-Content -LiteralPath $sentinel -Value 'Keep the junction target'
    $decoyRun = 'Open TouchDeck MSI decoy'
    foreach ($name in 'session-end', 'session-end-hidden') {
        if ($name -eq 'session-end-hidden') {
            # Skip the one-time close notice so WM_CLOSE takes the normal close-to-tray path.
            Set-Content -LiteralPath (Join-Path $localRoot 'window.json') -Value '{"close_notice_shown":true}'
        }
        $app = Start-InstalledApp $name
        try {
            $pidOfApp = [uint32]$app.Id
            $deadline = [DateTime]::UtcNow.AddSeconds(30)
            while (-not [MsiFixtures]::ShowsWindow($pidOfApp, $productName) -and [DateTime]::UtcNow -lt $deadline) {
                Start-Sleep -Milliseconds 100
            }
            Assert-That ([MsiFixtures]::ShowsWindow($pidOfApp, $productName)) "$name shows its Open TouchDeck window."
            Assert-That ($app.WaitForInputIdle(10000)) "$name finishes starting up."
            if ($name -eq 'session-end-hidden') {
                Write-Phase "app ${name}: hide the window"
                $window = [MsiFixtures]::FindAppWindow($pidOfApp, $productName)
                $summary.sessionEndHiddenMode = [MsiFixtures]::HideAppWindow($window)
                $deadline = [DateTime]::UtcNow.AddSeconds(10)
                while (-not $app.HasExited -and [MsiFixtures]::ShowsWindow($pidOfApp, $productName) -and [DateTime]::UtcNow -lt $deadline) {
                    Start-Sleep -Milliseconds 100
                }
                # Hiding can be the first step of a quit, so give a quitting app time to exit.
                Start-Sleep -Milliseconds 1000
                if ($app.HasExited) {
                    # The shell had a taskbar but the app found no working notification area, so
                    # WM_CLOSE quit it. Start again and hide the window directly instead.
                    $summary.sessionEndHiddenFallback = "WM_CLOSE ended the app (exit code $($app.ExitCode)); used SW_HIDE"
                    Write-Host "::warning::session-end-hidden: $($summary.sessionEndHiddenFallback)"
                    Finish-App $app $name
                    $app = Start-InstalledApp "$name-sw-hide"
                    $pidOfApp = [uint32]$app.Id
                    $deadline = [DateTime]::UtcNow.AddSeconds(30)
                    while (-not [MsiFixtures]::ShowsWindow($pidOfApp, $productName) -and [DateTime]::UtcNow -lt $deadline) {
                        Start-Sleep -Milliseconds 100
                    }
                    Assert-That ($app.WaitForInputIdle(10000) -and [MsiFixtures]::ShowsWindow($pidOfApp, $productName)) "$name-sw-hide shows its window."
                    $window = [MsiFixtures]::FindAppWindow($pidOfApp, $productName)
                    $summary.sessionEndHiddenMode = [MsiFixtures]::HideAppWindow($window, $true)
                    $deadline = [DateTime]::UtcNow.AddSeconds(10)
                    while (-not $app.HasExited -and [MsiFixtures]::ShowsWindow($pidOfApp, $productName) -and [DateTime]::UtcNow -lt $deadline) {
                        Start-Sleep -Milliseconds 100
                    }
                    Start-Sleep -Milliseconds 1000
                }
                Assert-That (-not $app.HasExited) "The app is still running after it was $($summary.sessionEndHiddenMode)."
                Assert-That (-not $app.HasExited -and -not [MsiFixtures]::ShowsWindow($pidOfApp, $productName) -and
                    [MsiFixtures]::FindAppWindow($pidOfApp, $productName) -eq $window) "The app is $($summary.sessionEndHiddenMode) and still owns the same window."
            }
            Write-Phase "app ${name}: send the session-end messages"
            Assert-That ([MsiFixtures]::EndSession($pidOfApp) -gt 0) "$name has top-level windows for the session-end messages."
            # Exit code 0 holds in both states: WM_ENDSESSION runs session_end's quit hook, which
            # saves and quits the event loop, so run() returns Ok and main returns ExitCode::SUCCESS.
            Assert-That ($app.WaitForExit(5000) -and $app.ExitCode -eq 0) "$name exits cleanly within 5 s of the session-end messages (exit code $(if ($app.HasExited) { $app.ExitCode } else { 'none' }))."
        } finally {
            Finish-App $app $name
        }
    }
    $app = Start-InstalledApp 'fresh-install'
    try {
        # Leave the window visible to exercise Restart Manager during a normal uninstall.
        $null = Write-DataFixtures
        $junction = Join-Path $localRoot 'msi-check-junction'
        $null = New-Item -ItemType Junction -Path $junction -Target $outside
        Assert-That ((Get-Content -LiteralPath (Join-Path $junction 'keep.txt') -Raw).Trim() -ceq 'Keep the junction target') 'The junction reaches the outside sentinel before uninstall.'
        Set-StartupState 'enabled'
        $null = New-ItemProperty -LiteralPath "HKCU:\$runKey" -Name $decoyRun -PropertyType String -Value 'msi-check' -Force
        foreach ($target in $newTarget, $legacyTarget, $decoyTarget, $legacyDecoyTarget, $unownedDecoyTarget) {
            [MsiFixtures]::WriteCredential($target, $credentialBytes)
            Assert-That ([MsiFixtures]::ReadCredential($target) -ceq $expectedCredential) 'Credential Manager can read the exact seeded bytes.'
        }
        Assert-That (-not $app.HasExited) 'The app is still running when silent uninstall starts.'
        $result = Invoke-Msiexec 'uninstall' @('/x', $productCode)
        Assert-That ($result.ExitCode -eq 0) "msiexec uninstalls the running app with exit code 0 (got $($result.ExitCode))."
        Assert-That ($result.Log -match 'CustomActionSchedule\(Action=UninstallCleanup,') 'The MSI ran the deferred cleanup action.'
        Assert-That ($app.WaitForExit($appExitTimeoutSeconds * 1000)) 'Uninstall closed the running app.'
        Assert-Uninstalled 'Full uninstall' $productCode
        Assert-That (Test-Path -LiteralPath (Split-Path $installDir)) 'The shared Programs folder is intact.'
        foreach ($file in $siblingFiles) {
            Assert-That ((Get-Content -LiteralPath $file -Raw).Trim() -ceq 'Keep this directory') 'The sibling data folder and its sentinel are intact.'
        }
        Assert-That ((Get-Content -LiteralPath $sentinel -Raw).Trim() -ceq 'Keep the junction target') 'The outside junction target and its sentinel are intact.'
        Assert-That ([MsiFixtures]::ReadCredential($decoyTarget) -ceq $expectedCredential) 'The near-miss prefixed credential is intact.'
        Assert-That ([MsiFixtures]::ReadCredential($legacyDecoyTarget) -ceq $expectedCredential) 'The near-miss legacy-suffix credential is intact.'
        Assert-That ([MsiFixtures]::ReadCredential($unownedDecoyTarget) -ceq $expectedCredential) 'A credential inside the prefix with an ID the app never writes is intact.'
        Assert-That ((Get-ItemPropertyValue -LiteralPath "HKCU:\$runKey" -Name $decoyRun) -ceq 'msi-check') 'The unrelated Run value is intact.'
        $summary.uninstallExitCode = $result.ExitCode
    } finally {
        Finish-App $app 'fresh-install'
        [MsiFixtures]::DeleteCredential($decoyTarget)
        [MsiFixtures]::DeleteCredential($legacyDecoyTarget)
        [MsiFixtures]::DeleteCredential($unownedDecoyTarget)
        Remove-ItemProperty -LiteralPath "HKCU:\$runKey" -Name $decoyRun -ErrorAction SilentlyContinue
    }

    $result = Invoke-Msiexec 'install-never-launched' @('/i', ('"{0}"' -f $msiPath))
    Assert-That ($result.ExitCode -eq 0) 'The current MSI installs again.'
    $result = Invoke-Msiexec 'uninstall-never-launched' @('/x', $productCode)
    Assert-That ($result.ExitCode -eq 0) 'Uninstall succeeds when the app never created data or startup values.'
    Assert-Uninstalled 'Never-launched uninstall' $productCode

    # With td-app.exe gone, the cleanup action is skipped (docs/packaging.md): uninstall
    # succeeds and keeps the data and keys, which the user can remove by hand.
    $result = Invoke-Msiexec 'install-exe-missing' @('/i', ('"{0}"' -f $msiPath))
    Assert-That ($result.ExitCode -eq 0) 'The current MSI installs for the missing-program case.'
    $app = Start-InstalledApp 'exe-missing'
    Finish-App $app 'exe-missing'
    $files = Write-DataFixtures
    [MsiFixtures]::WriteCredential($newTarget, $credentialBytes)
    Remove-LockedFile $installedExe
    $result = Invoke-Msiexec 'uninstall-exe-missing' @('/x', $productCode)
    Assert-That ($result.ExitCode -eq 0) "Uninstall succeeds with td-app.exe missing (got $($result.ExitCode))."
    Assert-That ((Get-Registration $productCode).State -eq -1) 'Uninstall with td-app.exe missing removed the product.'
    Assert-That ($result.Log -notmatch 'CustomActionSchedule\(Action=UninstallCleanup,') 'The cleanup action was skipped with td-app.exe missing.'
    foreach ($file in $files.GetEnumerator()) {
        Assert-That ((Test-Path -LiteralPath $file.Key) -and
            (Get-FileHash -LiteralPath $file.Key).Hash -ceq $file.Value) 'Skipped cleanup kept a seeded app data file byte for byte.'
    }
    Assert-That ([MsiFixtures]::ReadCredential($newTarget) -ceq $expectedCredential) 'Skipped cleanup kept the seeded credential.'
    Remove-Item -LiteralPath $localRoot, $roamingRoot -Recurse -Force -ErrorAction SilentlyContinue
    [MsiFixtures]::DeleteCredential($newTarget)
    Set-StartupState 'missing'

    # From this build onward the outgoing product runs this package's own conditions. Upgrade
    # to the same binaries packaged with a higher patch version: nothing may be cleaned up.
    $nextPath = (Resolve-Path -LiteralPath $NextMsi).Path
    $nextPackage = Read-Package $nextPath
    $nextCode = $nextPackage.Properties['ProductCode']
    Assert-That ($nextCode -ine $productCode) 'The next-version fixture is a related product with its own ProductCode.'
    $rollbackPath = (Resolve-Path -LiteralPath $RollbackMsi).Path
    $rollbackPackage = Read-Package $rollbackPath
    $rollbackCode = $rollbackPackage.Properties['ProductCode']
    $rollbackSequence = $rollbackPackage.Sequence
    Assert-That ($rollbackCode -ine $nextCode -and $rollbackCode -ine $productCode -and
        $rollbackCode -ine $previousCode -and $rollbackPackage.Properties['UpgradeCode'] -ieq $upgradeCode -and
        $rollbackPackage.Properties['ProductVersion'] -eq $nextPackage.Properties['ProductVersion']) 'The rollback fixture is a next-version upgrade with its own ProductCode.'
    Assert-That ($rollbackPackage.Actions.FailUpgrade.Number -eq (0x400 + 34) -and
        $rollbackSequence.FailUpgrade.Text -ceq 'WIX_UPGRADE_DETECTED AND NOT Installed' -and
        $rollbackSequence.RemoveExistingProducts.Number -lt $rollbackSequence.PublishProduct.Number -and
        $rollbackSequence.PublishProduct.Number -lt $rollbackSequence.FailUpgrade.Number -and
        $rollbackSequence.FailUpgrade.Number -lt $rollbackSequence.RestoreStartup.Number) 'The rollback fixture fails after old-product removal and new-product registration, before forward startup restore.'
    $result = Invoke-Msiexec 'install-current-before-next' @('/i', ('"{0}"' -f $msiPath))
    Assert-That ($result.ExitCode -eq 0) 'The current MSI installs before the upgrade to the next version.'
    $app = Start-InstalledApp 'current-before-next'
    Finish-App $app 'current-before-next'
    Set-StartupState 'enabled'
    $beforeRun = [MsiFixtures]::ReadStartupValue($runKey)
    $beforeApproved = [MsiFixtures]::ReadStartupValue($approvedKey)
    $files = Write-DataFixtures
    [MsiFixtures]::WriteCredential($newTarget, $credentialBytes)
    $result = Invoke-Msiexec 'upgrade-to-next' @('/i', ('"{0}"' -f $nextPath))
    Assert-That ($result.ExitCode -eq 0) "The upgrade from this build to the next version succeeds (got $($result.ExitCode))."
    Assert-That (-not (Test-Path -LiteralPath (Join-Path $env:TEMP "OpenTouchDeck-$nextCode.startup"))) 'The upgrade to the next version deleted its startup snapshot.'
    Assert-That ((Get-Registration $productCode).State -eq -1 -and (Get-Registration $nextCode).State -eq 5) 'The next version replaces this build.'
    Assert-That ($result.Log -notmatch 'CustomActionSchedule\(Action=UninstallCleanup,') 'The outgoing build did not run its cleanup action during the upgrade.'
    Assert-That ([MsiFixtures]::ReadStartupValue($runKey) -ceq $beforeRun) 'The upgrade to the next version preserves the exact Run value.'
    Assert-That ([MsiFixtures]::ReadStartupValue($approvedKey) -ceq $beforeApproved) 'The upgrade to the next version preserves the exact StartupApproved value.'
    foreach ($file in $files.GetEnumerator()) {
        Assert-That ((Test-Path -LiteralPath $file.Key) -and
            (Get-FileHash -LiteralPath $file.Key).Hash -ceq $file.Value) 'The upgrade to the next version preserves a seeded app data file byte for byte.'
    }
    Assert-That ([MsiFixtures]::ReadCredential($newTarget) -ceq $expectedCredential) 'The upgrade to the next version preserves the seeded credential.'
    $result = Invoke-Msiexec 'uninstall-next' @('/x', $nextCode)
    Assert-That ($result.ExitCode -eq 0) 'Uninstall succeeds after the upgrade to the next version.'
    Assert-Uninstalled 'Uninstall after the upgrade to the next version' $nextCode

    # Without the bridge, the outgoing MSI removes Run and StartupApproved. The enabled
    # and disabled cases below fail on their raw registry comparisons, before the new app starts.
    foreach ($state in 'enabled', 'disabled', 'missing') {
        $result = Invoke-Msiexec "install-previous-$state" @('/i', ('"{0}"' -f $previousPath))
        Assert-That ($result.ExitCode -eq 0 -and (Get-Registration $previousCode).State -eq 5) "The released MSI installs for the $state upgrade case."
        $app = Start-InstalledApp "previous-$state"
        Finish-App $app "previous-$state"
        Set-StartupState $state
        $beforeRun = [MsiFixtures]::ReadStartupValue($runKey)
        $beforeApproved = [MsiFixtures]::ReadStartupValue($approvedKey)
        $files = Write-DataFixtures
        foreach ($target in $newTarget, $legacyTarget) {
            [MsiFixtures]::WriteCredential($target, $credentialBytes)
        }
        if ($state -eq 'enabled') {
            # The released package deletes startup values during removal. Use it as the rollback
            # target so the rollback has to restore those values as well as a different executable.
            $previousExeHash = (Get-FileHash -LiteralPath $installedExe).Hash
            Assert-That ($previousExeHash -ine $ExeSha256 -and $beforeRun -and $beforeApproved) 'The rollback starts with the released executable and both startup values.'
            $failed = Invoke-Msiexec 'upgrade-rollback' @('/i', ('"{0}"' -f $rollbackPath))
            $summary.rollbackExitCode = $failed.ExitCode
            Assert-That ($failed.ExitCode -eq 1603) "The rollback fixture fails the upgrade with exit code 1603 (got $($failed.ExitCode))."
            # The "Action ended ... RemoveExistingProducts" line is logged while the script is
            # generated, so it says nothing about the removal. The nested uninstall's own deferred
            # startup deletion is logged only when the old product is actually being removed.
            $removed = [regex]::Match($failed.Log, 'CustomActionSchedule\(Action=RemoveAppRun,')
            $injected = [regex]::Match($failed.Log, 'CustomAction FailUpgrade returned actual error code 77\b')
            Assert-That ($removed.Success -and $injected.Success -and $removed.Index -lt $injected.Index) 'The old product ran its removal before the injected failure.'
            $snapshot = Join-Path $env:TEMP "OpenTouchDeck-$rollbackCode.startup"
            Assert-That (-not (Test-Path -LiteralPath $snapshot)) 'The failed upgrade left no startup snapshot behind.'
            Assert-That ($failed.Log -match 'Action start [^\r\n]*: ForgetStartupOnError\.') 'The error exit forgets the startup snapshot.'
            Assert-That ($failed.Log -match 'CustomActionSchedule\(Action=RemoveAppRun,' -and
                $failed.Log -match 'CustomActionSchedule\(Action=RemoveAppStartupApproved,') 'The old product ran both startup deletions.'
            Assert-That ($failed.Log -match 'CustomActionRollback\(Action=RollbackStartup,') 'Windows Installer ran the startup rollback action.'
            $old = Get-Registration $previousCode
            $rejected = Get-Registration $rollbackCode
            Assert-That ($old.State -eq 5 -and $old.Info['AssignmentType'] -eq '0' -and
                $old.Info['VersionString'] -ceq $previous.Properties['ProductVersion'] -and $rejected.State -eq -1 -and
                -not $rejected.UninstallKeys -and -not $rejected.PublishedForUser -and -not $rejected.PublishedForPc) 'Rollback restored the old per-user product registration and removed the failed product registration.'
            Assert-That ((Get-FileHash -LiteralPath $installedExe).Hash -ceq $previousExeHash) 'Rollback restored the old executable byte for byte.'
            Assert-That (Test-Path -LiteralPath $shortcut) 'Rollback restored the Start menu shortcut.'
            $restoredLink = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
            $restoredItem = $shell.Namespace((Split-Path $shortcut)).ParseName((Split-Path -Leaf $shortcut))
            Assert-That ($restoredLink.TargetPath -ieq $installedExe -and $restoredLink.Arguments -ceq '--packaged' -and
                $restoredItem.ExtendedProperty('System.AppUserModel.ID') -ceq $appId) 'The restored shortcut targets the old executable with its packaged argument and AUMID.'
            Assert-That ([MsiFixtures]::ReadStartupValue($runKey) -ceq $beforeRun -and
                [MsiFixtures]::ReadStartupValue($approvedKey) -ceq $beforeApproved) 'Rollback restored both startup values byte for byte.'
            foreach ($file in $files.GetEnumerator()) {
                Assert-That ((Test-Path -LiteralPath $file.Key) -and
                    (Get-FileHash -LiteralPath $file.Key).Hash -ceq $file.Value) 'Rollback preserved a seeded app data file byte for byte.'
            }
            foreach ($target in $newTarget, $legacyTarget) {
                Assert-That ([MsiFixtures]::ReadCredential($target) -ceq $expectedCredential) 'Rollback preserved the exact seeded credential bytes.'
            }
        }
        $result = Invoke-Msiexec "upgrade-$state" @('/i', ('"{0}"' -f $msiPath))
        Assert-That ($result.ExitCode -eq 0) "The $state upgrade succeeds."
        Assert-That ($result.Log -notmatch 'Action start [^\r\n]*: ForgetStartupOnError\.') "The $state upgrade does not run the error-exit snapshot cleanup."
        Assert-That (-not (Test-Path -LiteralPath (Join-Path $env:TEMP "OpenTouchDeck-$productCode.startup"))) "The $state upgrade deleted its startup snapshot."
        Assert-That ((Get-Registration $previousCode).State -eq -1 -and (Get-Registration $productCode).State -eq 5) 'The new registration replaces the previous product.'
        Assert-That ((Get-FileHash -LiteralPath $installedExe).Hash -ieq $ExeSha256 -and (Test-Path -LiteralPath $shortcut)) 'The upgrade installed the new executable and shortcut.'
        Assert-That (-not (Get-Process -Name 'td-app' -ErrorAction SilentlyContinue)) 'The new app has not started during the upgrade.'
        Assert-That ([MsiFixtures]::ReadStartupValue($runKey) -ceq $beforeRun) "The $state upgrade preserves the exact Run value presence, type and bytes."
        Assert-That ([MsiFixtures]::ReadStartupValue($approvedKey) -ceq $beforeApproved) "The $state upgrade preserves the exact StartupApproved presence, type and bytes."
        foreach ($file in $files.GetEnumerator()) {
            Assert-That ((Test-Path -LiteralPath $file.Key) -and
                (Get-FileHash -LiteralPath $file.Key).Hash -ceq $file.Value) 'The upgrade preserves a seeded app data file byte for byte.'
        }
        foreach ($target in $newTarget, $legacyTarget) {
            Assert-That ([MsiFixtures]::ReadCredential($target) -ceq $expectedCredential) 'The upgrade preserves the exact seeded credential bytes.'
        }
        $result = Invoke-Msiexec "uninstall-after-upgrade-$state" @('/x', $productCode)
        Assert-That ($result.ExitCode -eq 0) "Uninstall succeeds after the $state upgrade."
        Assert-Uninstalled "Uninstall after the $state upgrade" $productCode
    }
}

Write-Phase 'all checks passed'
$summary.checks = $checks
$json = $summary | ConvertTo-Json -Depth 4
Set-Content -LiteralPath (Join-Path $ArtifactDir 'summary.json') -Value $json -Encoding utf8
Write-Host $json
if ($env:GITHUB_STEP_SUMMARY) {
    $lines = @("### MSI check: $Expect", '', "$($windows.ProductName), build $build, runner image $($summary.runnerImage)", '') + ($checks | ForEach-Object { "- $_" })
    $lines -join "`n" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
}
