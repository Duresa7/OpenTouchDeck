# Open TouchDeck

A touchscreen deck for your desk, and the desktop app that designs and drives it.

## Language

### Hardware

**Device**:
One Open TouchDeck that shows a Layout and runs its Tiles: a board running the Firmware, or a Virtual Device. It has a name the user gives it, an identity that never changes, and its own Layout. Say "board" or "Virtual Device" only when the kind matters.
_Avoid_: deck, your deck

**Virtual Device**:
A Device that the Companion draws on a touchscreen monitor attached to the PC, full screen on a monitor the person picks or in a floating window. It speaks the same link as a board over an in-memory Carrier, and the PC draws its screen (ADR 0014). One per PC.
_Avoid_: soft deck, screen deck, emulator

**New board**:
A board connected to the computer that doesn't run Open TouchDeck Firmware yet. It becomes a Device once Firmware is installed and it's named.
_Avoid_: blank deck, recovery deck

**Firmware**:
The software running on a board. It belongs to that board and is updated from the app. A Virtual Device has no Firmware.
_Avoid_: deck software

### Computer

**Companion**:
The background program on the user's computer that runs the Devices, Plugins and actions. It runs in the same program as the app's window.
_Avoid_: daemon, service, backend, host

**Carrier**:
How the Companion reaches a Device: USB today, Wi-Fi and Bluetooth later, and an in-memory Carrier inside the Companion for a Virtual Device. Every carrier moves the same link frames, so the link works the same on each. What a Device supports, such as Firmware updates or the Bluetooth keyboard, depends on the Device, not the Carrier.
_Avoid_: transport, connection type

### Layout

**Layout**:
All the Pages of one Device, with their Tiles.
_Avoid_: config, profile, buttons

**Page**:
One screen of Tiles on a Device.

**Tile**:
One slot on a Page. It shows something and can run an action when tapped.
_Avoid_: key, slot

**Live tile**:
A Tile whose content keeps changing with data from a Plugin, such as a graph or now playing.
_Avoid_: widget, dynamic tile

**Preset tile**:
A ready-made Tile that a Plugin offers, such as a CPU graph, a volume slider or now playing. A docs term: the UI lists them under the Plugin's name.
_Avoid_: widget

**Asset**:
An icon, image or animation prepared for a Device and stored on it.
_Avoid_: resource, media file

**Icon pack**:
An installable, licensed set of icons that the icon picker searches offline. A person installs a curated one from its row in Plugins, or imports an Iconify JSON file, and turns all of them on or off with one switch; nothing is installed by default.
_Avoid_: icon set, icon library, icon theme

**Screensaver**:
What a Device shows when nobody has touched it for a while: photos or a clock. Its settings are Off, Clock or Photos, with Start after idle.
_Avoid_: photo frame, idle screen

**Pushed copy**:
The Layout this Companion last sent to a Device, kept on the PC. Controls on a Tile only act when the Device shows exactly its Pushed copy.
_Avoid_: trusted copy, authority copy

### Plugins

**Plugin**:
A connection to something outside the app that supplies data or accepts commands, such as a CLIProxyAPI hub, the PC or media playback. Today's Plugins are built in; the code and the Companion still call them Integrations.
_Avoid_: integration, source, extension

### Connections

**Carrier**:
The way a Device and the Companion reach each other: USB, Wi-Fi or Bluetooth, or in memory for a Virtual Device. A Device keeps the same identity on every Carrier and uses one at a time.
_Avoid_: transport, connection type

**Pairing**:
A Device's approval of one Companion to reach it over Wi-Fi or Bluetooth, given once by entering the code the Device shows. It lasts until someone removes it. A Device keeps at most four; the UI lists them as its paired computers.
_Avoid_: bond (see Keyboard host), trust, registration

**Pairing mode**:
The time a pairing window is open on a Device. Only then does the Device name itself on the network; at other times only the Companions it is paired with can recognise it.
_Avoid_: discoverable, visible mode

**Bluetooth keyboard**:
The radio build's way for a Device to type keys and media keys on other computers and phones over Bluetooth, with no Companion involved. It is off until the person turns it on.
_Avoid_: BLE HID, Bluetooth mode

**Keyboard host**:
A computer or phone the Device's Bluetooth keyboard types on. A person adds one by typing on it the 6-digit code the Device shows, and it stays until someone forgets it. The UI says "computer or phone" and uses the verb "add".
_Avoid_: bond, paired device, Pairing (that is a Companion's approval)

**Action sink**:
The destination of a Tile's keys or media keys: the Companion (`link`) or the
Bluetooth keyboard's computer or phone (`bluetooth`). The Tile action picker offers it as “Type over Bluetooth”.
Omitting the sink keeps the Companion destination.
