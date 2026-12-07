# Windows evidence

These scripts collect desktop evidence for Open TouchDeck 2.0, including the M1 window and
tray checks (#353) and the M4 pages (#400). The `windows evidence` workflow runs them on a
GitHub-hosted runner after a merge to `main` that changes the app window or tray. You can also
dispatch the workflow from Actions. They are not a pull request check.

| Script | What it does |
| --- | --- |
| `run.ps1` | Runs the four parts below in order, then `summary.ps1`. |
| `environment.ps1` | Records the OS build, the desktop session, the display adapter, the fonts and the theme settings. |
| `look.ps1` | Captures the Devices and Settings tabs, About, the Plugins list, CLIProxyAPI, an Icon pack, Brandfetch and radio Device settings in light, dark, a contrast theme and 225% text. Also captures the Device's Wireless tab with its Bluetooth keyboard switch in view and checks the minimum window width. Saves UI Automation trees in light mode and again at 225% text for the M4 pages. |
| `memory.ps1` | Working set and private bytes with one mock Device. |
| `tray.ps1` | The eight notification-area checks. Uses `aumid.ps1` to ask the shell for the window's AppUserModelID. |
| `summary.ps1` | Writes `summary.md` and `results.json`, fills the job summary, and fails when a check failed. |
| `lib.ps1` | Shared Win32 calls, screenshots, UI Automation and the check recorder. |

## Run them by hand

They change the signed-in user's theme, contrast theme, text size and Start at sign-in values,
restart Explorer, and put nothing back. Use a machine you can throw away, from a desktop
session, in Windows PowerShell 5.1:

```powershell
cd app
cargo build --release --locked --package td-app --features mock
cd ..
powershell -ExecutionPolicy Bypass -File .github/scripts/windows-evidence/run.ps1 -Exe app/target/release/td-app.exe -Out evidence
```

Each part also runs alone with the same `-Exe` and `-Out`.

## How the scripts act as a user

- **Settings.** Light and dark, and the text size, are the registry values Settings writes
  followed by the `WM_SETTINGCHANGE` broadcast. The contrast theme is
  `SystemParametersInfo(SPI_SETHIGHCONTRAST)`, which is what the Left Alt + Left Shift +
  Print Screen shortcut calls.
- **The window.** The Devices and Settings tabs open with mouse clicks at the coordinates UI
  Automation reports. Each M4 page opens in a fresh mock process per look with `TOUCHDECK_MOCK_PAGE`
  set to `about`, `plugins`, `integration:cliproxyapi`, `pack:logos`, `brandfetch` or
  `device:mock0001`. The Device capture uses `--mock radio`, clicks the Device's Wireless tab and
  also takes a screenshot with the Bluetooth keyboard switch in view. Screenshots copy the desktop
  pixels composed by DWM.
- **UI Automation.** `uia/` contains text and JSON trees with control types, names and toggle states.
  The M4 checks cover interactive controls within each page, including disabled controls and controls
  below the fold. Slint exposes only the controls in the page's view, so in light and at 225% text the
  script scrolls each M4 page to the bottom with the mouse wheel, over the page's left margin, and
  merges the views. Each merged node has `pageY`, its top with the page scrolled to the top. In the
  other looks it scrolls only until the page's expected control is in view. They flag blank, duplicate or bare `Forget` and `Install` names, invalid toggle
  states and exposed password values. The trees record only whether a password value was empty,
  unavailable or exposed. The checks also verify the expected roles and states of known mock controls.
- **The tray.** A notification icon gets its events as a window message, so the scripts post
  the message the Shell would send (`WM_APP+1` with `NIN_SELECT`, `NIN_KEYSELECT` or
  `WM_CONTEXTMENU`) to the hidden `OpenTouchDeckTray` window. The popup menu that follows is the
  real one: its items are read through the accessibility interface and chosen with a mouse
  click.
- **The window's place.** Each run starts with a `window.json` that puts the window at the top
  left, as if the user had left it there, because a first run's default place hangs off the
  runner's 1024x768 screen.

## What a GitHub-hosted runner can and cannot prove

`windows-latest` is Windows Server 2025, not Windows 11. The comment at the top of
[`windows-evidence.yml`](../../workflows/windows-evidence.yml) lists what that allows. Each run
records what it found in `environment.json` and the job summary. In short:

- The tray, the themes, the text size, Segoe UI Variable and the accessibility tree are real.
  The text size check reads `UISettings.TextScaleFactor` and checks that the app enlarged its
  tabs. The suite uses the [Windows maximum of 225%](https://learn.microsoft.com/en-us/windows/apps/develop/input/text-scaling).
- Mica is requested and accepted, but the runner has no GPU, so DWM draws a flat colour.
- The popup menu's items are read through MSAA (`IAccessible`). UI Automation shows the menu
  window as an empty pane on the runner; `uia/tray-menu.txt` keeps what it showed.
- td-app's mock builds write a line to stderr about Mica and about each settings change they
  hear. The summary quotes them.
- The trees cover the screens as they open with fresh mock data. Review the screenshots for
  clipping and the tree for control semantics. Narrator speech and real Device radio behavior
  require their own checks.
