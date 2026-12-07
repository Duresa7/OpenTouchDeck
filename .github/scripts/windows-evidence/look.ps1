<#
.SYNOPSIS
Screenshots and UI Automation evidence for the Devices and Settings tabs, About, the Plugins
list, CLIProxyAPI, an Icon pack, Brandfetch and radio Device settings. Captures light, dark, a
contrast theme and 225% text.

.DESCRIPTION
Runs td-app with two mock Devices and changes each Windows setting the way Settings does: the
registry value plus the WM_SETTINGCHANGE broadcast, or SystemParametersInfo. The app keeps
running across the changes, so the run also shows whether it follows them live. When a change is
not seen, the window is saved as <look>-not-followed.png, the app is restarted to get the
screenshots, and look.json says so.

Screenshots are copied from the screen, so they show what DWM composes, Mica included.

This changes the signed-in user's theme, contrast and text size and does not put them back. Run
it on a machine you can throw away.

.EXAMPLE
powershell -File .github/scripts/windows-evidence/look.ps1 -Exe app/target/release/td-app.exe -Out evidence
#>
[CmdletBinding()]
param([Parameter(Mandatory)][string]$Exe, [Parameter(Mandatory)][string]$Out)
. "$PSScriptRoot/lib.ps1"

$Exe = (Resolve-Path -LiteralPath $Exe).Path
$Out = (New-Item -ItemType Directory -Force -Path $Out).FullName
$shots = (New-Item -ItemType Directory -Force -Path (Join-Path $Out 'screenshots')).FullName
$uia = (New-Item -ItemType Directory -Force -Path (Join-Path $Out 'uia')).FullName
$data = Join-Path ([IO.Path]::GetTempPath()) "td-evidence-look-$PID"
$facts = [ordered]@{ captures = [ordered]@{}; changes = [ordered]@{}; restarts = 0 }
$app = $null
$hwnd = $null
$starts = 0
$looks = 'light', 'dark', 'contrast', 'text-225'
# Each page opens with TOUCHDECK_MOCK_PAGE = route and is found by the UIA pane its title names.
# Every page of the Plugins tab is a pane named Plugins. The Plugins list shows the Icon packs
# too, so the Icon pack capture opens one pack's page. A Device page opens on its General tab;
# `tab` names the Device tab that is clicked before the capture.
$m4Pages = [ordered]@{
    'about'       = @{ route = 'about'; title = 'About'; ready = 'Licences' }
    'plugins'     = @{ route = 'plugins'; title = 'Plugins'; ready = 'CLIProxyAPI, Off' }
    'cliproxyapi' = @{ route = 'integration:cliproxyapi'; title = 'Plugins'; ready = 'Management key' }
    'icon-pack'   = @{ route = 'pack:logos'; title = 'Plugins'; ready = 'Install SVG Logos' }
    'brandfetch'  = @{ route = 'brandfetch'; title = 'Plugins'; ready = 'API key' }
    'device'      = @{ route = 'device:mock0001'; title = 'Mock Device mock0001'; tab = 'Wireless'; ready = 'Forget Laptop' }
}

function Start-Look([string]$Page) {
    $script:starts++
    $arguments = if ($Page -like 'device:*') { '--mock', 'radio' } else { '--mock-devices', '2' }
    $env:TOUCHDECK_MOCK_PAGE = $Page
    $script:app = Start-App $Exe $arguments $data (Join-Path $Out "logs/look-stderr-$script:starts.txt")
    $script:hwnd = Wait-AppWindow $script:app
    if (-not $Page) { Start-Sleep -Seconds 3 }
}

function Restart-Look {
    Stop-App $script:app
    $facts.restarts++
    Start-Look
}

