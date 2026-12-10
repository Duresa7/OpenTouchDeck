# Open TouchDeck roadmap

Snapshot recorded on 2026-12-07 at `main` commit `586ba720`. [GitHub milestones](https://github.com/Duresa7/OpenTouchDeck/milestones) and [issues](https://github.com/Duresa7/OpenTouchDeck/issues) stay the source of truth; this page is the map across them.

For earlier 2.0 history through `v2.0.2`, see the [2.0 plan](native-app-plan.md). For how a new agent session picks up work, follow [resume.md](resume.md).

## Where things stand

As of 2026-12-07, shipped releases on [GitHub Releases](https://github.com/Duresa7/OpenTouchDeck/releases) are:

| Release | Date | Notes |
| --- | --- | --- |
| [v2.0.2](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v2.0.2) (Latest) | 2026-12-07 | Static C runtime ([PR #464](https://github.com/Duresa7/OpenTouchDeck/pull/464)), Live tile graphs ([PR #459](https://github.com/Duresa7/OpenTouchDeck/pull/459)), app look picker ([PR #461](https://github.com/Duresa7/OpenTouchDeck/pull/461)) and signed Firmware ([PR #460](https://github.com/Duresa7/OpenTouchDeck/pull/460)) |
| [v2.0.1](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v2.0.1) | 2026-12-07 | First 2.0 Windows 11 native release |
| [v2.0.0-preview.1](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v2.0.0-preview.1) (Pre-release) | 2026-11-13 | Early 2.0 preview |
| [v1.2.0](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v1.2.0) | 2026-11-08 | Current 1.x release on `release/1.x` for Windows 10 |
| [v1.1.0](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v1.1.0) | 2026-11-08 | 1.x feature release |
| [v1.0.1](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v1.0.1) | 2026-11-05 | First 1.0 patch release |
| [v0.2.0](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v0.2.0) | 2026-10-28 | Pre-1.0 release |
| [v0.1.0](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v0.1.0) | 2026-10-27 | Initial release |

On 2026-12-07, the [`v2.0.0` milestone](https://github.com/Duresa7/OpenTouchDeck/milestone/1?closed=1) closed with all 25 milestone issues closed (including [#355](https://github.com/Duresa7/OpenTouchDeck/issues/355), [#356](https://github.com/Duresa7/OpenTouchDeck/issues/356), [#357](https://github.com/Duresa7/OpenTouchDeck/issues/357), [#358](https://github.com/Duresa7/OpenTouchDeck/issues/358) and [#359](https://github.com/Duresa7/OpenTouchDeck/issues/359); [#342](https://github.com/Duresa7/OpenTouchDeck/issues/342) moved to `Later`).

### 2.0.3 (in flight)

On 2026-12-07, the [`2.0.3` milestone](https://github.com/Duresa7/OpenTouchDeck/milestone/2) contains three in-flight code PRs and two open issues:

- **Tile looks and live Number values:** [PR #463](https://github.com/Duresa7/OpenTouchDeck/pull/463) adds tile looks across the Virtual Device, editor canvas and Tile picker, plus live `widget.set` routing for Number tiles, closing [#455](https://github.com/Duresa7/OpenTouchDeck/issues/455) (PR #463 also lists fixes for [#472](https://github.com/Duresa7/OpenTouchDeck/issues/472) and [#473](https://github.com/Duresa7/OpenTouchDeck/issues/473)).
- **Spotify Plugin:** [PR #467](https://github.com/Duresa7/OpenTouchDeck/pull/467) (draft) adds the Spotify Plugin for the Virtual Device with PKCE OAuth and playback/Up next Tiles.
- **Installer fixes:** [PR #468](https://github.com/Duresa7/OpenTouchDeck/pull/468) moves old-MSI removal inside the upgrade transaction and preserves startup state on rollback, addressing [#458](https://github.com/Duresa7/OpenTouchDeck/issues/458).

Docs [PR #478](https://github.com/Duresa7/OpenTouchDeck/pull/478) (`docs/research/ui-component-references.md`) is also open on 2026-12-07.

## Next: 2.0.4

The [`2.0.4` milestone](https://github.com/Duresa7/OpenTouchDeck/milestone/3) collects the Settings/Plugin sidebar work, follow-ups deferred from the 2.0.3 PRs and patch-sized bugs recorded on 2026-12-07:

- **UI and sidebar polish**
  - [#476](https://github.com/Duresa7/OpenTouchDeck/issues/476): Settings and large Plugin pages section sidebar (four visual prototypes first, maintainer pick, then build; also referenced in [#482](https://github.com/Duresa7/OpenTouchDeck/issues/482)).
  - [#471](https://github.com/Duresa7/OpenTouchDeck/issues/471): Spotify Tile looks review follow-ups (`ready-for-agent`).
  - [#474](https://github.com/Duresa7/OpenTouchDeck/issues/474): Draw plain and GIF Tiles in the Device palette on the editor canvas (`ready-for-agent`).
  - [#484](https://github.com/Duresa7/OpenTouchDeck/issues/484): Fix New board Setup on unbundled builds and add **Show again** for Firmware consent.
  - [#485](https://github.com/Duresa7/OpenTouchDeck/issues/485): Show `status.detail` for setting-less Plugins and remove unused `Monogram`.
  - [#486](https://github.com/Duresa7/OpenTouchDeck/issues/486): Fix Look polish (`SendButton` overlays press offset, Switch look layout tests, non-Windows GIF resume).
- **Live tiles and plain widgets**
  - [#472](https://github.com/Duresa7/OpenTouchDeck/issues/472): Format plain widget values by unit (`ready-for-agent`; if closed when [PR #463](https://github.com/Duresa7/OpenTouchDeck/pull/463) merges for 2.0.3, drops off 2.0.4).
  - [#473](https://github.com/Duresa7/OpenTouchDeck/issues/473): Draw plain widget values on the Virtual Device (`ready-for-agent`; same note as #472).
  - [#477](https://github.com/Duresa7/OpenTouchDeck/issues/477): Plain widget follow-ups from `#463` round 2 review (`ready-for-agent`).
  - [#488](https://github.com/Duresa7/OpenTouchDeck/issues/488): Tie Live tile stale gap cadence to each stream's own interval.
- **Spotify and Companion reliability**
  - [#475](https://github.com/Duresa7/OpenTouchDeck/issues/475): Spotify — use one error-message map for the Plugin page and Device presses (`ready-for-agent`).
  - [#479](https://github.com/Duresa7/OpenTouchDeck/issues/479): Enforce single-instance lock in `td-app`.
  - [#487](https://github.com/Duresa7/OpenTouchDeck/issues/487): Surface editor worker `Session::changed()` errors and fix `send_problem` non-refusal copy.
  - [#489](https://github.com/Duresa7/OpenTouchDeck/issues/489): Free pending `seq` slot on oversized `td_link` requests and take link lock in `FirmwareTask`.

## Later

The [`Later` milestone](https://github.com/Duresa7/OpenTouchDeck/milestone/4) holds work beyond 2.0.4, grouped by area on 2026-12-07. Cross-milestone tracking and spec issues (`#265`, `#299`, `#482`) stay without a milestone and are linked in their areas below.

### App

- [#329](https://github.com/Duresa7/OpenTouchDeck/issues/329): Remaining Layout editor follow-ups (Controls review popover, narrow peek notice visibility and removing the old Details panel section in `docs/design.md`).
- [#342](https://github.com/Duresa7/OpenTouchDeck/issues/342): Migrate remaining Companion behavioural integration tests off `TestCompanion` to `Companion` / `Handle` (`ready-for-agent`; moved off `v2.0.0`).
- [#441](https://github.com/Duresa7/OpenTouchDeck/issues/441): Prove the Virtual Device on a real touchscreen (`ready-for-human`).
- [#442](https://github.com/Duresa7/OpenTouchDeck/issues/442): Virtual Device on Linux and macOS — optional / not planned under [ADR 0017](../adr/0017-ship-windows-only-and-keep-code-portable.md), parked until designed.
- [#480](https://github.com/Duresa7/OpenTouchDeck/issues/480): Add **New**, **Import** and **Export** to the Layout editor menu and fix menu dismissal and focus.
- [#481](https://github.com/Duresa7/OpenTouchDeck/issues/481): Add Wi-Fi network setup and Wi-Fi pairing UI to the 2.0 native app (the native-app UI side of paused `#272`).
- [#482](https://github.com/Duresa7/OpenTouchDeck/issues/482): Track adopting UI patterns from `docs/research/ui-component-references.md` ([PR #478](https://github.com/Duresa7/OpenTouchDeck/pull/478); tracking issue, no milestone).
- [#483](https://github.com/Duresa7/OpenTouchDeck/issues/483): Port `Settings > Troubleshooting`, Error log and Home **Connection help** to `td-app`.
- [#490](https://github.com/Duresa7/OpenTouchDeck/issues/490): Stabilize Brandfetch traffic-count flake and speed up the slow catalog grid test.
- [#494](https://github.com/Duresa7/OpenTouchDeck/issues/494): Remaining Windows 11 native gaps (`ToastActivatorCLSID`, off-screen move repaint, UIA rows, 200% scaling).

### Firmware

These Firmware and board-support items wait on hardware passes or on resuming Firmware feature work under the [Firmware pause](firmware-pause.md):

- [#496](https://github.com/Duresa7/OpenTouchDeck/issues/496): Schema 3/4 Live tile renderers (`meter`, `style`, sparkline) and portrait built-in fallback.
- [#497](https://github.com/Duresa7/OpenTouchDeck/issues/497): Complete GIF combined hardware pass to enable `CONFIG_TD_GIF_CAPS` and add screen dimming.
- [#498](https://github.com/Duresa7/OpenTouchDeck/issues/498): Support Spotify Tiles on physical Devices (post-2.0.3).
- [#499](https://github.com/Duresa7/OpenTouchDeck/issues/499): Remaining Bluetooth HID sink follow-ups (PR #339 nits and PR #316 host names).

#### Paused: Firmware radio work

New ESP32 Firmware features remain paused per the [Firmware pause (2026-12-05)](firmware-pause.md) (Firmware signing left the pause on 2026-12-07 via [PR #460](https://github.com/Duresa7/OpenTouchDeck/pull/460) and [ADR 0016](../adr/0016-sign-firmware-bundles.md)). These issues stay open until Firmware feature work resumes:

- [#265](https://github.com/Duresa7/OpenTouchDeck/issues/265): Spec: Wi-Fi and Bluetooth for the Device (opt-in radio build) (spec/epic, no milestone).
- [#266](https://github.com/Duresa7/OpenTouchDeck/issues/266): Radio Firmware build with internal-RAM floor and release guards (`ready-for-human`).
- [#271](https://github.com/Duresa7/OpenTouchDeck/issues/271): Firmware network service: pairing and encrypted link over TCP.
- [#272](https://github.com/Duresa7/OpenTouchDeck/issues/272): Companion Wi-Fi carrier: discovery, pairing and USB/Wi-Fi switching ([#481](https://github.com/Duresa7/OpenTouchDeck/issues/481) is the native-app UI side of `#272`).
- [#273](https://github.com/Duresa7/OpenTouchDeck/issues/273): Wi-Fi bench proof over the LAN (`ready-for-human`).
- [#278](https://github.com/Duresa7/OpenTouchDeck/issues/278): BLE Companion carrier.
- [#284](https://github.com/Duresa7/OpenTouchDeck/issues/284): `net-v2` discovery privacy: stop broadcasting a stable Device id.
- [#351](https://github.com/Duresa7/OpenTouchDeck/issues/351): Firmware transfer ownership and Layout replacement behind testable seams.
- [#449](https://github.com/Duresa7/OpenTouchDeck/issues/449): Clock options on the physical Device's idle screen.
- [#454](https://github.com/Duresa7/OpenTouchDeck/issues/454): Send a boot counter so the app can confirm a Device restart.

The real-world human verification checklist in [#299](https://github.com/Duresa7/OpenTouchDeck/issues/299) (`ready-for-human`, tracking issue without a milestone) also tracks Wi-Fi, Bluetooth and radio Device checks alongside Brandfetch and Icon pack checks.

### Plugins

- [#296](https://github.com/Duresa7/OpenTouchDeck/issues/296): Icon packs follow-ups — only the Linux theme SVG `<!ENTITY>` item remains open (`ready-for-agent`; optional / not planned under [ADR 0017](../adr/0017-ship-windows-only-and-keep-code-portable.md)).
- [#448](https://github.com/Duresa7/OpenTouchDeck/issues/448): Plugin marketplace for installable plugins (parked until designed).

### Installer

- [#492](https://github.com/Duresa7/OpenTouchDeck/issues/492): Onboard Authenticode code signing provider and publish final code signing policy.
- [#493](https://github.com/Duresa7/OpenTouchDeck/issues/493): Wire the opt-in radio Firmware bundle into the 2.0 release pipeline (gated on `#266`).

### Docs

- [#491](https://github.com/Duresa7/OpenTouchDeck/issues/491): Run `test_release_workflow.py` in CI, update `windows-evidence` UIA tabs and update `.agents/skills/verify-touchdeck-app/features/README.md`.
- [#495](https://github.com/Duresa7/OpenTouchDeck/issues/495): Update `docs/design.md` 1.x sections for 2.0 and decide catalog index refresh cadence.

## Decisions in effect

Recorded as of 2026-12-07:

- **Review bar:** Every change targets at least **8/10** with **no must-fix items** remaining before merge; non-blocking **should-fix** items are logged as follow-up issues instead of expanding the PR. See [review and merge gates](review-and-merge.md) and [CODING_STANDARDS.md](../../CODING_STANDARDS.md).
- **Release process:** Releases run from annotated `v2.*` tags on `main` through `.github/workflows/release.yml` as documented in [docs/packaging.md](../packaging.md).
- **2.0 is Windows 11 only:** Open TouchDeck 2.x builds, packages and supports **Windows 11 only**; macOS and Linux are not planned and sit as optional items in `Later`, while core crates stay portable and Linux CI keeps running ([ADR 0017](../adr/0017-ship-windows-only-and-keep-code-portable.md), amending [ADR 0011](../adr/0011-native-windows-app-in-rust-and-slint.md); 1.x remains on `release/1.x` for Windows 10 per [ADR 0012](../adr/0012-electron-and-react-leave-main-before-cutover.md)).
- **Firmware feature pause:** New ESP32 Firmware features remain paused in favour of the Virtual Device and bug fixes when hardware breaks for users ([firmware-pause.md](firmware-pause.md)).

Related: [resume guide](resume.md), [2.0 plan](native-app-plan.md), [Firmware pause](firmware-pause.md), [review and merge gates](review-and-merge.md).
