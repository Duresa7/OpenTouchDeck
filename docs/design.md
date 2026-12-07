# Design system

> The React UI this page names (`app/ui/...`) is on the `release/1.x` branch ([ADR 0012](adr/0012-electron-and-react-leave-main-before-cutover.md)). The 2.0 Slint screens follow the same design.

This is the look of Open TouchDeck: the desktop app and the screens the Firmware draws on a Device. Every UI ticket follows it. The tokens live in [`app/ui/src/styles/tokens.css`](../app/ui/src/styles/tokens.css), and this page explains each one, then shows how the parts are built from them.

Words follow [`GLOSSARY.md`](../GLOSSARY.md). Every user-visible string comes from [`docs/copy.md`](copy.md). Strings quoted on this page describe a state; where one differs from the copy guide, the copy guide wins.

## Rules from review

These rules come from the maintainer's corrections to the 2.0 app. They win over anything later on this page that disagrees with them. Each one keeps its reason and, in a comment, the date and the words it came from.

### Spacing & layout

- **Content never stretches across a wide window.** A detail or settings page is at most `Theme.column` wide (760 px, 1160 px from text size 1.5×). A page of cards or tiles is at most `Theme.wide-column` (1200 px). Past that, the window stays empty. Cards, strips and bars are as wide as their content, never as wide as the window. Header actions sit beside the title, never pinned to the far edge. Check every UI change at 1920 and 2560 px wide, at text size 1× and 2.25×; anything stretched or sparse at 2560 is a bug. `screens_tests/layout_caps.rs` checks the caps.
  Why: long, mostly empty boxes look unfinished and waste space on wide monitors ("so much dead space", "things are so long when they don't have to be").
  <!-- 2026-12-06: "what's up with all these long empty like rectangular boxes you keep doing" (said three times: icon packs, Device settings Save bar, the System plugin card) -->

### Interaction

- **A popover opens where there's room, and its arrow points that way.** When the window has free space to the right of the trigger, the popover opens beside it; otherwise it opens below. The trigger's chevron points the way it opens: right, left, up or down. A down chevron only ever marks a list that really drops down.
  Why: a down arrow on something that opens to the side is misleading ("it's not truly a drop-down").
  <!-- 2026-12-06: "the arrow like on the drop-down thing is kind of deceiving… it's not truly a drop-down"; later "you could still have the drop down arrow, just a bit misleading" -->
- **Settings save themselves.** A change is saved the moment it's made. A small ✓ Saved appears in that row, then fades. Never a Save button and never a Save bar.
  Why: a Save bar is one more long, empty box and one more step ("the save should disappear… it doesn't need this long bar").
  <!-- 2026-12-06: "on the device settings page, like the save should disappear, and it doesn't need this long bar" -->
- **The font choice is a dropdown.** Wherever a user picks a font (Tile labels, clock faces), use a select listing the fonts, not a row of boxes or segments.
  Why: a row of boxes takes room and can't grow when fonts are added (the list grew from five to twelve).
  <!-- 2026-12-06: "for fonts, it should be a drop-down box rather than it being like separate boxes and support… about 12 different fonts" -->
- **Each setting and status lives on one page.** Never show the same control or status on two pages.
  Why: repeating it is redundant ("App update: You're up to date" in About and "Check for updates" in Settings).
  <!-- 2026-12-06: "it feels kind of redundant to have like app update. You're up to date in the about settings, and then in the settings page, you have check for updates" -->

### Navigation

- **Tabs across the top, and a back arrow on every page below them.** The main sections are tabs in a bar across the top of the window. Every page reached from another page shows a ← back arrow with the parent's name at its top left, at `Theme.page-margin`. The Layout editor is the exception: its back arrow sits on the editor's own left edge, above the Layout menu, so the two line up.
  Why: without an arrow it isn't noticeable how to go back a page.
  <!-- 2026-12-06: "have the home layout setup… on the top rather than be like a sidecard. Kind of like a tab approach"; "it's not really noticeable how to go back a page… maybe have some sort of arrow" -->

### Color

- **Every colour a user picks has a full picker.** Tile backgrounds, Live tile accents, clock colours: each opens a colour picker with a hex box. Preset swatches may sit beside it as shortcuts, never as the only choice.
  Why: people should be able to choose any colour, not only the presets.
  <!-- 2026-12-06: "people should be able to select custom colors, not like these preset colors that we have here" -->
- **Plugin and icon pack icons are in colour.** With the accent-blue primary action, this is an exception to "only lit things have colour" below.
  Why: grey icons in a grid look alike and dull; colour makes each one easy to find.
  <!-- 2026-12-06: "please add some color to these icons" -->

### Plugins

- **Plugins and icon packs are an app grid.** Each one is a fixed-size tile like an app on a phone's home screen: a rounded-square icon in its own colour, with the name under it. Use the official logo where one exists (CLIProxyAPI, Brandfetch), a real media or volume icon, and the logo of the operating system for PC. A category bar sits on top. A long category ends with **Show all (N)** instead of growing. Size, icon count and licence go on the detail page, never on the tile. Plugins beyond the built-in ones are installed from here, like an app store.
  Why: long list cards waste space and bury the icons ("treat this like kind of like an app store").
  <!-- 2026-12-06: "maybe we do like how like Apple has like their apps like layout"; "the system card is way too long"; "put the size and the amount… inside when you click on the icon"; 2026-12-06 grill: integrations "should be kind of like tiles and categorized", "missing icons… should use their official icon" -->

### Status

- **No connected count and no green dot beside a name.** Never show "2 connected" or a green light beside a Device name or page title. A connected Device shows it with its lit screen. Status lights appear only for states that need you.
  Why: the lit screen already says the Device is connected, so a count or dot repeats it.
  <!-- 2026-12-06: "remove the green dot next to the name and also remove the 2 connected… we shouldn't have that" -->
- **Long actions show their progress.** Send to Device, Install and Update show progress inside their button (a ring or a bar) while they run, then the result. Never just a word that appears at the end.
  Why: without it there's no sign that anything is happening ("an animation that shows a progress of it being sending").
  <!-- 2026-12-06: "it's saying sent. We should have like an animation that shows like kind of like a progress of it being sending" -->

### About

- **Technical details stay out of the way.** Licences, component lists, "Made with Slint" and build details never sit on a main page. They go behind a link in About, beside a GitHub icon that links to the repository.
  Why: most people don't need that information on screen.
  <!-- 2026-12-06: "I don't even think we need to keep this type of information made with slint… We can have a licensing there, but… hidden"; "have the GitHub icon in the about section" -->

## Native Layout editor