# The Devices and Settings tabs as they are now.
function Save-Pages([string]$Label, [string[]]$Pages = @('Devices', 'Settings')) {
    foreach ($page in $Pages) {
        $front = Enter-Window $hwnd
        $selected = Select-Page $hwnd $page
        $file = Join-Path $shots "$Label-$($page.ToLower()).png"
        Save-Window $file $hwnd
        $rect = Get-Rect $hwnd
        $image = Get-ImageFacts $file @(
            # Below the title bar, right of the last tab: Mica with nothing drawn over it.
            @('tabBarEnd', ($rect.width - 40), 56),
            @('windowLeftEdge', 3, [int]($rect.height / 2)),
            @('pageCorner', ($rect.width - 30), ($rect.height - 30))
        )
        $facts.captures["$Label-$($page.ToLower())"] = [ordered]@{
            file = "screenshots/$(Split-Path -Leaf $file)"; window = $rect; inFront = $front; pageSelected = $selected
            meanBrightness = $image.meanBrightness; pixels = $image.pixels
        }
    }
    if ($Pages.Count -gt 1) { [void](Select-Page $hwnd 'Devices') }
}

function Save-Uia([string]$Name, $Nodes) {
    Write-Utf8 (Join-Path $uia "$Name.txt") (Format-UiaTree $Nodes)
    Write-Json (Join-Path $uia "$Name.json") $Nodes
}

function Test-M4Uia([string]$PageName, [string]$Capture, $Nodes) {
    Add-Check "uia-$Capture" "Interactive controls in $Capture have distinct names, roles and states" {
        $types = 'Button', 'CheckBox', 'ComboBox', 'Edit', 'Hyperlink', 'RadioButton', 'Slider', 'Spinner', 'SplitButton'
        $controls = @($Nodes | Select-Object -Skip 1 | Where-Object {
            $_.focusable -or $_.type -in $types -or $_.password -or
                $_.patterns -contains 'Invoke' -or $_.patterns -contains 'Toggle'
        })
        $problems = @(
            foreach ($control in $controls) {
                if (-not $control.name.Trim() -or $control.name.Trim() -in 'Forget', 'Install') {
                    "missing or generic name '$($control.name)' ($($control.type) @ $($control.bounds))"
                }
                if (($control.localizedType -eq 'switch' -or $control.type -eq 'CheckBox' -or $control.patterns -contains 'Toggle') -and
                        ($control.type -notin 'Button', 'CheckBox' -or $control['toggle'] -notin 'On', 'Off', 'Indeterminate')) {
                    "wrong toggle type or missing state for '$($control.name)'"
                }
                if ($control.type -eq 'RadioButton' -and -not $control.Contains('selected')) {
                    "missing selection state for '$($control.name)'"
                }
                if ($control.patterns -contains 'Invoke' -and $control.type -notin 'Button', 'Hyperlink', 'SplitButton', 'MenuItem', 'ListItem') {
                    "unexpected $($control.type) type for an invokable control named '$($control.name)'"
                }
                if ($control.password -or $control.name -in 'Management key', 'API key') {
                    if ($control.type -ne 'Edit' -or -not $control.password -or $control['passwordValue'] -notin 'empty', 'unavailable') {
                        "wrong password role or value exposed/unreadable for '$($control.name)'"
                    }
                }
            }
            $controls | Group-Object { $_.name.Trim() } | Where-Object { $_.Count -gt 1 } |
                ForEach-Object { "duplicate name '$($_.Name)' ($($_.Count) controls)" }
        )
        # Check known controls against their roles and the fresh mock's toggle state.
        # The Plugins list shows each plugin as a tile button named with its state; its switch is
        # on the plugin's page. The Device page's Photo frame switch became the Screen tab's
        # Screensaver choice; the switch on its Wireless tab is the Bluetooth keyboard.
        $expected = switch ($PageName) {
            'about'       { @{ name = 'Licences'; type = 'Button' }; @{ name = 'Check for updates automatically'; type = 'Button'; toggle = 'On' } }
            'plugins'     { @{ name = 'CLIProxyAPI, Off'; type = 'Button' }; @{ name = 'Search plugins'; type = 'Edit' } }
            'cliproxyapi' { @{ name = 'Management key'; type = 'Edit' }; @{ name = 'CLIProxyAPI on'; type = 'Button'; toggle = 'Off' } }
            'icon-pack'   { @{ name = 'Install SVG Logos'; type = 'Button' }; @{ name = 'Back to Plugins'; type = 'Button' } }
            'brandfetch'  { @{ name = 'API key'; type = 'Edit' }; @{ name = 'Brandfetch on'; type = 'Button'; toggle = 'Off' } }
            'device'      { @{ name = 'Forget Laptop'; type = 'Button' }; @{ name = 'Bluetooth keyboard'; type = 'Button'; toggle = 'Off' } }
        }
        foreach ($rule in $expected) {
            $found = @($controls | Where-Object { $_.name -eq $rule.name -and $_.type -eq $rule.type })
            if ($found.Count -ne 1 -or ($rule.ContainsKey('toggle') -and $found[0]['toggle'] -ne $rule.toggle)) {
                $problems += "expected one $($rule.type) named '$($rule.name)'$(if ($rule.ContainsKey('toggle')) { " with toggle $($rule.toggle)" })"
            }
        }
        $passwords = @($controls | Where-Object { $_.password })
        @{
            pass = $controls.Count -gt 0 -and $problems.Count -eq 0
            detail = "$($controls.Count) interactive controls, $($passwords.Count) password fields" +
                $(if ($problems.Count) { '. ' + ($problems -join '; ') } else { '' })
        }
    }
}

