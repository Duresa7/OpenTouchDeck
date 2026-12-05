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
| [#422](https://github.com/Duresa7/OpenTouchDeck/issues/422) | Signing `.tdfw` Firmware files. Consent for every file update landed in [PR #425](https://github.com/Duresa7/OpenTouchDeck/pull/425); signing is paused. |

The radio-build tickets that had already closed (#267–#270 and #274–#277) are unchanged.

## What continues

On 2026-12-05, the decision kept these commitments:

- The current Firmware keeps shipping in releases, bundled with the app.
- Firmware gets bug fixes only when it breaks for users.
- The app keeps full support for boards: setup, Layouts, Live tiles, updates and the existing Device page controls.

## Why

On 2026-12-05, the operator weighed new Firmware features against a Virtual Device. Each new kind of board feature costs Firmware work on a small memory budget, and the radio build had already stalled twice on memory and stability ([#265](https://github.com/Duresa7/OpenTouchDeck/issues/265)). A Virtual Device reuses the Device link and the Companion's existing code, and it works on a touchscreen monitor people already own ([#429](https://github.com/Duresa7/OpenTouchDeck/issues/429)).

Related: [2.0 plan](native-app-plan.md), [Bluetooth keyboard privacy](ble-keyboard-privacy.md).