The 2.0 editor uses a Page filmstrip, Device canvas and bottom toolbar. The
Session owns Page and Tile selection. The toolbar switches between a Page group
and a Tile group, named for screen readers. Popovers sit above the toolbar and
scroll internally; the Device fitting reserves the toolbar's height. At 800 px,
secondary actions move into More. Below 800 px the Action and Look buttons move
there too. Orientation and Preview stay in More whenever the canvas is narrow.
Escape closes the current popover before clearing Tile selection. Controls
status stays above the canvas, and GIF work belongs to its Tile.

## The direction: Backlit

**The app is the desk, and each Device is a lit object sitting on it. Only lit things have color.**

A Device is a 5-inch, 1024 × 600 touchscreen with a black glass bezel. The app draws it as that object, on a quiet desk mat, so the Device is always the brightest and most colorful thing in the window. The chrome around it is the unlit case: solid, small and grey. Color appears only where something glows: the Device's screen, the status lights and your focus.

### Principles

1. **Only lit things have color.** The screen, the status lights and the focus ring glow. Everything else is ink on a surface. The primary action, such as Send to Device and Edit Layout, uses the accent blue. Plugin and icon pack icons are the other exception (see [Rules from review](#rules-from-review)).
2. **The Device is an object, not a card.** It has a bezel and a contact shadow. No light spills onto the mat, and no rounded panel wraps it.
3. **Chrome is small, solid and quiet.** Navigation, the inspector and dialogs never compete with the screen. Surfaces are opaque. No blur and no translucent panels: blur over a busy dark screen hurts legibility and costs GPU time in Electron.
4. **The app borrows the Device's vocabulary.** The pager pill marks the current Page, Preset tiles are drawn in screen colors, and the app and the Firmware share one typeface, Archivo.
5. **Each color has one meaning.** Green means connected. Amber means something waits for you. Blue is the Device's accent and your keyboard focus. Selection in the app's own chrome uses ink, so blue stays unambiguous.
6. **Status is a light plus words.** Never color alone.
7. **Disabled looks different from quiet.** A secondary action and a meaningful empty value use secondary text. Disabled controls lose their edge and fade further.

## Tokens

Components use semantic tokens only. The `--palette-*` values exist so the semantic tokens can derive from them; don't use them in components. Never write a raw color in a component.

Light is the default. Dark follows `prefers-color-scheme`. The Appearance setting forces a theme by setting `data-theme="light"` or `data-theme="dark"` on `<html>`. The two dark blocks in `tokens.css` must stay identical; the contrast script checks this.

### Palette

| Token | Value | Role |
| --- | --- | --- |
| `--palette-ash-felt` | `#e4e6e9` | Light desk mat |
| `--palette-night` | `#000000` | Dark desk mat: true black. The bezel's edge highlight and shadow set the glass apart from it |
| `--palette-bezel` | `#15171a` | The Device's black glass, both themes |
| `--palette-screen` | `#081018` | The Device's screen background |
| `--palette-backlight` | `#58a8ff` | The Device's accent, selection on the Device, dark-theme focus |
| `--palette-live` | `#40d890` | Connected |
| `--palette-signal` | `#ffb020` | Something waits for you: updates, Needs Firmware |

### App colors

| Token | Light | Dark | Use |
| --- | --- | --- | --- |
| `--mat` | `#e4e6e9` | `#000000` | Window background |
| `--mat-grain` | 0.045 | 0 | Opacity of the felt grain over the mat; none on black |
| `--surface` | `#f6f7f8` | `#262d35` | Nav rail, inspector rail, Settings categories, Integrations list |
| `--surface-raised` | `#ffffff` | `#2c343d` | Dialogs, popovers, the Update icon, inputs, secondary buttons |
| `--surface-inset` | `#eceef0` | `#1b2026` | Grouped Settings rows, change list, tracks |
| `--ink` | `#1a1d22` | `#eef1f5` | Primary text and icons |
| `--ink-2` | `#565d68` | `#a3acb8` | Secondary text, enabled secondary actions such as **+ Page**, meaningful empty values such as "Nothing" |
| `--ink-disabled` | `#a3a9b1` | `#5f6873` | Disabled text only |
| `--line` | ink at 11% | ink at 9% | Hairlines, rings around raised surfaces |
| `--line-strong` | ink at 20% | ink at 17% | Secondary button border |
| `--line-control` | `#7f858e` | `#7d8591` | Edges that identify a control: inputs, selects, switch off, slider thumb ring |
| `--fill-hover` | ink at 5.5% | ink at 6% | Hover, segmented track |
| `--fill-active` | ink at 9% | ink at 10% | Current nav button, open trigger, Add Tile while open |
| `--fill-disabled` | ink at 4% | ink at 4% | Disabled button fill |
| `--accent` | `#1f6fd1` | `#58a8ff` | Current Page pill, progress, slider fill |
| `--focus-ring` | `#2f7bd9` | `#58a8ff` | The one focus ring |
| `--live-led` / `--live-ink` | `#2fbf71` / `#17804a` | `#40d890` / `#40d890` | Connected light / switch on |
| `--led-off` | `#8a919b` | `#6e7884` | Not connected light |
| `--signal-led` / `--signal-ink` / `--signal-tint` | `#f5a000` / `#8a5600` / `#fdedc8` | `#ffb020` / `#ffc65a` / amber at 14% | Update dot, Firmware update badge |
| `--danger-ink` | `#b42a32` | `#ff7b80` | Clear Tile |
| `--button-primary-bg` / `-ink` | `#1a1d22` / `#ffffff` | `#eef1f5` / `#15191e` | Primary button, tooltip |
| `--scrim` | `rgba(20, 24, 30, 0.28)` | `rgba(8, 10, 14, 0.55)` | Behind dialogs |

The light `--focus-ring` is a step lighter than `--accent` on purpose. It's the one blue that clears 3:1 both on the light mat and on the dark screen, so the same ring works on a Tile.

### Screen colors

The Device's screen is a backlit LCD, so these are the same in both themes. The Firmware uses the same values. Every one is RGB565-exact; the table with each RGB565 value is under [Device translation](#device-translation).

| Token | Value | Use |
| --- | --- | --- |
| `--screen-bg` | `#081018` | Screen background |
| `--screen-tile` | `#182030` | A Tile |
| `--screen-tile-raised` | `#202c40` | A pressed Tile on the Device, the selected Tile in the editor |
| `--screen-track` | `#303848` | The empty part of bars and progress |
| `--screen-pager-idle` | `#606470` | Pager dots for the other Pages |
| `--screen-outline` | `#282c30` | Ring around a Tile that needs newer Firmware |
| `--screen-ink` | `#f0f0f8` | Labels and values |
| `--screen-ink-2` | `#9098b0` | Page title, Tile labels under an icon, second lines |
| `--screen-accent` | `#58a8ff` | Selection, current pager pill, default graph and bar color |
| `--screen-live` | `#40d890` | Running light |
| `--screen-signal` | `#ffb020` | Stopped light, "Needs Firmware" |
| `--screen-danger` | `#ff5860` | Errors on the Device |

**Tile colors** are the backgrounds a user can pick for an action Tile. Labels on them use `--screen-ink`.

| Token | Value |
| --- | --- |
| `--tile-color-violet` | `#483cc0` |
| `--tile-color-green` | `#107050` |
| `--tile-color-blue` | `#205cb8` |
| `--tile-color-red` | `#b02830` |
| `--tile-color-orange` | `#a05810` |
| `--tile-color-slate` | `#606470` |

**Live tile accents** color a graph line and a bar fill. The default is the backlight.

| Token | Value |
| --- | --- |
| `--tile-accent-backlight` | `#58a8ff` |
| `--tile-accent-violet` | `#a08cff` |
| `--tile-accent-coral` | `#ff8868` |
| `--tile-accent-mint` | `#60d4c0` |

**Offline preview.** `--screen-offline-opacity` (0.7) and `--screen-offline-grayscale` (1) draw a Device that isn't connected: its saved Page at 70% over `--screen-bg`, with all color removed. Unlit things have no color, but the Layout stays readable. This is how the app pictures an unplugged Device; the Firmware never uses it.

### Type

One family, Archivo, at two widths. `--font-ui` is `'Archivo Variable', 'Archivo', 'Bahnschrift', 'Segoe UI', system-ui, sans-serif`.

- **Text** (`--stretch-text`, 100%): everything by default.
- **Nameplate** (`--stretch-plate`, 118%, weight 620): Device names, page titles and dialog titles. Wide, flat-sided lettering, like a badge on hardware.

| Size token | Size / leading | Tracking | Use |
| --- | --- | --- | --- |
| `--text-12` | 12 / 16 | +0.01em | Field labels, captions, badges, Settings row hints |
| `--text-14` | 14 / 20 | 0 | Body, buttons, status |
| `--text-16` | 16 / 22 | −0.004em | Inspector title, Integration name, empty-state body |
| `--text-18` | 18 / 24 | −0.008em | Device names, dialog titles (nameplate) |
| `--text-24` | 24 / 28 | −0.014em | Page titles, one Device's name on Home, empty-state title (nameplate) |
| `--text-36` | 36 / 40 | −0.022em | Reserved for onboarding |

Each size has `--leading-*` and `--track-*` tokens. Weights are `--weight-regular` 420, `--weight-medium` 520 and `--weight-semibold` 620. Numbers that update (volume, progress, megabytes) use `font-variant-numeric: tabular-nums`.

### Spacing, radius and elevation

Spacing is a 4 px grid: `--space-1` 4, `-2` 8, `-3` 12, `-4` 16, `-5` 20, `-6` 24, `-8` 32, `-10` 40, `-12` 48, `-14` 56, `-16` 64.

Radius follows physical hierarchy: the bigger and more physical a thing is, the rounder.

| Token | Value | Use |
| --- | --- | --- |
| `--radius-chip` | 999px | Badges, progress, pager |
| `--radius-control` | 8px | Buttons, inputs, nav buttons |
| `--radius-group` | 12px | Update icon, grouped rows, popovers |
| `--radius-sheet` | 16px | Dialogs, the Integrations list |
| `--radius-tile` | 18px | Tiles, in screen pixels at 1024 × 600 |

The Device's case is `--bezel` with a 1px `--bezel-edge` highlight (white at 7%). It scales with the width it's drawn at. Multiply each ratio by that width in px: `--bezel-pad` 0.034 is the bezel thickness, `--bezel-radius` 0.049 the case corner and `--bezel-screen-radius` 0.012 the glass corner.

| Token | Use |
| --- | --- |
| `--shadow-device` | A Device on the mat: a 1px contact line, a tight shadow and a wide ambient one |
| `--shadow-device-lifted` | A Device on Home under the pointer: 2px higher, longer shadow |
| `--shadow-float` | Toasts and error cards, menus, the editor's banner, switch and slider thumbs |
| `--shadow-float-filter` | The Update icon. It's clipped, which would cut a box-shadow, so it casts this drop-shadow from its wrapper |
| `--shadow-dialog` | Dialogs and popovers, always with a 1px `--line` ring |

### Focus

`--focus-ring-width` (2px), `--focus-ring-offset` (2px) and `--focus-ring` make the one focus ring. Every focusable element gets it from a single `:focus-visible` rule:

```css
:focus-visible {
  outline: var(--focus-ring-width) solid var(--focus-ring);
  outline-offset: var(--focus-ring-offset);
}
```

A few places change where the ring is drawn. All of them keep the token's color and width:

- **Swatches** push the ring 4px further out, so it sits outside the chosen ring instead of on top of it.
- **The slider** draws the ring on its thumb, because the focused element is the thumb's hidden input.
- **The editor canvas** is scaled, so its rings divide by the canvas scale to stay 2 app pixels wide. On a Tile the ring sits inside the Tile edge. The selection ring sits outside, so a selected Tile with focus shows both.

## Window frame

> Note added 2026-11-13: this section describes the 1.x Electron window. The 2.0 window is drawn by `td-app` in Slint and has no browser tab; on Windows 11 22H2 and later it uses Mica through DWM (`app/crates/td-app/src/look/win.rs`, [the Windows 11 guide](research/windows-11-native.md)). Rewrite this section when the 2.0 frame is final.

The Electron window draws the desk mat to the top edge on Windows and Linux,
using a hidden title bar and Window Controls Overlay. The system owns the caption
buttons and their hover behaviour (including Windows Snap layouts). The window
keeps the title **Open TouchDeck** for the taskbar and assistive technology.

A thin drag strip occupies the reported `titlebar-area-*` rectangle. Drag,
double-click and the system menu use Electron's native drag region; interactive
controls inside it are `no-drag`. All screens and modal content reserve the
reported top inset, including after resize, maximize, fullscreen or scale changes.
Browser tabs reserve none. The hidden app menu keeps its keyboard shortcuts.
Caption backgrounds and glyphs follow Appearance immediately; Match Windows
also follows system theme changes. No Mica or acrylic is used.

## Components

Each part below is in the reference prototype; [Reference prototype](#reference-prototype) lists the screenshot for each state.

### Nav rail

> **Replaced in 2.0** by tabs across the top and a back arrow on every page below them ([Navigation](#navigation)). The rail below describes 1.x.

The rail isn't in the reference prototype. It's variant C of the Layout editor prototype on the `prototype/layout-editor-variants` branch.

- Docked to the window's left edge for its full height, below the drag strip in the Electron window (see [Window frame](#window-frame)): 64 wide, `--surface`, with a 1px `--line` right edge. Every screen lays out to its right, from 800 × 600 up. Nothing on a screen moves it: not switching screens, not scrolling, not the Details panel opening or closing.
- Home, Layout, Integrations and Settings sit at the top, 12px down with 2px gaps, centred in the rail. The Update icon sits at the bottom, 12px up.
- Buttons are 36 × 36, radius 8, with a 20px Lucide icon at stroke 1.9 in `--ink-2`. Hover: `--fill-hover` and `--ink`. Current: `--fill-active` and `--ink`, with `aria-current="page"`. Settings is current while its page is open.
- A tooltip to the right of each button names it after a 500ms delay. Later tooltips open instantly while the pointer stays in the rail.
- It comes first in the tab order, before the screen's content.
- Toasts and error cards centre on the content to the right of the rail, 24px up from the bottom.
- Onboarding hides it but keeps its column, so the screen behind doesn't shift.

### Update icon

At the bottom of the nav rail, centred in it. Open, its label runs out to the right over the screen, so nothing it does moves the nav icons. Only the visible part of the icon takes clicks. It isn't rendered when no update exists.

| State | Icon | Label |
| --- | --- | --- |
| Available | Refresh icon with an 8px `--signal-led` dot | Update available |
| Downloading | 22px progress ring: track `--line-strong`, fill `--accent`, stroke 2.5. No dot | Downloading… {pct}% |
| Ready | Refresh icon with the dot | Ready to restart |

- Closed, it shows a 44 × 44 icon. It opens to show the label on mouse hover and on keyboard focus, and closes on leave and blur. Touch never opens it; a tap goes straight to the dialog.
- It's always laid out at full width and `clip-path: inset()` reveals it, so opening it costs no layout. The clipped part takes no pointer hits. Open, the clip reaches past the edge far enough to show the focus ring.
- The button's `aria-label` is the label. The visible label is `aria-hidden`.
- Clicking it opens the Update dialog at the current step.

### Update dialog

440 wide, 24px padding, `--radius-sheet`, `--surface-raised`, a `--line` ring and `--shadow-dialog` over the scrim. The title is nameplate 18/620.

1. **Offer.** The version as the title, the current version under it, then a "What's new" heading over a change list in a `--surface-inset` group. Buttons: Later (secondary) and Update (primary). Nothing downloads before Update.
2. **Downloading.** A 6px progress bar (`--surface-inset` track with a `--line` ring, `--accent` fill drawn with `scaleX`) and a 12px tabular row with megabytes and percent. Hide closes the dialog; the download continues and the Update icon shows its ring.
3. **Ready.** Titled **Ready to restart**. The body names the version and says what restarting does. Buttons: Later and Restart (primary).

Opened from the keyboard, focus lands on the first control. Opened with the pointer, focus goes to the dialog itself, so no ring appears. Escape closes it and focus returns to the Update icon. Each dialog has at most one primary button.

### Settings

A full screen, like Home or Integrations, reached from the rail's Settings icon. Switching to it never animates.

- **Categories** in a 232-wide `--surface` column right of the nav rail, with a 1px `--line` right edge, sticky to the window's height: the nameplate title "Settings", then **General**; a **Devices** label over one entry per Device, named by it; an **App** label over **Paired browsers**, **Troubleshooting**, **Errors** and **About**. Labels are 12/620 `--ink-2`. An entry is 36 tall with a 16px icon and its name in 14/520 `--ink-2`; hover is `--fill-hover`, the current one `--fill-active` in `--ink` with `aria-current="page"`. **Errors** shows its count in a `--danger-ink` pill. Below 760 wide the column sits above the content.
- **Content,** at most 760 wide with 40 × 48 padding: a 24/620 nameplate page title, which takes focus when the category changes, and an optional `--ink-2` lede. Sections have a 14/620 heading over a group of rows in `--surface-inset` with a `--line` ring. A row is at least 56 tall: title 14/520 and an optional 12px hint in `--ink-2` on the left, the control on the right. Rows inside a group are split by a `--line` hairline. Controls in rows: a switch, a segmented control (the theme: System, Light, Dark) or a secondary button.
- **A Device's page** is titled with its name, its status as the lede. Its fields sit in `--surface-inset` cards with 16px padding and 20px between fields, under the headings General (Name, Orientation), Screen (Brightness, with the value tabular at the label's right; Photo frame, a switch, then Start after and Folder when on), Wireless (Wi-Fi, Bluetooth keyboard) and Firmware (the version and its status with Update and Restart, then the Firmware build). A Device that isn't connected leads with a `--signal-tint` line asking to plug it in.
- **Errors** lists what went wrong since the window opened, newest first, at most 50: a `--surface-inset` card each with the message in 14/520, the time and where in 12px `--ink-2`, a Copy icon button, and the detail in a `--surface-raised` monospace block. **Clear** empties it.

### Home

Home has no headline. The Devices are the content, centered on the mat.

- **One Device:** drawn 560px wide, name at 24 nameplate.
- **Two or three:** 312px each, in one row with 56px gaps.
- **More than three:** the row wraps. Not prototyped yet.
- **Caption under each Device**, aligned to its left edge: the name in nameplate 18/620, cut with an ellipsis. There is no status light: the lit screen says the Device is connected, and screen readers hear the name with its status. A Device that isn't connected shows its status words and when it was last seen. A Firmware update adds the amber badge.
- **The Device is the button.** Clicking it opens its Layout. On a fine pointer it lifts 2px with `--shadow-device-lifted`.
- **Connected:** the lit screen.
- **Not connected:** the saved Page stays visible through the offline preview tokens. The status and last-seen words show under the name.
- **Controls need Send to Device:** a connected Device whose controls wait for **Send to Device** keeps its status row and adds a second row under it: a `--signal-led` light with its words, then a small secondary **Review Layout** button. After Send to Device it shows a `--led-off` light with "Checking controls…" until the Companion reports a match, or a `--signal-led` light with "Couldn't check…" when the Companion can't read the Layout. Both are polite live regions, and the light sits on the first line when the words wrap.
- **No Devices:** a switched-off Device silhouette, 360px at 55% opacity, then a nameplate title, a 16px body in `--ink-2` that asks for a USB data cable, a 14px line about New boards, and a secondary **Connection help** button. No promise about how long detection takes. Max width 440.

### Layout editor

A grid of the canvas and the Details panel on the right edge, 340 to 600 wide, resized from its left edge.

**Hiding the Details panel.** The panel button at the right end of the header hides it. The panel slides out to the right over `--duration-expand` with `--ease-drawer`, keeping its width so nothing inside squeezes, and the canvas takes its room. Selecting a Tile (a click or Enter, not the press that starts a drag), **Add Tile**, an empty cell, **Review** in the controls notice, or an approval waiting for this Device brings it back. Hiding it ends Add Tile.

**Header,** 64 tall over the canvas: the Device's name on the left in nameplate 18/620 with a 32px pencil icon button in `--ink-2` after it, then on the right the orientation buttons, Preview, the Layout menu, **Add Tile** (a secondary button with a plus icon), **Send to Device** and the Details panel button. There is no save state and no connection light. The pencil's tooltip and Send to Device say when the Device isn't connected, and screen readers hear the connection with the Device's name.

**Renaming.** The pencil swaps the name for a 240-wide input at the same size, its text selected. Enter or leaving the field saves the name to the Device; Escape keeps the old one. Enter and Escape put focus back on the pencil. A name the Device refuses keeps the field open with the reason in a small raised card under it, in `--danger-ink`.

**Send to Device** shows only while the Layout has changes the Device lacks, or while its controls need a send. A click turns it into a spinner and "Sending…", then a check and "Saved" for 1.6 s, then it folds to nothing. Its width follows its words, measured, and slides over `--duration-expand` with `--ease-drawer`; it folds over `--duration-collapse`, and each new look fades in over `--duration-label`. The spinner turns once per `--duration-spin`. The Layout menu's **Send to {device}** sends again without a change.

**Canvas.** The Device, centered, drawn between 420 and 680 wide to fit, or up to 860 with the Details panel hidden, with no light spill. Under it, 32px down, the Page tabs: 34 tall, `--ink-2`; the current tab is `--ink` with an 18 × 4 `--accent` pill 6px below, the same shape as the Device's pager. **+ Page** follows in `--ink-2`; it's an enabled action, so it never uses the disabled color.

On the canvas, the editor adds marks the Device never draws, in screen pixels:

- **Selected Tile:** `--screen-tile-raised` with a 5px `--screen-accent` ring 6px outside it.
- **Empty cell:** a 3px dashed `--screen-pager-idle` outline at `--radius-tile` with a 44px plus in `--screen-ink-2`. Clicking one opens Add Tile for that cell.
- **Add Tile target:** the cell gets a 5px solid `--screen-accent` outline, a `--screen-tile` fill and an accent plus.

**Controls notice.** Above the Device on the canvas, at most 680 wide, while the open Device's controls wait for **Send to Device**: `--signal-tint` with a `--line` ring and `--radius-group`, a 14/620 `--signal-ink` title led by a `--signal-led` light, one 12px paragraph in `--ink` whose last sentence is `--ink-2`, and one small secondary button on the right. The canvas counts the notice's full height when it fits the Device. Below 700 tall, the canvas over the Device pads 16 on top and spaces its parts 16 apart while any notice shows, and the notice pads 8 × 12. When the Device is already at its 420 minimum, the notice gives up height before anything else and scrolls inside itself, never below its title and one line, so the Page tabs and the status line stay in the window. While Checking it's one `--surface-raised` line with a `--led-off` light. When the check can't read the Device it's the same line in `--ink` with a `--signal-led` light. The inspector's Page details then start with a **Controls** list in a `--surface-inset` group: each row names the Tile, its Page, the Integration and account, and its controls, and selects the Tile. Unknown names use `--danger-ink`.

**Status line.** Under the Page tabs, 12px `--ink-2`. It reports refusals, imports and sends. A load from the Device shows nothing there, but screen readers still hear it.

**Error card.** An error pops up as a toast card at the bottom centre of the content right of the nav rail instead of a line: the error icon in `--danger-ink`, the message, where it happened in 12px `--ink-2`, and a small **Details** button that opens **Settings > Errors**. It stays 10 s, longer while the pointer rests on it. The status line keeps the words for screen readers only.

**Page details.** The Page name, then **Grid**: an 8 × 8 board of 4px-gapped squares, 220 wide, with the size in words at the label's right. Squares up to the current size are `--accent`; hovering or focusing a square previews its size at 40% `--accent` and names it, and a click, Enter or Space sets it. Only one square is in the tab order, and the arrow keys, Home and End move between them. The footer, pinned to the bottom, holds Remove Page: a quiet-danger trash icon that asks “Remove “{page}”?” on the first click and removes on the second.

**Inspector.** `--surface` with a 1px `--line` left edge, 20px padding and 20px between fields. The head has a 44px Tile thumbnail in screen colors, the Tile's name at 16/620 and a 12px line saying what it is and where. The footer stays pinned to the bottom while the fields scroll: Duplicate on the left, Clear Tile (quiet danger) on the right.

| Action Tile | Live tile |
| --- | --- |
| Label | Label |
| Icon: the icon, its name, Change | Integration, a select led by the Integration's icon |
| Background: Default, the six Tile colors and a custom color picker | Value |
| Size: 1 × 1, 2 × 1, 2 × 2 | Display: Graph and value, or Value only (graph Tiles) |
| When tapped | History (graph Tiles) |
| When held. "Nothing" is a real choice and uses `--ink-2` | Accent: the four Live tile accents as shortcuts, and a custom color picker |
| | Size. Sizes the Tile can't draw are disabled |

**Add Tile** replaces the inspector while it's open, so the Page and the target cell stay in view. A popover from the header button would cover the canvas.

- The head says where the Tile goes: the row, column and Page. On a full Page it says the Tile starts a new Page.
- **Action:** the action kinds in a two-column grid. Each is a bordered button with a 32px icon tile in screen colors, a 12/620 name and a 12px `--ink-2` line.
- **Preset tiles:** grouped under each connected Integration, drawn as Preset tile previews.
- Cancel sits in the pinned footer, and Escape also cancels. Picking a choice places the Tile and selects it, so the inspector shows its fields.
- While it's open, the Add Tile button shows `--fill-active` and `aria-expanded="true"`.

### Integrations

> **Replaced in 2.0** by the Plugins page: an app grid of colored icon tiles under a category bar ([Plugins](#plugins)). It's no longer a list.

The Custom Integration's line says what the user gets, not how it works; URLs, JSON and commands belong to its setup flow.

### Buttons

| Kind | Look |
| --- | --- |
| Secondary, the default | 34 tall, 14px padding, `--surface-raised`, a 1px `--line-strong` border, `--ink` at 14/520. Hover mixes in 5% ink |
| Primary | `--button-primary-bg` and `--button-primary-ink`: ink, not blue. One per dialog |
| Quiet danger | No border or fill, `--danger-ink` |
| Small | 28 tall, 10px padding, 12px text |
| Icon | 32 × 32, no border or fill, `--ink-2`; hover `--fill-hover` and `--ink` |
| Open toggle | `--fill-active` while `aria-expanded="true"` |
| Disabled | No border, `--fill-disabled`, `--ink-disabled`, `cursor: not-allowed`, no press |

Pressing a button scales it to `--press-scale`. The 2.0 app draws buttons in the chosen look ([Looks](#looks)).

### Fields

- **Label:** 12/620 `--ink-2`, 8px above the control.
- **Input and select:** 36 tall, radius 8, a 1px `--line-control` edge on `--surface-raised`. A select is a button showing the value and an up-down chevron in `--ink-2`, with an optional leading icon.
- **Segmented control:** a `--fill-hover` track with a `--line` ring and 2px padding. Segments are 28 tall at 12/520 in `--ink-2`. The chosen one is `--surface-raised` with `--ink` and a hairline ring. A disabled segment uses `--ink-disabled`.
- **Switch:** drawn in the chosen look ([Looks](#looks)); 1.x: 40 × 24. Off is `--line-control`, on is `--live-ink`, and the 20px white thumb slides across.
- **Slider:** a 6px `--surface-inset` track with a `--line` ring, an `--accent` fill and an 18px white thumb ringed in `--line-control`.
- **Swatches:** 28px circles. The chosen one shows a check, a 2px `--surface` gap and a 2px `--ink` ring. The check is white on Tile colors and `--screen-bg` on the light accents.

### Selection and focus

| | In the app | On the Device and canvas |
| --- | --- | --- |
| Current or chosen | `--fill-active`, a raised segment, or an `--ink` ring | `--screen-accent` ring, current pager pill |
| Keyboard focus | The focus ring | The focus ring, inside the Tile |
| Hover | `--fill-hover` | Empty cells brighten to `--screen-ink-2` |

Popovers and dialogs follow one rule. Opened from the keyboard, focus lands on the first control. Opened with the pointer, focus goes to the popup itself. Closing returns focus to the trigger.

### Status lights, badges and tooltips

- **Status light:** an 8px dot before its words. Connected is `--live-led` with a 3px halo of the same color at 18%. Not connected is `--led-off`. Never beside a Device name or page title, and never as a connected count ([Status](#status)).
- **Badge:** a 24 tall chip in `--signal-tint` with `--signal-ink` text at 12/620 and a 14px icon. Used for a Firmware update.
- **Tooltip:** `--button-primary-bg` with `--button-primary-ink`, 12/520, radius 7, 5 × 9 padding, 8px from its trigger. A tooltip never repeats a visible label.

### Looks

Six spots in the app each come in several looks, chosen under **Settings › Appearance › Look**. A choice applies at once, with no restart, and is saved in `window.json` beside the theme. **Reset to defaults** restores the defaults marked ★.

| Spot | Looks |
| --- | --- |
| Switches | Standard (the WinUI oval) · Square (a squircle track with a flush thumb) · ★ Detent (a recessed groove with `I`/`O` marks and a keycap thumb with a live-LED pip) · Check (a capsule that shows a check when on) |
| Buttons | Standard (flat) · Sheen (a 1px top light) · Keycap (a 2px bottom lip that compresses on press) · ★ Bevel (a top-lit gradient and a darker rim) |
| Send | Ring (a progress ring) · Sweep (a fill that wipes across with the percent) · ★ Lights (five LEDs that step with progress and scan while the size is unknown) · Ticks (an 8-tick spinner over a 3px rail) · Plane (a paper plane and a 3px rail) |
| Tabs | Underline (an accent bar) · ★ Tray (a recessed tray with a raised plate) · Rail (a neutral underline) · Sheet (a folder tab that docks into the page) · Capsule (a floating pill bar) |
| Empty pages | Plain (words only, in the art's space) · Halo (rings behind an icon badge) · ★ Device (an unlit Device on a blueprint grid) · Brackets (a dashed slot with corner ticks) · Quiet (one bare glyph) |
| Cards and confirmations | Flat · ★ Sheen (a top light; the confirmation is a pill with a decay hairline) · Bay (a recessed bay; a chip with a live-LED dot) · Layered (an outer shell around a raised panel; a ringed toast) |

- **One component per spot** draws every look from the `Flavor` global, so a spot never has two copies of its drawing. A Settings preview sets the component's `look` instead.
- **No layout shift.** Every look of a spot keeps the same outer size at every text scale, so switching looks moves nothing around it. `screens_tests/looks.rs` checks this at 1× and 2.25×.
- **The same rules hold in every look:** accent blue only on primary actions, Standard switches and Underline tabs, no blur or glow, no size animation, focus rings only from the keyboard, and reduced motion turns scans and sweeps into still drawings.
- **Previews are pictures.** The Look group's previews hold still, even with motion on, and add nothing to the accessibility tree or the tab order; each row is one radio group named "Switches: Detent" and so on.
- The looks adapt patterns from Untitled UI, uiverse.io, beUI, Kumo and Lightswind. About › Licences credits each.

## Motion

Motion gives feedback and shows where things come from. It never decorates. Animate only `transform`, `opacity` and `clip-path`, plus color on hover. Never animate `width`, `height`, `top`, `left`, margins or blur.

| What | Property | Duration | Easing |
| --- | --- | --- | --- |
| Press on buttons, nav buttons, Add Tile choices | `scale` to `--press-scale` (0.97) | `--duration-press` 120ms | `--ease-out` |
| Press on a Device on Home | `scale` to `--press-scale-device` (0.985) | 120ms | `--ease-out` |
| Hover color | background, color | `--duration-hover` 150ms | `--ease-color` (`ease`) |
| Device lift on Home (fine pointer only) | `translateY(--lift-device)` (-2px), and the lifted shadow crossfades over the resting one by `opacity` | `--duration-lift` 150ms | `--ease-out` |
| Tooltip in | opacity, scale `--enter-scale-tooltip` (0.96) to 1 from its trigger | `--duration-tooltip` 140ms | `--ease-out` |
| Popover in | opacity, scale `--enter-scale` (0.97) to 1 from the trigger | `--duration-popover` 180ms | `--ease-out` |
| Dialog in | opacity, scale `--enter-scale` (0.97) to 1 from the center; the scrim fades | `--duration-dialog` 220ms | `--ease-out` |
| Any exit | the reverse of its enter | `--duration-exit` 140ms | `--ease-out` |
| Update icon opens | `clip-path` | `--duration-expand` 280ms | `--ease-out` |
| Update icon closes | `clip-path` | `--duration-collapse` 200ms | `--ease-out` |
| Update label in | opacity, after `--delay-label` 60ms | `--duration-label` 160ms | `--ease-out` |
| Update label out | opacity | `--duration-label-out` 140ms | `--ease-out` |
| Switch thumb | `translate` | `--duration-switch` 180ms | `--ease-out` |
| Send to Device grows to its words | `width`, measured | `--duration-expand` 280ms | `--ease-drawer` |
| Send to Device folds away after Saved | `width`, opacity | `--duration-collapse` 200ms; fades in `--duration-label-out` | `--ease-drawer` |
| Send to Device's spinner | `rotate`, one turn | `--duration-spin` 800ms, repeating | `linear` |
| A Device's screen lights up as it connects, on Home and in setup | opacity of the screen from `--screen-offline-opacity` | `--duration-screen-light` 240ms; dims in `--duration-exit` | `--ease-out` |
| A dropped Tile settles into its cell | `transform` | `--duration-tile-settle` 160ms | `--ease-out` |
| Download progress | `scaleX` | `--duration-progress` 120ms | `--ease-progress` (`linear`) |
| Theme change | background, color | `--duration-theme` 240ms | `--ease-color` |

Every duration, easing, scale and distance is a token in `tokens.css`; a component never writes its own. Only an instant `0ms` is written in place. `app/ui/src/styles/motion.test.ts` checks this.

`--ease-out` is `cubic-bezier(0.23, 1, 0.32, 1)`. `--ease-in-out` (`cubic-bezier(0.77, 0, 0.175, 1)`) is for things that move on screen, and `--ease-drawer` (`cubic-bezier(0.32, 0.72, 0, 1)`) is for sheets, if one is ever added.

**What never animates:** changing Page, changing section from the nav, selecting a Tile, swapping the inspector between action, Live tile and Add Tile, and anything you do with the keyboard. Keyboard focus opens the Update icon on the next frame. The editor's try-it mode is the one exception: a swipe or a Page-jump Tile slides between Pages with the Firmware's own timing (`THEME.anim`), because it shows what the Device does. The arrow keys change Page there at once.

**Interruptible.** Use CSS transitions, not keyframes, for anything a pointer can reverse. A transition turns back from wherever it is: leaving the Update icon halfway through opening closes it from that width.

**Reduced motion.** Under `prefers-reduced-motion: reduce`, the tokens remove movement and keep fades, in one block at the end of `tokens.css`: every press and entry scale becomes 1, popovers and dialogs fade in 120ms and 140ms without scaling, the Device lift is off, and the switch thumb, the chevron, a Tile settling, progress and every Update icon duration and delay become 0ms, so each jumps straight to its end state. Tooltips, the scrim, hover color, the theme change and a screen lighting up still fade. The try-it Page slide changes Page at once.

## Device translation

The Firmware draws its screens with LVGL at 1024 × 600 in RGB565. To match the app, it takes the screen colors, the geometry and the three Archivo instances below. Nothing else on this page reaches the Device.

### Colors in RGB565

Every screen token is RGB565-exact: red and blue are multiples of 8 and green a multiple of 4, or the channel is 255. The `UI_RGB565` macro in `firmware/components/ui/ui_theme.h` keeps every bit, so the panel shows the token itself. Keep it that way when a color changes; the contrast script fails any lossy screen token.

| Token | Hex | RGB565 | Firmware |
| --- | --- | --- | --- |
| `--screen-bg` | `#081018` | `0x0883` | `UI_RGB565(8, 16, 24)` |
| `--screen-tile` | `#182030` | `0x1906` | `UI_RGB565(24, 32, 48)` |
| `--screen-tile-raised` | `#202c40` | `0x2168` | `UI_RGB565(32, 44, 64)` |
| `--screen-track` | `#303848` | `0x31C9` | `UI_RGB565(48, 56, 72)` |
| `--screen-pager-idle` | `#606470` | `0x632E` | `UI_RGB565(96, 100, 112)` |
| `--screen-outline` | `#282c30` | `0x2966` | `UI_RGB565(40, 44, 48)` |
| `--screen-ink` | `#f0f0f8` | `0xF79F` | `UI_RGB565(240, 240, 248)` |
| `--screen-ink-2` | `#9098b0` | `0x94D6` | `UI_RGB565(144, 152, 176)` |
| `--screen-accent` | `#58a8ff` | `0x5D5F` | `UI_RGB565(88, 168, 255)` |
| `--screen-live` | `#40d890` | `0x46D2` | `UI_RGB565(64, 216, 144)` |
| `--screen-signal` | `#ffb020` | `0xFD84` | `UI_RGB565(255, 176, 32)` |
| `--screen-danger` | `#ff5860` | `0xFACC` | `UI_RGB565(255, 88, 96)` |
| `--tile-color-violet` | `#483cc0` | `0x49F8` | `UI_RGB565(72, 60, 192)` |
| `--tile-color-green` | `#107050` | `0x138A` | `UI_RGB565(16, 112, 80)` |
| `--tile-color-blue` | `#205cb8` | `0x22F7` | `UI_RGB565(32, 92, 184)` |
| `--tile-color-red` | `#b02830` | `0xB146` | `UI_RGB565(176, 40, 48)` |
| `--tile-color-orange` | `#a05810` | `0xA2C2` | `UI_RGB565(160, 88, 16)` |
| `--tile-color-slate` | `#606470` | `0x632E` | `UI_RGB565(96, 100, 112)` |
| `--tile-accent-backlight` | `#58a8ff` | `0x5D5F` | `UI_RGB565(88, 168, 255)` |
| `--tile-accent-violet` | `#a08cff` | `0xA47F` | `UI_RGB565(160, 140, 255)` |
| `--tile-accent-coral` | `#ff8868` | `0xFC4D` | `UI_RGB565(255, 136, 104)` |
| `--tile-accent-mint` | `#60d4c0` | `0x66B8` | `UI_RGB565(96, 212, 192)` |

A **toggled-on Tile** draws a 4px inset ring of `--screen-ink`. Graph Tiles draw straight on `--screen-tile` with no area tint.

### Geometry

All values are screen pixels at 1024 × 600, landscape.

| Token | Value | What |
| --- | --- | --- |
| `--screen-pad-x` | 28 | Left and right margin of the Tile grid |
| `--screen-pad-top` | 76 | Top of the Tile grid, under the Page title |
| `--screen-pad-bottom` | 56 | Bottom margin, over the pager |
| `--screen-gap` | 16 | Between Tiles |
| `--radius-tile` | 18 | Tile corners |
| `--screen-title-x`, `--screen-title-y` | 36, 22 | Page title position |
| `--screen-pager-dot` | 12 | Pager dot, `--screen-pager-idle` |
| `--screen-pager-current` | 36 | Current Page pill width, `--screen-accent` |
| `--screen-pager-bottom` | 18 | Pager distance from the bottom edge |

Bars are 8px on `--screen-track` with round ends; the volume bar is 28px with radius 10. A Tile that needs newer Firmware has no fill, a 3px `--screen-outline` ring, its label in `--screen-ink-2` and "Needs Firmware {x.y}" in `--screen-signal`.

### Graphs

Graph Tiles use a frameless Tufte sparkline with an end dot (one series per Tile, from 1 × 1 Tiles up) using only the bundled Archivo fonts:

- **Header:** the newest value comes first, big, in Archivo Semibold (`--screen-ink`) with its unit (`42%`, `3.1 MB/s`, `1,284`). The Tile's label sits below it as a `--screen-ink-2` caption.
- **No area tint:** the sparkline draws straight on `--screen-tile` with no plot box, no area fill, no axes and no gridlines.
- **Stroke:** raw linear segments, `4px` wide on the 1024 × 600 Device (scaled by the Tile's `unit`), in the Tile's accent with round caps and joins. Never smoothed with splines.
- **End dot:** a `10px` accent dot (`8px` on compact 1 × 1 Tiles) inside a `14px` (`12px`) `--screen-tile` knockout ring marks the newest reading when one is present.
- **Gaps:** missing samples break the line into separate runs and are never drawn as `0`. The break itself marks the gap; drop separate gap ticks rather than drawing sub-3:1 dots. A single sample between two gaps draws as a dot.
- **Scale and ceiling:** `%` Tiles always use a fixed `0–100` scale (clamping out-of-range readings) and show no ceiling label. Any other unit auto-scales from `0` to the next `1 / 2 / 5` ceiling and shows that ceiling as a small `--screen-ink-2` label at the top right (`5 MB/s`, `50`).
- **Warn line:** when a Tile has a warn threshold inside the plot, draw one `2px` horizontal dashed line (`8px` dash, `6px` gap) in `--screen-signal` behind the sparkline. Draw no warn line when none is set.
- **States:** with no reading at all, the headline is `--` in `--screen-ink-2` and a `--screen-ink-2` status light with `No data` sits on the caption row. When stale, the last headline value and sparkline dim to `stale-opacity` (0.6) while a `--screen-signal` status light with `Stale` sits on the caption row at full contrast. Never show a bare `!`.
- **Contrast:** the sparkline, end dot, warn line and status light reach at least 3:1 against the Tile (and text reaches 4.5:1) in light, dark and high contrast.

### Fonts on the Device

The Firmware renders three static instances of Archivo. They're cut from the variable font, which has a width axis from 62 to 125 and a weight axis from 100 to 900:

| Instance | Weight | Width | Sizes (px) | Used for |
| --- | --- | --- | --- | --- |
| Archivo Medium | 520 | 100 | 22, 26, 44 | Second lines, Tile labels, key legends |
| Archivo Semibold | 620 | 100 | 32, 40 | Live tile values and now-playing titles, the one big number on a Live tile |
| Archivo Nameplate | 620 | 118 | 26 | Page title |

The app draws its Device previews with the same values: `--screen-font`, `--screen-weight-medium`, `--screen-weight-semibold`, `--screen-stretch-plate` and the `--screen-text-*` sizes, which are `title` 26, `label` 26, `sub` 22, `value` 32, `big` 40 and `legend` 44.

That makes six LVGL fonts, each at 4 bits per pixel. The glyph set for all but the legend size:

- U+0020 to U+007E, Basic Latin
- U+00A0 to U+00FF, Latin-1 Supplement
- U+2013 and U+2014, the dashes; U+2018, U+2019, U+201C and U+201D, the curly quotes; U+2022, the bullet; U+2026, the ellipsis that in-progress states use; U+2212, the minus sign

The 44px legend font needs Basic Latin only. Icons aren't in the font: Tile icons are Assets the Firmware stores and draws (ADR 0004).

To build an instance, cut it from the variable font with fontTools, then convert it with `lv_font_conv`:

```sh
fonttools varLib.instancer "Archivo[wdth,wght].ttf" wght=520 wdth=100 -o Archivo-Medium.ttf
lv_font_conv --font Archivo-Medium.ttf --size 26 --bpp 4 --format lvgl \
  -r 0x20-0x7E -r 0xA0-0xFF -r 0x2013-0x2014 -r 0x2018-0x2019 -r 0x201C-0x201D \
  -r 0x2022 -r 0x2026 -r 0x2212 -o ui_font_medium_26.c
```

### Desktop only

The Firmware never draws these. They exist only in the app's picture of a Device or in the app's chrome:

- The felt grain on the mat
- The glass reflection across the screen
- The bezel, its edge highlight and every shadow
- Blur of any kind
- The offline preview's dimming and grey
- The editor's marks: selection ring, focus ring, empty-cell outlines and the Add Tile target
- The album-art gradient in the prototype, which stands in for a real cover image

LVGL 9.6 can't dither a gradient, so the Device's own fills stay flat colors.

## Contrast

`contrast.mjs` in the reference prototype measures WCAG 2.2 contrast for every text and UI-part pair in both themes. It runs against `tokens.css`, so a token change shows up on the next run. Text pairs need 4.5:1. Large text and UI parts, including the focus ring, need 3:1.

It also measures:

- text and the focus ring over the felt grain's darkest or lightest pixel
- the offline preview, after dimming and grey
- every Device pair after `UI_RGB565`
- that both dark blocks match
- that every screen token is RGB565-exact

Three kinds of pair are reported but not gated, as WCAG allows: disabled text, status lights (always next to words) and button borders (the label identifies the button).

## Fonts and licenses

- **Archivo** is by the Archivo Project Authors (Omnibus-Type) under the [SIL Open Font License 1.1](https://github.com/Omnibus-Type/Archivo/blob/master/OFL.txt). It declares no Reserved Font Name, so converted instances can keep the name. The app bundles it from `@fontsource-variable/archivo`, whose package license is `OFL-1.1`. Ship the OFL text next to the font files in the app, and with the converted fonts in the Firmware source. Bundling the files is #73's job.
- **Lucide**, the app's interface icons, is ISC-licensed through `lucide-react`.
- Icons for the icon picker follow [`docs/research/icon-sources.md`](research/icon-sources.md).

## Reference prototype

A static React prototype shows every state on this page. It's local only, under the git-ignored `.verify/69/final/`:

| Path | What |
| --- | --- |
| `src/` | The prototype. Every state has a URL hash, such as `#editor-live` |
| `tokens.css` | The same file as `app/ui/src/styles/tokens.css` |
| `contrast.mjs` | The contrast script; `contrast-output.txt` is its last run |
| `motion-check.mjs` | Checks that the Update icon animates by clip only, reverses mid-flight and jumps under reduced motion |
| `shoot.mjs` | Takes every screenshot below and fails if a focus shot has no visible ring |
| `screens/` | The screenshots, light and dark, at 1180 × 760 |

| Screens | Files in `screens/`, each with `-light` and `-dark` |
| --- | --- |
| Home with 0, 1 and 3 Devices, one not connected | `home-empty`, `home-single`, `home-three` |
| Editor, action Tile and Live tile selected | `editor-action`, `editor-live` |
| Add Tile | `editor-add` |
| Device panel | `editor-devicepanel` |
| Every Update state | `update-hidden`, `update-available`, `update-hovered`, `update-dialog`, `update-downloading`, `update-downloadingdock`, `update-ready`, `update-readydock` |
| Keyboard focus | `settings-focus`, `focus-nav`, `focus-update`, `focus-devicename`, `focus-pages`, `focus-inspector`, `focus-dialog` |
| Integrations | `integrations` |

To run it from `.verify/69/final/`:

```sh
npm install
npx vite build && npx vite preview --port 4189 --strictPort
node shoot.mjs http://localhost:4189/
node motion-check.mjs http://localhost:4189/
node contrast.mjs
```