function Save-Wireless([string]$Capture, $View, $Pane) {
    $control = $View | Where-Object { $_.name -eq 'Bluetooth keyboard' -and $_.type -eq 'Button' } |
        Select-Object -First 1
    if (-not $control -or $control.offscreen -or $control.bounds -notmatch '^-?\d+,(-?\d+) \d+x(\d+)$') { return }
    $top = [int]$Matches[1]
    $height = [int]$Matches[2]
    if ($height -le 0 -or $top -lt $Pane.Top -or ($top + $height) -gt $Pane.Bottom) { return }

    $rect = Get-Rect $hwnd
    Save-Window (Join-Path $shots "$Capture.png") $hwnd
    $facts.captures[$Capture] = [ordered]@{
        file = "screenshots/$Capture.png"; window = $rect; pageSelected = $true
        inFront = [TouchDeckEvidence.Native]::GetForegroundWindow() -eq $hwnd
        visibleControl = $control.name
    }
}

function Get-BoundsTop($Node) {
    if ($Node.bounds -match '^-?\d+,(-?\d+) ') { [int]$Matches[1] } else { $null }
}

# Slint gives UI Automation only the controls in the page's view. At large text sizes a page is
# taller than the window, so one tree misses the controls below the fold. This scrolls the page
# down with the mouse wheel, over its left margin where no control is, and merges what each view
# shows. Runtime IDs survive scrolling and distinguish controls with the same name. The estimated
# pageY orders the nodes. Stops at the bottom or after finding the expected content.
function Get-PageWalk($Panel, [string]$Ready, [switch]$ToBottom, [string]$WirelessCapture) {
    $merged = New-Object System.Collections.Generic.List[object]
    $byId = @{}
    $scrolled = 0
    $lastMove = 0
    $steps = 0
    $found = $false
    $pane = $Panel.Current.BoundingRectangle
    $x = [int]($pane.X + 8)
    $y = [int]($pane.Y + $pane.Height / 2)
    $view = Get-UiaTree $Panel
    while ($true) {
        if ($steps -gt 0) {
            # How far the page has moved down: the shift most elements in this view agree on with
            # what is merged, and of those the one nearest the last wheel step.
            $shifts = @(foreach ($node in ($view | Select-Object -Skip 1)) {
                $top = Get-BoundsTop $node
                $known = $byId[$node.runtimeId]
                if ($null -ne $top -and $known -and $null -ne $known.pageY -and ($known.pageY - $top) -ge $scrolled) {
                    $known.pageY - $top
                }
            })
            $guess = $scrolled + $lastMove
            $best = $guess
            $bestVotes = 0
            foreach ($shift in ($shifts | Sort-Object -Unique)) {
                $votes = @($shifts | Where-Object { [Math]::Abs($_ - $shift) -le 2 }).Count
                if ($votes -gt $bestVotes -or ($votes -eq $bestVotes -and [Math]::Abs($shift - $guess) -lt [Math]::Abs($best - $guess))) {
                    $best = $shift
                    $bestVotes = $votes
                }
            }
            $lastMove = $best - $scrolled
            $scrolled = $best
        }
        $at = -1
        foreach ($node in $view) {
            $top = Get-BoundsTop $node
            $node.pageY = if ($null -eq $top) { $null } elseif ($node.depth -eq 0) { $top } else { $top + $scrolled }
            $known = $byId[$node.runtimeId]
            if ($known) {
                $at = $merged.IndexOf($known)
            } else {
                # After the last element placed, past earlier siblings higher on the page and
                # their children.
                $at++
                while ($at -lt $merged.Count -and $merged[$at].depth -ge $node.depth -and
                        ($merged[$at].depth -gt $node.depth -or
                            ($null -ne $node.pageY -and $null -ne $merged[$at].pageY -and $merged[$at].pageY -le $node.pageY))) { $at++ }
                $merged.Insert($at, $node)
                if ($node.runtimeId) { $byId[$node.runtimeId] = $node }
            }
        }
        if ($WirelessCapture -and -not $facts.captures.Contains($WirelessCapture)) {
            Save-Wireless $WirelessCapture $view $pane
        }
        if ($Ready -and ($view | Where-Object { $_.name -eq $Ready })) { $found = $true }
        $wirelessSaved = -not $WirelessCapture -or $facts.captures.Contains($WirelessCapture)
        if ($steps -ge 40 -or (-not $ToBottom -and ($found -or -not $Ready) -and $wirelessSaved)) { break }
        $before = ($view | ForEach-Object { $_.bounds }) -join ';'
        [void][TouchDeckEvidence.Native]::Wheel($x, $y, -3)
        $steps++
        $next = Wait-Until { $tree = Get-UiaTree $Panel; if ((($tree | ForEach-Object { $_.bounds }) -join ';') -ne $before) { , $tree } } 2 300
        if (-not $next) { break }
        $view = @($next)
    }
    @{ nodes = $merged.ToArray(); ready = (-not $Ready -or $found); steps = $steps }
}

