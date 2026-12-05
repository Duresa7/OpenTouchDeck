# The PC draws a Virtual Device's screen

Decided 2026-12-05. Amends ADR 0004 for Virtual Devices only. Boards keep ADR 0004.

A Virtual Device is a Device that the Companion shows on a touchscreen monitor attached to the PC ([#429](https://github.com/Duresa7/OpenTouchDeck/issues/429)). Its screen is a window on that PC, so the PC draws it: a Slint deck renderer in the app draws its Tiles, Live tiles, GIFs, idle screen and dimming, following the Firmware's drawing rules.

The Virtual Device still speaks the Device link. An engine inside the Companion exchanges the same link messages as the Firmware over an in-memory Carrier. It handles Layout transfer, Assets, `v2.live.set` and the idle and photo messages. It sends `press`, `v2.input` and `key.report` when someone touches the screen, and `v2.page` when the Page changes, as ADR 0008 describes. The Companion opens a normal link Session over that Carrier. Layout send, the live router, the Volume and Media controls, the key mirror and command approval (ADR 0006) therefore run the same code for a board and a Virtual Device.

ADR 0004 rejected streaming frames because a full frame costs about a second of USB-Serial/JTAG bandwidth and the link also carries taps. Neither applies here: the frames never leave the PC.

## Considered options

- **Stream frames to the window over the link, as ADR 0004 rejected for boards.** No reason to: the window is in the same process.
- **A separate renderer that reads the Layout directly and skips the link.** Fewer moving parts at first, but Live data, controls, key typing, approval and Send to Device would each need a second path for Virtual Devices.
- **Run the Firmware's LVGL UI on the PC.** Pixel-exact, but adds a C toolchain and LVGL to the app, and the Firmware's UI is tied to its board.
- **An engine that speaks the link, drawn by Slint.** Chosen.

## Consequences

- New kinds of live Tile need drawing code in both the Firmware and the Slint renderer. With the Firmware paused (2026-12-05), new kinds may land on Virtual Devices first; boards show them as "Needs Firmware x.y", as ADR 0004 describes.
- The renderer can only match the Firmware if it follows the Firmware's theme, geometry and label rules. The shared Tile geometry and its vectors keep layout positions equal; tests name the Firmware behaviour they mirror.
- The Virtual Device needs OS integration the board did itself: a window that never takes focus, monitor tracking, and key typing through the Companion's existing key mirror. Windows first; Linux and macOS later ([#442](https://github.com/Duresa7/OpenTouchDeck/issues/442)).
- Dimming and sleep are software overlays, because the PC can't reliably control an external monitor's backlight.
