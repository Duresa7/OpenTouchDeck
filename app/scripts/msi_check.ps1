<#
.SYNOPSIS
Proves the Open TouchDeck MSI on a GitHub-hosted Windows runner: either that it installs for the current user and
uninstalls cleanly, or that an older Windows refuses it.

.DESCRIPTION
-Expect install            Checks the package's properties, that it refuses to install beside Open TouchDeck 1.x,
                           installs it silently, checks the installed program and the per-user registration, then
                           uninstalls it and checks nothing is left.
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
    [string]$ExeSha256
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

$msiPath = (Resolve-Path -LiteralPath $Msi).Path
$null = New-Item -ItemType Directory -Force -Path $ArtifactDir
$ArtifactDir = (Resolve-Path -LiteralPath $ArtifactDir).Path
$checks = [Collections.Generic.List[string]]::new()

function Assert-That([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw "FAILED: $Message" }
    $checks.Add($Message)
    Write-Host "ok: $Message"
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
    $process = Start-Process -FilePath msiexec.exe -ArgumentList ($Arguments + @('/qn', '/norestart', '/l*v', "`"$log`"")) -PassThru
    if (-not $process.WaitForExit($msiexecTimeoutSeconds * 1000)) {
        Write-Diagnostics "msiexec-$Name" $log
        Stop-Process -Id $process.Id -Force -ErrorAction SilentlyContinue
        throw "FAILED: msiexec $Name didn't finish within $msiexecTimeoutSeconds s."
    }
    $text = if (Test-Path -LiteralPath $log) { Get-Content -LiteralPath $log -Raw } else { '' }
    Set-Content -LiteralPath (Join-Path $ArtifactDir "$Name.log") -Value (Protect-Text $text) -Encoding utf8
    Write-Host "msiexec $Name exited with $($process.ExitCode)"
    [pscustomobject]@{ ExitCode = $process.ExitCode; Log = $text }
}

function Get-ComProperty([object]$Object, [string]$Name, [object[]]$Arguments) {
    $Object.GetType().InvokeMember($Name, 'GetProperty', $null, $Object, $Arguments)
}
function Invoke-ComMethod([object]$Object, [string]$Name, [object[]]$Arguments) {
    $Object.GetType().InvokeMember($Name, 'InvokeMethod', $null, $Object, $Arguments)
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
    # Let go of the file before msiexec opens it.
    foreach ($object in @($summary, $view2, $view, $database, $installer)) { $null = [Runtime.InteropServices.Marshal]::ReleaseComObject($object) }
    [pscustomobject]@{ Properties = $properties; Upgrades = $upgrades; NoElevation = [bool]($wordCount -band 8) }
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
    if (-not $Version -or $ExeSha256 -notmatch '^[a-f0-9]{64}$') { throw '-Expect install needs -Version and -ExeSha256.' }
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

    $shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Open TouchDeck.lnk'
    Assert-That (Test-Path -LiteralPath $shortcut) 'The per-user Start menu shortcut exists.'
    $shell = New-Object -ComObject Shell.Application
    $folder = $shell.Namespace((Split-Path $shortcut))
    $item = $folder.ParseName((Split-Path -Leaf $shortcut))
    Assert-That ($item.ExtendedProperty('System.AppUserModel.ID') -ceq 'io.github.duresa7.touchdeck') 'The shortcut carries the app AUMID.'
    $runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
    $approvedKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run'
    $env:TOUCHDECK_APP_DATA_DIR = Join-Path $env:RUNNER_TEMP 'msi-app-data'
    $null = New-Item -ItemType Directory -Force -Path (Join-Path $env:TOUCHDECK_APP_DATA_DIR 'config')
    Set-Content -LiteralPath (Join-Path $env:TOUCHDECK_APP_DATA_DIR 'config/app-settings.json') -Value '{"automatic_update_checks":false}'
    # Hosted runners have no guaranteed OpenGL device. Exercise the real winit window
    # with Slint's shipped software renderer.
    $env:SLINT_BACKEND = 'winit-software'
    $appErrors = Join-Path $env:RUNNER_TEMP 'msi-app-stderr.txt'
    $app = Start-Process -FilePath $installedExe -ArgumentList '--packaged' -RedirectStandardError $appErrors -PassThru
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds(60)
        do {
            Start-Sleep -Milliseconds 500
            $app.Refresh()
        } until ($app.HasExited -or $app.MainWindowHandle -ne 0 -or [DateTime]::UtcNow -ge $deadline)
        Assert-That (-not $app.HasExited -and $app.MainWindowHandle -ne 0) 'The installed native app starts and shows its window.'
        $run = Get-ItemPropertyValue -LiteralPath $runKey -Name 'Open TouchDeck'
        Assert-That ($run -eq "`"$installedExe`" --packaged") 'First packaged start registers the app Run command.'
    } finally {
        if (-not $app.HasExited) {
            Stop-Process -Id $app.Id -Force
            if (-not $app.WaitForExit($appExitTimeoutSeconds * 1000)) {
                Write-Diagnostics 'app-exit' $null
                throw "FAILED: td-app.exe didn't exit within $appExitTimeoutSeconds s of being stopped."
            }
        }
        if (Test-Path -LiteralPath $appErrors) {
            $diagnostic = Protect-Text (Get-Content -LiteralPath $appErrors -Raw)
            Set-Content -LiteralPath (Join-Path $ArtifactDir 'app-stderr.txt') -Value $diagnostic
            Write-Host $diagnostic
        }
    }
    $null = New-Item -Path $approvedKey -Force
    $null = New-ItemProperty -LiteralPath $approvedKey -Name 'Open TouchDeck' -PropertyType Binary -Value ([byte[]](2,0,0,0,0,0,0,0,0,0,0,0)) -Force

    # Uninstall.
    $result = Invoke-Msiexec 'uninstall' @('/x', $productCode)
    Assert-That ($result.ExitCode -eq 0) "msiexec uninstalls with exit code 0 (got $($result.ExitCode))."
    Assert-That (-not (Test-Path -LiteralPath $installDir)) 'The install folder is gone.'
    $registration = Get-Registration $productCode
    Assert-That ($registration.State -eq -1) 'Windows Installer no longer lists the product.'
    Assert-That (-not $registration.UninstallKeys -and -not $registration.PublishedForUser -and -not $registration.PublishedForPc) 'Its uninstall entry and its registration keys are gone.'
    Assert-That (-not (Test-Path -LiteralPath $appKey)) 'The component removed its registry key.'
    Assert-That (-not (Get-ItemProperty -LiteralPath $runKey -Name 'Open TouchDeck' -ErrorAction SilentlyContinue)) 'Uninstall removes the app Run value.'
    Assert-That (-not (Get-ItemProperty -LiteralPath $approvedKey -Name 'Open TouchDeck' -ErrorAction SilentlyContinue)) 'Uninstall removes the StartupApproved record.'
    Assert-That (-not (Test-Path -LiteralPath $shortcut)) 'Uninstall removes the Start menu shortcut.'
    Assert-That (Test-Path -LiteralPath (Join-Path $env:TOUCHDECK_APP_DATA_DIR 'config/app-settings.json')) 'Uninstall preserves user data.'
    $summary.uninstallExitCode = $result.ExitCode
}

$summary.checks = $checks
$json = $summary | ConvertTo-Json -Depth 4
Set-Content -LiteralPath (Join-Path $ArtifactDir 'summary.json') -Value $json -Encoding utf8
Write-Host $json
if ($env:GITHUB_STEP_SUMMARY) {
    $lines = @("### MSI check: $Expect", '', "$($windows.ProductName), build $build, runner image $($summary.runnerImage)", '') + ($checks | ForEach-Object { "- $_" })
    $lines -join "`n" | Out-File -FilePath $env:GITHUB_STEP_SUMMARY -Append -Encoding utf8
}