# The window's tree with the panel's part replaced by the merged walk of the whole page.
function Join-PageTree($Window, $Walk) {
    $at = -1
    for ($i = 0; $i -lt $Window.Count; $i++) {
        if ($Window[$i].type -eq 'Pane' -and $Window[$i].name -eq $Walk[0].name) { $at = $i; break }
    }
    if ($at -lt 0) { return $Window }
    $depth = $Window[$at].depth
    $end = $at + 1
    while ($end -lt $Window.Count -and $Window[$end].depth -gt $depth) { $end++ }
    $page = foreach ($node in $Walk) { $copy = [ordered]@{}; foreach ($k in $node.Keys) { $copy[$k] = $node[$k] }; $copy.depth += $depth; $copy }
    @($Window[0..($at - 1)]) + @($page) + @(if ($end -lt $Window.Count) { $Window[$end..($Window.Count - 1)] })
}

function Save-M4Pages([string]$Label) {
    # Each page starts at the top without driving off-screen navigation at large text sizes.
    # Stop the copy on the tabs first so only one copy owns the window and the tray icon.
    Stop-App $app
    foreach ($name in $m4Pages.Keys) {
        $page = $m4Pages[$name]
        $capture = "$Label-$name"
        $script:app = $null
        try {
            Start-Look $page.route
            $panel = Wait-Until { Find-UiaByName (Get-UiaElement $hwnd) $page.title 'Pane' } 10
            if (-not $panel) { throw "Did not find the $($page.title) page." }
            $selected = $true
            if ($page.ContainsKey('tab')) {
                [void](Enter-Window $hwnd)
                $selected = Select-Page $hwnd $page.tab
                if (-not $selected) { throw "Did not open the $($page.tab) tab of the $($page.title) page." }
            }
            # The expected control shows the page has loaded. At 225% text it is below the fold
            # and out of the tree, so this wait is short and the walk below finds it.
            [void](Wait-Until { -not $page.ready -or (Find-UiaByName $panel $page.ready $null) } 5)
            $front = Enter-Window $hwnd
            $rect = Get-Rect $hwnd
            [void][TouchDeckEvidence.Native]::SetCursorPos($rect.x + [int]($rect.width / 2), $rect.y + 14)
            Start-Sleep -Milliseconds 500
            Save-Window (Join-Path $shots "$capture.png") $hwnd
            $window = Get-UiaTree (Get-UiaElement $hwnd)
            $uiaLook = $Label -in 'light', 'text-225'
            $wireless = if ($name -eq 'device') { "$capture-wireless" }
            $walk = Get-PageWalk $panel $page.ready -ToBottom:$uiaLook -WirelessCapture $wireless
            if (-not $walk.ready) {
                throw "Did not find the $($page.title) page with its expected content after $($walk.steps) scroll steps."
            }
            $facts.captures[$capture] = [ordered]@{
                file = "screenshots/$capture.png"; window = $rect; inFront = $front; pageSelected = $selected; scrollSteps = $walk.steps
            }
            if ($uiaLook) {
                Save-Uia $capture (Join-PageTree $window $walk.nodes)
                Test-M4Uia $name $capture $walk.nodes
            }
            if ($wireless -and -not $facts.captures.Contains($wireless)) {
                throw 'The Bluetooth keyboard switch did not scroll fully into view.'
            }
        } catch {
            Write-Warning "$($capture): $($_.Exception.Message)"
            if (-not $facts.captures.Contains($capture)) {
                $facts.captures[$capture] = [ordered]@{ inFront = $false; pageSelected = $false }
            }
            $facts.captures[$capture].error = $_.Exception.Message
        } finally {
            Stop-App $app
        }
    }
    Start-Look
}

