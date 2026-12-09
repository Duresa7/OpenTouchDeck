# Windows installer and app updates

The 2.0 updater lives in [`td-updater`](../app/crates/td-updater/README.md). On
Windows, `td-app` checks after it starts and then about once a day, unless the
user turned checks off. It selects the newest stable 2.x GitHub release, skipping drafts and pre-releases, downloads its MSI
and verifies it with the existing updater key. Installing re-verifies the MSI, runs
Windows Installer and quits the app. The opt-out preference and what a check sends
are described in [privacy](PRIVACY.md). The update UI remains M5 work.

The updater defends against a network attacker and against a release asset that
the updater key did not sign. Code already running as the same Windows user is
outside its threat model: such code can replace the staged MSI between verification
and Windows Installer, but it can just as well replace the installed `td-app.exe`,
which lives in the same user's writable folders. Other users can't reach either,
because the staging folder is in the user's own `%TEMP%`.

End users on Windows 11 download `OpenTouchDeck-X.Y.Z-windows-x64.msi` from the [latest GitHub release](https://github.com/Duresa7/OpenTouchDeck/releases/latest) and run it. It installs for the current user only and needs no administrator rights, Rust, Python or ESP-IDF.

Uninstalling 2.x deletes saved Layouts, settings and keys for the current Windows user. Back up anything you want to keep before uninstalling. If `td-app.exe` is missing, Windows Installer removes the registered program files and shortcut but skips data and key cleanup.

Windows 10 users stay on the 1.x installer on [Releases](https://github.com/Duresa7/OpenTouchDeck/releases). Its source, recipe and release workflows live on the [`release/1.x` branch](https://github.com/Duresa7/OpenTouchDeck/blob/release/1.x/docs/packaging.md), whose copy of this page describes what the 1.x installer holds, how its update is signed and how a 1.x release is made ([ADR 0012](adr/0012-electron-and-react-leave-main-before-cutover.md)). A `v1.Y.Z` tag pushed on that branch runs its **windows release** workflow from the tagged commit.

## Replacing the maintainer's 1.x install

The maintainer has the only 1.x app install ([ADR 0013](adr/0013-replace-1x-by-hand-for-2x.md)). On Windows 11, replace it in this order:

1. Quit Open TouchDeck, then uninstall 1.x from Windows **Installed apps**. When the uninstaller asks whether to delete Layouts and settings, choose **No**. Do not pass its `--delete-app-data` option.
2. Download the 2.0 MSI from its GitHub release and run it as the same Windows user. The MSI refuses to install while the 1.x uninstaller remains in the shared `%LOCALAPPDATA%\Programs\Open TouchDeck` folder.

The 1.x uninstaller keeps the app's local and roaming data folders when you choose **No**. The 2.0 Companion reads the same `io.github.duresa7.touchdeck` folders and migrates known saved keys to its new Windows Credential Manager targets on launch. The 1.x uninstaller removes the old start at sign-in marker, so 2.0 sets up its startup preference on first packaged launch. The move from 1.x requires a manual install on Windows 11.

Back up any Layouts, settings and keys you want to keep before uninstalling 2.x. A full 2.x uninstall deletes them from the default app folders and Credential Manager. Data and key cleanup requires the installed `td-app.exe`.

## The 2.0 release pipeline

Open TouchDeck 2.0 is one Rust program, installed on Windows 11 by an MSI. Its releases come from **release** (`.github/workflows/release.yml`), which a `v2` tag on `main` starts. A 1.x tag starts the 1.x workflow on `release/1.x`.

The MSI installs `td-app.exe`, which runs the Companion in-process. Its Start menu shortcut passes `--packaged` and carries `io.github.duresa7.touchdeck` as its AUMID. The app registers start at sign-in on its first packaged start. Upgrades preserve this choice, the app data and saved keys.

The MSI schedules `RemoveExistingProducts` with `afterInstallInitialize`. Windows Installer removes the old product inside the transaction so it can restore the old product if the new install fails. The released 2.0.1 MSI has a `RemoveFolder` row for the shared Programs directory under the same app component GUID that the current MSI uses. Removing the old product first means the shared-folder component in 2.0.1 never needs its reference count kept across both products, as it would with `afterInstallExecute`. [WiX major upgrade schedules](https://docs.firegiant.com/wix/schema/wxs/majorupgrade/#schedule)

The installer saves the two startup values before removing the old MSI because 2.0.1 deletes them during an upgrade. It restores them during the new install and keeps the snapshot available if Windows Installer rolls back. It deletes the snapshot after a successful install, after restoring it during rollback, and when a failed install ends with an error. A cancelled install can leave the snapshot in the temp folder; the next upgrade replaces it.

### Stages

```text
firmware -> firmware signature -> build -> sign hooks and package -> updater signature -> verify -> publish
```

| Stage | Job | What it does |
|---|---|---|
| 1. Firmware | `firmware`, ubuntu-24.04 (`espressif/idf:v6.1`) | Builds the normal ESP32-S3 Firmware with no cache, checks it is radio-free (`firmware/tools/radio_guard.py normal` and `firmware/tools/test_radio_guard.py`), packs and checks `touchdeck.tdfw` (`firmware/tools/make_bundle.py`), and uploads it as `firmware-bundle` with its SHA-256 |
| Firmware signature | `firmware-signature`, ubuntu-24.04 | Checks the bundle's recorded digest. For an annotated tag on `main`, signs it in the `release` environment with the updater key. Dry runs sign and verify a copy with a throwaway key. Uploads the bundle for the app as `firmware-for-app` and records its SHA-256. |
| 2. Build | `build`, windows-latest | For a tag, checks that the tag is annotated, is `v` plus the version of `td-app` and that its commit is on `main`. Downloads `firmware-for-app` and builds with the pinned Rust toolchain. `TOUCHDECK_FIRMWARE_BUNDLE` and `TOUCHDECK_FIRMWARE_BUNDLE_SHA256` pin the exact bundle, and `TOUCHDECK_REQUIRE_SIGNED_FIRMWARE=1` requires the release signature on a tag. The job checks the program's version resource and Windows GUI subsystem with `app/scripts/check_exe.ps1`. |
| 3. Upload | same job | Uploads the unsigned app and startup helper as the workflow artifact `unsigned-binaries` |
| 4. Sign the programs | `sign hook (programs)` | Has the selected provider sign every program, or passes them through. Uploads `binaries` |
| 5. Package | `package`, windows-latest | Builds `OpenTouchDeck-X.Y.Z-windows-x64.msi` with WiX from `app/installer/OpenTouchDeck.wxs` and the programs in `binaries`. Uploads `unsigned-installer` |
| 6. Sign the installer | `sign hook (installer)` | The same hook for the MSI. Uploads `installer` |
| 7. Update signature | `updater signature`, ubuntu-24.04 | Signs the MSI with the updater key ([ADR 0005](adr/0005-updater-keeps-the-signing-key.md)) through `.github/release-signer` |
| 8. Verify | three jobs | See [What verify proves](#what-verify-proves) |
| 9. Publish | `publish a draft release`, ubuntu-24.04 | For a tag only: uploads the MSI, its `.sig`, signed `touchdeck.tdfw` and `SHA256SUMS` to a **draft** release with the tag's message as its notes, then checks the uploaded names and sizes. It never publishes the draft |

Rules every job keeps, so a signing service can trust the result:

- **GitHub-hosted runners only.** No job runs on anyone's own PC.
- **No caches.** A release job restores no Rust or tool cache, so nothing from an earlier run reaches a release. The pull request checks use caches; the release doesn't call them with caches on.
- **Releases come only from tags on `main`.** `build` refuses any other tag.
- **Third-party actions are pinned to a full commit SHA**, with the version in a comment. `firmware` and `build` use none besides GitHub's own checkout and artifact actions.
- **Each job has the least permissions it needs.** Only `publish` may write to the repository. The Firmware and updater signature jobs and any sign hook with a provider selected enter the protected `release` environment on a release. It holds the secrets, allows only `main` and `v*` tags and waits for the maintainer's approval.

### A release and a dry run

A **release** is a push of a `v2` tag:

```sh
git switch main
git pull --ff-only
git tag -a v2.0.0 -m "<notes>"
git push origin v2.0.0
```

The tagged release asks for `release` environment approval twice for minisign. Approve the Firmware signature before the app builds, then approve the updater signature after the MSI is packaged. Review the draft on the Releases page. If the source needs a fix, ship the next version instead of moving the tag.

The tagged app bundles signed Firmware. **Install from a file** also accepts custom unsigned Firmware ZIPs after a warning, with **Cancel** selected by default. The app refuses picked files with invalid signatures before asking for consent. [ADR 0016](adr/0016-sign-firmware-bundles.md).

A **pre-release** is the same, with a tag such as `v2.0.0-preview.1` after `python app/scripts/release_version.py bump 2.0.0-preview.1` has merged. When you publish its draft, tick **Set as a pre-release** and untick **Set as the latest release**. The 1.x updater reads `releases/latest/download/latest.json`, and GitHub's latest release never points at a pre-release; a 2.0 release has no `latest.json` anyway. The 2.0 updater skips pre-releases, so nobody is moved onto one, while a copy running a pre-release is offered the final: `2.0.0` is newer than `2.0.0-preview.1`.

A **dry run** runs the same jobs and never publishes. Start one from the Actions tab or with:

```sh
gh workflow run release.yml --ref <branch>
```

A pull request that changes the pipeline's own files (the two workflows, `app/installer/`, `.github/release-signer/` and the two check scripts) starts a dry run too, once it is ready for review. A draft pull request starts none: marking it ready for review starts one, and each later push starts another. A dry run signs and verifies a Firmware copy with a throwaway key and embeds the build's SHA-256-pinned unsigned Firmware. The MSI updater signature uses its own throwaway key. The Authenticode hooks pass files through and the publish job is skipped. The run needs no secret or approval, and its artifacts expire after three days.

### Sign hooks

`.github/workflows/sign-hook.yml` is the Authenticode step. The pipeline calls it twice, for the programs and for the MSI, because Windows checks both: the installer when it runs, the programs each time they start.

The repository variable `CODE_SIGNING_PROVIDER` selects the provider. It is unset today, so both hooks pass their files through unsigned and say so in the run summary: 2.0 is unsigned until a provider accepts the project. To turn signing on, set the variable and uncomment that provider's block in the hook. Nothing else in the pipeline changes.

| `CODE_SIGNING_PROVIDER` | Provider | What the block needs |
|---|---|---|
| unset | none | Nothing. Files stay unsigned |
| `signpath` | [SignPath Foundation](https://signpath.org), free for open-source projects | Secret `SIGNPATH_API_TOKEN` in the `release` environment. Variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`, `SIGNPATH_SIGNING_POLICY_SLUG`. Two artifact configurations in SignPath, `programs` and `installer`. SignPath fetches the unsigned artifact from GitHub by its id, so the upload in stage 2 comes before signing |
| `azure` | [Azure Artifact Signing](https://learn.microsoft.com/azure/artifact-signing/) | Variables `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`, `AZURE_SUBSCRIPTION_ID`, `AZURE_SIGNING_ENDPOINT`, `AZURE_SIGNING_ACCOUNT_NAME`, `AZURE_CERTIFICATE_PROFILE_NAME`, and `id-token: write` on the job. It signs in with OpenID Connect, so there is no stored secret |

With a provider selected, the hook fails unless every program and installer comes back with a valid signature. Setting the variable without uncommenting the block therefore stops the release instead of publishing unsigned files as signed. The [code signing policy](code-signing.md) says what may be signed and who approves it.

### The MSI

`app/installer/OpenTouchDeck.wxs` defines the installer. It embeds `td-msi-startup.exe` to preserve the current user's start at sign-in settings when upgrading from a 2.0.x MSI that removed them.

- **For the current user.** The package has `Scope="perUser"`: it installs to `%LOCALAPPDATA%\Programs\Open TouchDeck`, registers with Windows Installer for the current user only, needs no administrator rights and shows no elevation prompt.
- **No Visual C++ runtime needed.** A clean Windows 11 doesn't have `VCRUNTIME140.dll`, and the package doesn't carry the redistributable. `app/.cargo/config.toml` links the C runtime into every Windows program, and `app/scripts/check_imports.ps1` fails the build, the package job and the install check if a program imports `VCRUNTIME*.dll`, `MSVCP*.dll` or `api-ms-win-crt-*.dll`. GitHub's runners have the redistributable installed, so only this check catches the problem there. 2.0.0 and 2.0.1 need the redistributable.
- **Windows 11 only.** Windows 11 starts at build 22000. Windows Installer's own version properties report Windows 8.1 on every later Windows, so the package reads `CurrentBuildNumber` from the registry and refuses a lower build with "Open TouchDeck needs Windows 11, and this PC runs an older Windows. Open TouchDeck 1.x works on Windows 10: download it from the Releases page."
- **Not beside 1.x.** Open TouchDeck 1.x installs to the same folder with its own installer. The package refuses to install when it finds the 1.x uninstaller there, and says to uninstall 1.x first.
- **One name and version.** The product name is `Open TouchDeck`, the manufacturer `Duresa Kadi` and the version the version of `td-app`: the same values as the program's version resource (`app/crates/td-app/build.rs`). An MSI version is three numbers, so a version such as `2.0.0-preview.1` installs as `2.0.0`.
- **Updates.** A newer package removes the older one first, and an older package refuses to install over a newer one. A package of the same MSI version replaces the installed one too (`AllowSameVersionUpgrades`), so `2.0.0` replaces `2.0.0-preview.1`. Windows finds the installed copy by the package's `UpgradeCode`. Never change it.
- **Full uninstall.** Before removing files, Windows Installer closes the running app through Restart Manager. An uninstall from Settings first shows Windows' list of apps to close, as for any installed program. The app quits at once when Windows or Restart Manager closes it, without the first-close notice or hiding to the tray. The installer then asks every running copy of the installed app to quit, as tray Quit does, and gives it 20 seconds to exit. A copy still running then is ended, as Windows Installer ends programs during a silent removal. It removes the default local and roaming app folders, start at sign-in values and saved keys. If a copy can't be ended, uninstall stops and changes nothing. The steps are written to `OpenTouchDeck-uninstall.log` in the user's temporary folder. Once it has closed, a file that can't be deleted doesn't stop the uninstall: the program is removed and that file stays. If `td-app.exe` is missing, Windows Installer skips data and key cleanup. An old credential whose name can't be derived from the app's records may remain in Credential Manager.

### WiX version and licence

The package job installs [WiX](https://wixtoolset.org) **7.0.1** as a .NET tool, pinned by version, and builds with `wix build -acceptEula wix7`.

WiX's source is open (MS-RL). Since WiX 6 its official binaries come under the [Open Source Maintenance Fee](https://opensourcemaintenancefee.org) agreement, and WiX 7 refuses to build until that agreement is accepted, which is what `-acceptEula wix7` does. The fee applies only to users who use WiX as part of revenue-generating activities **and** have an annual gross revenue of US$10,000 or more. Open TouchDeck is a free, Apache-licensed project with no revenue, so it is exempt and owes no fee.

- **If that changes.** If the project, or whoever builds its releases, starts earning US$10,000 or more a year from work that uses WiX, sponsor the WiX project as the agreement asks, or build WiX from its source, which the agreement leaves free.
- **Why not an older WiX.** WiX 5.0.2 is the last version from before the fee and needs no acceptance, but it is no longer maintained. A free, current, maintained tool with one explicit switch is the better trade.
- **Anyone else who builds the installer** accepts the agreement for themselves and must check their own position.

### What verify proves

Three jobs run on the signed installer, on runners that built none of it:

- **`verify the update signature`** (ubuntu-24.04) checks the `.sig` with the `minisign` program from Ubuntu, a second implementation, so the repo's signer does not check itself. A release must verify against the committed public key, `.github/release-signer/updater.pub`, the key every installed copy trusts. A dry run must verify against its throwaway key, and the committed key must reject it. Either way the signature must name this file and this version, and a copy with one byte changed must fail.
- **`verify install and uninstall (windows-latest)`** checks Authenticode and the MSI's per-user install, app binary and shortcut. It sends Restart Manager's session-end messages to the visible app and then to a fresh copy closed to the tray, or hidden when the runner has no notification area. Each copy must exit within 5 seconds. It uninstalls while the app runs and checks that app data, keys and registration are removed and neighboring files and credentials survive. It uninstalls with `td-app.exe` missing and checks that data and keys stay. It also checks that the installed program imports no Visual C++ runtime DLL.
- The same job upgrades the released 2.0.1 MSI and upgrades this build to a test MSI at the next patch version. Both upgrades must preserve data, credentials and the exact startup values. A second test MSI fails after removing 2.0.1, before the normal startup restore runs. Windows Installer must restore the 2.0.1 registration, executable, shortcut and startup values and preserve data and credentials. The package job uploads both test MSIs as the `upgrade-fixture` artifact.
- **`verify an older Windows refuses it (windows-2022)`** runs the installer on Windows Server 2022, build 20348, which is below 22000 as every Windows 10 is. It expects exit code 1603, the Windows 11 message in the log, and nothing installed.

`msi_check.ps1` refuses to run outside GitHub Actions, because it writes the real per-user registry. It uploads a summary and logs with the runner's user and computer names removed.

A run that stops responding can leave no step log ([#509](https://github.com/Duresa7/OpenTouchDeck/issues/509)), so the check leaves a trail as it goes:

- **Phases.** Each phase is printed as it starts and written to `progress.txt` and the step summary. The summary's `appPeakMemoryMB` gives each launched app's peak commit.
- **Watchdog.** `msi_check_watchdog.ps1` runs beside the check on the same console and prints a line every 10 seconds: free memory, each `td-app`'s memory and CPU, and the three processes using the most memory. It keeps the lines in `watchdog.txt`. After 9 minutes it prints the last phase, stops `td-app`, `msiexec` and the check, and fails the step before its 12-minute timeout.
- **Limits.** Each app the check starts runs in a Job Object capped at 2 GB of committed memory and half the machine's CPU. An app that passes the memory cap is ended and the check fails with its peak. Closing the job ends the app, so a check that dies leaves no copy running. The watchdog also stops any other `td-app` past 2 GB, such as the uninstall cleanup copy Windows Installer starts.

### The updater public key

The public half of the updater key is committed at `.github/release-signer/updater.pub`, with the same value as the repository variable `TAURI_UPDATER_PUBLIC_KEY` that the 1.x build reads. It is public by design, and committing it lets anyone check a release's `.sig` from a clone. The private half stays a secret in the `release` environment. Never regenerate either: every installed copy trusts this key.

### Not done yet

- **The 1.x to 2.0 move.** A 2.0 release has no `latest.json`. Installed 1.x copies read that file and run what it names as the 1.x installer, so publishing one for an MSI would break their updates. The maintainer replaces 1.x by hand as described above.
- **Update UI.** The native host checks after startup and about daily on Windows, with status in the Companion snapshot. `updates().install_now(&handle)` reverifies the staged MSI, launches Windows Installer and requests the normal bounded shutdown. The update UI is separate work.
- **The radio build.** The draft release ships the same signed normal `touchdeck.tdfw` that `td-app.exe` embeds. Wiring the opt-in radio bundle is separate work.
- **A signing provider.** Apply to one, then set `CODE_SIGNING_PROVIDER`. Once files are signed, remove the draft notice from the [code signing policy](code-signing.md) and link the policy from the release notes.
