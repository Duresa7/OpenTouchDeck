# Bluetooth keyboard visibility

On 2026-12-05, the Companion work used two checks for the Device page. The block appears when the Companion carries the radio bundle or the Device reports the radio Firmware channel. Keyboard commands require the `ble_hid` capability and USB. A bundled radio build lets the page show that a normal Device needs Firmware before its keyboard can be managed. [#399](https://github.com/Duresa7/OpenTouchDeck/issues/399)

The 1.x Firmware helper detected the bundled radio build through its own version entry. The 1.x Bluetooth field used the Device's keyboard capability to decide whether to render. The 2.0 bundle check looks for a bundle marked for the requested channel. [1.x Firmware helper](https://github.com/Duresa7/OpenTouchDeck/blob/fc1672e68f77c87197697560201ee59722bfca3f/app/ui/src/lib/device/radio-build.ts), [1.x Bluetooth field](https://github.com/Duresa7/OpenTouchDeck/blob/fc1672e68f77c87197697560201ee59722bfca3f/app/ui/src/screens/layout/BluetoothField.tsx), [2.0 bundle check](https://github.com/Duresa7/OpenTouchDeck/blob/f998a9a20bd8cc1117413c704c5780104a0fa1c9/app/crates/td-companion/src/features/firmware/mod.rs#L257)

Related [M4 design](m4-design.md) and [Bluetooth keyboard privacy](ble-keyboard-privacy.md).