function Get-Brightness {
    $file = Join-Path ([IO.Path]::GetTempPath()) "td-evidence-probe-$PID.png"
    [void](Enter-Window $hwnd)
    Save-Window $file $hwnd
    (Get-ImageFacts $file @()).meanBrightness
}

# Whether the running window showed a settings change. It gets 15 s; then the broadcast is sent
# once more, to tell a missed message from a change the app does not follow. When neither works
# the window is saved as it is and the app restarts, so the look still gets its screenshots.
function Wait-Followed([string]$Label, [scriptblock]$Seen, [string]$Area) {
    if (Wait-Until $Seen 10 500) { return 'yes' }
    if ($Area) {
        [void][TouchDeckEvidence.Native]::BroadcastSettingChange($Area)
        if (Wait-Until $Seen 8 500) { return 'only after a second broadcast' }
    }
    [void](Enter-Window $hwnd)
    Save-Window (Join-Path $shots "$Label-not-followed.png") $hwnd
    Restart-Look
    'no: restarted the app'
}

function Get-TabHeight {
    $tab = Find-UiaByName (Get-UiaElement $hwnd) 'Devices' 'TabItem'
    if ($tab) { [int]$tab.Current.BoundingRectangle.Height } else { 0 }
}

# Light or dark for apps and the system: the two values Settings > Personalisation > Colours
# writes, then the broadcast it sends.
function Set-ColorMode([bool]$Light) {
    $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    Set-ItemProperty -LiteralPath $key -Name AppsUseLightTheme -Value ([int]$Light) -Type DWord
    Set-ItemProperty -LiteralPath $key -Name SystemUsesLightTheme -Value ([int]$Light) -Type DWord
    [void][TouchDeckEvidence.Native]::BroadcastSettingChange('ImmersiveColorSet')
}

# Settings > Accessibility > Text size: the value it writes, then a settings broadcast.
function Set-TextScale([int]$Percent) {
    $key = 'HKCU:\Software\Microsoft\Accessibility'
    if (-not (Test-Path -LiteralPath $key)) { New-Item -Path $key | Out-Null }
    Set-ItemProperty -LiteralPath $key -Name TextScaleFactor -Value $Percent -Type DWord
    [void][TouchDeckEvidence.Native]::BroadcastSettingChange('Accessibility')
}

