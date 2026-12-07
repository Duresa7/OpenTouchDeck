# Firmware pause (2026-12-05)

On 2026-12-05, the operator paused new ESP32 Firmware features and chose the Virtual Device for 2.0.0 instead ([spec #429](https://github.com/Duresa7/OpenTouchDeck/issues/429)). A Virtual Device makes the desktop app itself a touch deck on a PC touchscreen monitor, and the PC draws its screen ([ADR 0014](../adr/0014-the-pc-draws-a-virtual-devices-screen.md)).

## What the pause covers

On 2026-12-05, the decision paused these open feature issues. They stay open, each with a comment pointing here:

| Issue | Work |
| --- | --- |
| [#265](https://github.com/Duresa7/OpenTouchDeck/issues/265) | Spec for the opt-in radio build (Wi-Fi and Bluetooth). |
| [#266](https://github.com/Duresa7/OpenTouchDeck/issues/266) | Radio Firmware build with its RAM floor and release guards. |
| [#271](https://github.com/Duresa7/OpenTouchDeck/issues/271) | Firmware network service: pairing and the encrypted link over TCP. |
| [#272](https://github.com/Duresa7/OpenTouchDeck/issues/272) | Companion Wi-Fi carrier: discovery, pairing and switching. |
| [#273](https://github.com/Duresa7/OpenTouchDeck/issues/273) | Wi-Fi bench proof over the LAN. |
| [#278](https://github.com/Duresa7/OpenTouchDeck/issues/278) | BLE Companion carrier. |
| [#284](https://github.com/Duresa7/OpenTouchDeck/issues/284) | Discovery privacy: stop broadcasting a stable Device id. |
| [#422](https://github.com/Duresa7/OpenTouchDeck/issues/422) | Signing `.tdfw` Firmware files. Consent for every file update landed in [PR #425](https://github.com/Duresa7/OpenTouchDeck/pull/425), merged as [74a55df](https://github.com/Duresa7/OpenTouchDeck/commit/74a55df35291b03cc3c8bca71cabe14069c8e344); signing is paused. |

The radio-build tickets that had already closed are unchanged: [#267](https://github.com/Duresa7/OpenTouchDeck/issues/267), [#268](https://github.com/Duresa7/OpenTouchDeck/issues/268), [#269](https://github.com/Duresa7/OpenTouchDeck/issues/269), [#270](https://github.com/Duresa7/OpenTouchDeck/issues/270), [#274](https://github.com/Duresa7/OpenTouchDeck/issues/274), [#275](https://github.com/Duresa7/OpenTouchDeck/issues/275), [#276](https://github.com/Duresa7/OpenTouchDeck/issues/276) and [#277](https://github.com/Duresa7/OpenTouchDeck/issues/277).

## What continues

On 2026-12-05, the decision kept these commitments, as the [pause comment on #265](https://github.com/Duresa7/OpenTouchDeck/issues/265#issuecomment-7438620480) records:

- The current Firmware keeps shipping in releases, bundled with the app.
- Firmware gets bug fixes only when it breaks for users.
- The app keeps full support for boards: setup, Layouts, Live tiles, updates and the existing Device page controls.

## Why

On 2026-12-05, the operator weighed new Firmware features against a Virtual Device. Each new kind of board feature costs Firmware work on a small memory budget, and both earlier radio attempts had stopped: Wi-Fi was postponed because too little internal RAM was left, and the Bluetooth keyboard build was scrapped after crashes on the development PC ([#265](https://github.com/Duresa7/OpenTouchDeck/issues/265)). A Virtual Device reuses the Device link and the Companion's existing code, and it works on a touchscreen monitor people already own ([#429](https://github.com/Duresa7/OpenTouchDeck/issues/429)).

## Later changes

Superseded 2026-12-07: Firmware signing is no longer paused. [PR #460](https://github.com/Duresa7/OpenTouchDeck/pull/460) merged on 2026-12-07 as [a174332](https://github.com/Duresa7/OpenTouchDeck/commit/a174332f3099dcd35b4d3dd89bfbcbe2027962b2), closed [#422](https://github.com/Duresa7/OpenTouchDeck/issues/422) and recorded [ADR 0016](../adr/0016-sign-firmware-bundles.md): releases sign the normal Firmware with the release key, and the consent dialog warns before installing an unsigned file. Signed Firmware shipped in [v2.0.2](https://github.com/Duresa7/OpenTouchDeck/releases/tag/v2.0.2) on 2026-12-07. The other issues in the table above were still open on 2026-12-07.

Related: [2.0 plan](native-app-plan.md), [Bluetooth keyboard privacy](ble-keyboard-privacy.md), [M4 design](m4-design.md).