function Get-SystemTextScale {
    try {
        $settings = [Windows.UI.ViewManagement.UISettings, Windows.UI.ViewManagement, ContentType = WindowsRuntime]::new()
        $settings.TextScaleFactor
    } catch { Write-Warning "UISettings.TextScaleFactor could not be read: $($_.Exception.Message)" }
}

function Get-SystemColors {
    $names = [ordered]@{ window = 5; windowText = 8; highlight = 13; highlightText = 14; hotlight = 26; grayText = 17; buttonFace = 15; buttonText = 18 }
    $colors = [ordered]@{}
    foreach ($name in $names.Keys) {
        $value = [TouchDeckEvidence.Native]::GetSysColor($names[$name])
        $colors[$name] = '#{0:x2}{1:x2}{2:x2}' -f ($value -band 0xff), (($value -shr 8) -band 0xff), (($value -shr 16) -band 0xff)
    }
    $colors
}

function Test-ContrastOn {
    $flags = [uint32]0
    $scheme = $null
    [void][TouchDeckEvidence.Native]::HighContrast([ref]$flags, [ref]$scheme)
    ($flags -band 1) -ne 0
}

# Turns a contrast theme on or off with SPI_SETHIGHCONTRAST, as the Left Alt + Left Shift +
# Print Screen shortcut does. Windows then applies the theme's colours. When they do not change,
# opens the theme file instead, as a double click in Explorer would.
function Set-Contrast([bool]$On) {
    $flags = [uint32]0
    $scheme = $null
    [void][TouchDeckEvidence.Native]::HighContrast([ref]$flags, [ref]$scheme)
    $before = (Get-SystemColors).window
    $flags = [uint32]$(if ($On) { $flags -bor 1 } else { $flags -band 0x7ffffffe })
    if (-not $scheme) { $scheme = 'High Contrast Black' }
    $set = [TouchDeckEvidence.Native]::SetHighContrast($flags, $scheme)
    $method = 'SystemParametersInfo(SPI_SETHIGHCONTRAST)'
    $changed = Wait-Until { (Get-SystemColors).window -ne $before } 20
    if (-not $changed) {
        $theme = if ($On) { "$env:WINDIR\Resources\Ease of Access Themes\hcblack.theme" } else { "$env:WINDIR\Resources\Themes\aero.theme" }
        Start-Process -FilePath $theme
        $method = "opened $(Split-Path -Leaf $theme)"
        $changed = Wait-Until { (Get-SystemColors).window -ne $before } 30
        # Opening a theme file also opens Settings; close it again.
        Start-Sleep -Seconds 2
        Get-Process -Name SystemSettings -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Seconds 4
    $theme = Split-Path -Leaf ([string](Get-ItemProperty -LiteralPath 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes' -Name CurrentTheme -ErrorAction SilentlyContinue).CurrentTheme)
    [ordered]@{ method = $method; spiAccepted = $set; scheme = $scheme; theme = $theme; on = (Test-ContrastOn); colorsChanged = [bool]$changed; systemColors = (Get-SystemColors) }
}

try {
    # Use the system settings and fresh mock configuration for every capture.
    Remove-Item Env:TOUCHDECK_TEXT_SCALE, Env:TOUCHDECK_CONFIG_DIR -ErrorAction SilentlyContinue
    Hide-OtherWindows
    if (Test-ContrastOn) { [void](Set-Contrast $false) }
    Set-ColorMode $true
    Set-TextScale 100
    Start-Sleep -Seconds 2
    Start-Look

    # ---- light, and the accessibility tree ------------------------------------------------------
    Save-Pages 'light'
    foreach ($page in 'Devices', 'Settings') {
        [void](Enter-Window $hwnd)
        [void](Select-Page $hwnd $page)
        $nodes = Get-UiaTree (Get-UiaElement $hwnd)
        $name = $page.ToLower()
        Save-Uia $name $nodes
        Add-Check "uia-$name" "Every focusable control on $page has an accessible name" {
            $unnamed = Get-UnnamedFocusable $nodes
            $focusable = @($nodes | Where-Object { $_.focusable })
            @{
                pass   = $unnamed.Count -eq 0 -and $focusable.Count -gt 0
                detail = "$($nodes.Count) elements, $($focusable.Count) focusable, $($unnamed.Count) without a name" +
                    $(if ($unnamed.Count) { ': ' + (($unnamed | ForEach-Object { "$($_.type) @ $($_.bounds)" }) -join '; ') } else { '' })
            }
        }
    }
    [void](Select-Page $hwnd 'Devices')
    $lightBrightness = Get-Brightness

    # What DWM and the app say about Mica, beside what the screenshots show.
    $backdrop = 0
    $read = [TouchDeckEvidence.Native]::BackdropType($hwnd, [ref]$backdrop)
    $said = @(Get-Content -LiteralPath (Join-Path $Out 'logs/look-stderr-1.txt') -ErrorAction SilentlyContinue | Where-Object { $_ -like '*(mock): Mica:*' }) | Select-Object -First 1
    $facts.mica = "td-app reported: $(if ($said) { ($said -replace '^.*\(mock\): Mica: ', '') } else { 'nothing' }). " +
        "DWM reports DWMWA_SYSTEMBACKDROP_TYPE = $backdrop (2 is Mica; HRESULT $('0x{0:x8}' -f $read)). " +
        "Tab bar pixel in light: $($facts.captures['light-devices'].pixels.tabBarEnd)."
    # #f3f3f3 is the flat colour DWM draws in place of light Mica when it cannot blend the wallpaper.
    if ($backdrop -eq 2 -and $facts.captures['light-devices'].pixels.tabBarEnd -eq '#f3f3f3') {
        $facts.mica += ' DWM accepted Mica and drew its flat fallback colour, with no wallpaper tint: this machine has no GPU, so it cannot show the Mica look.'
    }
    Save-M4Pages 'light'

    # ---- dark -----------------------------------------------------------------------------------
    Set-ColorMode $false
    $facts.changes.dark = [ordered]@{
        method       = 'AppsUseLightTheme and SystemUsesLightTheme = 0, WM_SETTINGCHANGE "ImmersiveColorSet"'
        followedLive = Wait-Followed 'dark' { (Get-Brightness) -lt ($lightBrightness - 60) } 'ImmersiveColorSet'
    }
    Save-Pages 'dark'
    Save-M4Pages 'dark'
    Set-ColorMode $true
    $facts.changes.light = [ordered]@{
        method       = 'the same values = 1'
        followedLive = Wait-Followed 'light' { (Get-Brightness) -gt ($lightBrightness - 30) } 'ImmersiveColorSet'
    }

    # ---- a contrast theme -----------------------------------------------------------------------
    $contrast = Set-Contrast $true
    $contrast.followedLive = Wait-Followed 'contrast' { (Get-Brightness) -lt ($lightBrightness - 60) } $null
    $facts.changes.contrastOn = $contrast
    Add-Check 'contrast-theme' 'Windows enabled a contrast theme and changed its system colours' {
        @{
            pass = $contrast.on -and $contrast.colorsChanged
            detail = "theme $($contrast.theme), high contrast on $($contrast.on), colours changed $($contrast.colorsChanged)"
        }
    }
    Save-Pages 'contrast'
    Save-M4Pages 'contrast'
    $contrast = Set-Contrast $false
    Set-ColorMode $true
    $contrast.followedLive = Wait-Followed 'contrast-off' { (Get-Brightness) -gt ($lightBrightness - 30) } $null
    $facts.changes.contrastOff = $contrast

    # ---- text size 225% -------------------------------------------------------------------------
    $height = Get-TabHeight
    Set-TextScale 225
    $facts.changes.textScale225 = [ordered]@{
        method       = 'HKCU\Software\Microsoft\Accessibility\TextScaleFactor = 225, WM_SETTINGCHANGE "Accessibility"'
        followedLive = Wait-Followed 'text-225' { (Get-TabHeight) -gt $height } 'Accessibility'
        tabHeightBefore = $height; tabHeightAfter = (Get-TabHeight)
        systemTextScaleFactor = Get-SystemTextScale
    }
    Add-Check 'text-scale-225' 'Windows reports 225% text and the app uses a taller tab' {
        $change = $facts.changes.textScale225
        $scale = if ($null -eq $change.systemTextScaleFactor) { 'unavailable' } else { $change.systemTextScaleFactor }
        @{
            pass = $change.systemTextScaleFactor -eq 2.25 -and $change.tabHeightAfter -gt $height
            detail = "UISettings.TextScaleFactor $scale, Devices tab $height to $($change.tabHeightAfter) px"
        }
    }
    Save-Pages 'text-225'
    Save-M4Pages 'text-225'

    # ---- the minimum width ----------------------------------------------------------------------
    # Drags the right border as far left as it goes, with the mouse. Windows stops at the
    # minimum the app gives it. Returns the client width that is left.
    function Set-NarrowWindow {
        [void](Enter-Window $hwnd)
        $rect = Get-Rect $hwnd
        $y = $rect.y + [int]($rect.height / 2)
        [void][TouchDeckEvidence.Native]::Drag($rect.x + $rect.width + 2, $y, $rect.x + 40, $y)
        Start-Sleep -Seconds 1
        $client = New-Object TouchDeckEvidence.Native+RECT
        [void][TouchDeckEvidence.Native]::GetClientRect($hwnd, [ref]$client)
        $client.Right - $client.Left
    }
    $narrow225 = Set-NarrowWindow
    Save-Pages 'min-width-text-225' @('Devices')
    Save-Pages 'min-width-text-225' @('Settings')

    Set-TextScale 100
    $facts.changes.textScale100 = [ordered]@{
        method       = 'the same value = 100'
        followedLive = Wait-Followed 'text-100' { (Get-TabHeight) -le $height } 'Accessibility'
    }
    $narrow = Set-NarrowWindow
    Save-Pages 'min-width' @('Devices')
    $dpi = [TouchDeckEvidence.Native]::GetDpiForSystem()
    $facts.minimumWidth = [ordered]@{ clientWidthPixels = $narrow; clientWidthAtText225 = $narrow225; systemDpi = $dpi; expectedEffectivePixels = 500 }
    Add-Check 'min-width' 'The window stops shrinking at about 500 effective pixels' {
        $effective = $narrow * 96 / $dpi
        @{ pass = $effective -ge 495 -and $effective -le 505; detail = "client width $narrow px at $dpi DPI" }
    }

    Add-Check 'screenshots' 'Devices, Settings and the M4 pages were captured in all four looks' {
        $wanted = @(
            foreach ($look in $looks) {
                foreach ($page in @('devices', 'settings') + @($m4Pages.Keys) + @('device-wireless')) { "$look-$page" }
            }
            'min-width-devices', 'min-width-text-225-devices', 'min-width-text-225-settings'
        )
        $missing = @($wanted | Where-Object { -not $facts.captures.Contains($_) -or -not (Test-Path (Join-Path $shots "$_.png")) })
        $behind = @($facts.captures.Keys | Where-Object { -not $facts.captures[$_].inFront })
        # A page that did not open would be saved under the other page's name.
        $wrongPage = @($facts.captures.Keys | Where-Object { -not $facts.captures[$_].pageSelected })
        @{
            pass   = $missing.Count -eq 0 -and $behind.Count -eq 0 -and $wrongPage.Count -eq 0
            detail = "$($facts.captures.Count) screenshots" + $(if ($missing.Count) { "; missing: $($missing -join ', ')" } else { '' }) +
                $(if ($behind.Count) { "; window not in front for: $($behind -join ', ')" } else { '' }) +
                $(if ($wrongPage.Count) { "; page not selected for: $($wrongPage -join ', ')" } else { '' })
        }
    }
} finally {
    Stop-App $app
    $facts.checks = Get-Checks
    Write-Json (Join-Path $Out 'look.json') $facts
}
