# UI component references: Rust/UI and GPUI Kit

Research for Open TouchDeck 2.0 (`app/`, Rust and Slint) evaluating [Rust/UI](https://rust-ui.com/docs/components) and [GPUI Kit](https://gpui-kit.com/) as design and pattern references.

Researched on 2026-12-07 from official documentation pages and upstream GitHub repositories only. Figures, component counts, and licence files reflect those sources as published on that date. Nothing here is legal advice.

## Summary

Open TouchDeck's desktop app uses Rust and Slint under the Apache-2.0 licence. Neither Rust/UI nor GPUI Kit can be dropped into `app/`, because Rust/UI targets Dioxus and Leptos web/fullstack apps with Tailwind CSS, and GPUI Kit targets GPUI. Both are useful as pattern references when mapped against [docs/design.md](../design.md) ("Rules from review" and "The direction: Backlit") and [docs/copy.md](../copy.md).

| Aspect | Rust/UI | GPUI Kit |
| --- | --- | --- |
| What it is | Copy-paste component registry inspired by shadcn/ui | Full desktop UI framework (`gpui-base`, `gpui-component`, `gpui-kit-assets`, `gpui-shell`) |
| Target frameworks | Dioxus 0.7 (primary on `rust-ui.com`) and Leptos 0.8 (`leptos.rust-ui.com`) with Tailwind CSS v4 | GPUI (`gpui-pre` / Zed's GPU UI engine), plus WebAssembly (`wasm32`) |
| Official docs | <https://rust-ui.com/docs/components>, <https://leptos.rust-ui.com/docs/components> | <https://gpui-kit.com/>, <https://gpui-kit.com/component> |
| Source repository | <https://github.com/rust-ui/ui> | <https://github.com/longbridge/gpui-kit> |
| Code licence | MIT (`Copyright (c) 2026 Max Wells`) | Apache-2.0 (`Copyright 2024 - 2026 Longbridge`) |
| Docs and icons licence | Docs in MIT repo; `crates/icons` is MIT wrapping Lucide (ISC) | Docs prose and original illustrations are CC BY 4.0 (`LICENSE-DOCS.md`); bundled icons are Lucide (ISC) and Feather subset (MIT) |
| Catalog size | 80 components and 9 hooks on Dioxus; 79 components and 1 hook on Leptos | 80 documented components under `/component/*`, plus 44 unstyled primitives under `/base/primitives/*` |
| Porting recommendation | Patterns only | Patterns only (individual Lucide SVGs or pure-Rust state logic can be adapted with licence notices if needed) |

---

## Rust/UI (`rust-ui.com`)

### What it is and target framework

Rust/UI (`github.com/rust-ui/ui`) is a shadcn-style source registry rather than a compiled widget crate: a CLI copies component source files directly into an application so the team owns every line.

- **Primary target (`rust-ui.com/docs/components`):** Dioxus 0.7 (`dioxus` + `tw_merge` + Tailwind CSS v4 + `icons` crate), targeting Web, Desktop, iOS, and Android.
- **Leptos target (`leptos.rust-ui.com/docs/components`):** Leptos 0.8 in the same repository. Note that some prose pages on `rust-ui.com` (such as `installation` and `icons`) still mention Leptos from the project's earlier focus.

### Licence

- **Repository licence:** MIT License (`Copyright (c) 2026 Max Wells`), <https://raw.githubusercontent.com/rust-ui/ui/main/LICENSE>.
- **Icons crate (`crates/icons`):** MIT License (`Copyright (c) 2025 Max Wells`), <https://raw.githubusercontent.com/rust-ui/ui/main/crates/icons/LICENSE>, wrapping 1,600+ SVG icons from Lucide (`icons/Cargo.toml` lists `license = "MIT"`).

### Full component list

The Dioxus catalog at <https://rust-ui.com/docs/components> lists 7 Get Started guides (`RTL Support`, `Introduction`, `Installation`, `CLI`, `Icons`, `Figma`, `Changelog`), 80 components, and 9 hooks (`/docs/hooks/*`):

| Category | Components on `rust-ui.com/docs/components` |
| --- | --- |
| Actions and inputs | `Button`, `Button Action`, `Button Group`, `Checkbox`, `Chips`, `Combobox`, `Date Picker`, `Drag and Drop`, `Dropzone`, `Field`, `Form`, `AutoForm`, `Input`, `Input Group`, `Input OTP`, `Input Phone`, `Input Prompt`, `Label`, `MultiSelect`, `Pressable`, `Radio Button`, `Radio Button Group`, `Select`, `Slider`, `Switch`, `Textarea`, `Theme Toggle`, `Toggle Group` |
| Navigation and chrome | `Accordion`, `Bottom Nav`, `Breadcrumb`, `Collapsible`, `Command`, `Context Menu`, `Direction Provider`, `Drawer`, `Dropdown Menu`, `Menubar`, `Navigation Menu`, `Pagination`, `Scroll Area`, `Sheet`, `Tabs`, `Toolbar` |
| Feedback and overlays | `Alert`, `Alert Dialog`, `Badge`, `Callout`, `Dialog`, `Empty`, `Hover Card`, `Popover`, `Progress`, `Shimmer`, `Skeleton`, `Spinner`, `Status`, `Toast`, `Tooltip` |
| Data and media | `Aspect Ratio`, `Attachment`, `Avatar`, `Bubble`, `Card`, `Card Carousel`, `Carousel`, `Data Grid`, `Data Table`, `Image`, `Kbd`, `Item`, `Marker`, `Marquee`, `Mask`, `Message`, `Separator`, `Stepper`, `Table` |
| Motion wrappers | `Animate`, `Animate Group` |
| Hooks (`/docs/hooks/*`) | `use-copy-clipboard`, `use-history`, `use-horizontal-scroll`, `use-is-mobile`, `use-lock-body-scroll`, `use-locks`, `use-media-query`, `use-press-hold`, `use-random` |

Differences on the Leptos site (<https://leptos.rust-ui.com/docs/components>): Leptos adds `Sonner` (toast wrapper) and omits `Image`, `Mask`, and `Toolbar`; its hooks section lists `use-copy-clipboard`.

---

## GPUI Kit (`gpui-kit.com`)

### What it is and target framework

GPUI Kit (`github.com/longbridge/gpui-kit`) is Longbridge's desktop UI framework built on GPUI (`gpui-pre`, Zed's GPU-accelerated Rust UI engine, plus `wasm32` support). It separates unstyled behavior, focus, motion, virtualization, and AccessKit wiring (`gpui-base`) from styled desktop controls (`gpui-component`), bundled icons (`gpui-kit-assets`), and an optional JS extension runtime (`gpui-shell`). It also publishes normative desktop [Design Guides](https://gpui-kit.com/docs/design-guides) covering window shells, responsive narrowing, concentric corner radii, state visibility, and context-economic interface copy.

### Licence

- **Software source and crates (`gpui-kit`, `gpui-base`, `gpui-component`, `gpui-kit-assets`):** Apache License 2.0 (`Copyright 2024 - 2026 Longbridge`), <https://raw.githubusercontent.com/longbridge/gpui-kit/main/LICENSE-APACHE>.
- **Documentation and illustrations:** Dual-offered under CC BY 4.0 (`LICENSE-DOCS.md`), <https://raw.githubusercontent.com/longbridge/gpui-kit/main/LICENSE-DOCS.md>. Copying or adapting documentation prose or original illustrations requires crediting GPUI Kit, linking the source page and CC BY 4.0, and indicating changes; learning ideas or facts without copying protected expression does not require attribution.
- **Bundled icons (`crates/assets`):** Lucide SVGs under ISC (`Copyright (c) 2026 Lucide Icons and Contributors`), with Feather-derived icons under MIT (`Copyright (c) 2013-present Cole Bemis`), recorded in <https://raw.githubusercontent.com/longbridge/gpui-kit/main/crates/assets/LICENSE-LUCIDE>.

### Full component list

<https://gpui-kit.com/component> organizes 70 components into four groups and documents 10 more pages directly under `/component/*` (80 total component pages), backed by 44 unstyled primitives under `/base/primitives/*`:

| Group on `gpui-kit.com/component` | Components |
| --- | --- |
| Basic Components | `Accordion`, `Alert`, `Attachment`, `Avatar`, `Badge`, `Bubble`, `Button`, `Checkbox`, `Collapsible`, `DropdownButton`, `Icon`, `Image`, `Kbd`, `Label`, `Marker`, `Message`, `MessageScroller`, `Pagination`, `Progress` (includes `ProgressCircle`), `Questionnaire`, `Radio`, `Rating`, `Skeleton`, `Slider`, `Spinner`, `Stepper`, `Switch`, `Tag`, `TextView`, `Toggle`, `Tooltip` |
| Form Components | `Input`, `Textarea`, `Editor`, `Select`, `Combobox`, `NumberInput`, `DatePicker`, `TimeField`, `OtpInput`, `Speech`, `ColorPicker`, `Form` |
| Layout Components | `DescriptionList`, `GroupBox`, `Root`, `Theme`, `Dialog`, `Notification`, `Popover`, `Resizable`, `Scrollable`, `Sheet`, `Sidebar`, `StatusBar`, `Toolbar` |
| Advanced Components | `Diff`, `Calendar`, `Carousel`, `Command`, `Chart`, `List`, `Menu`, `Settings`, `DataTable`, `Dock`, `GridLayout`, `Tabs`, `Tree`, `VirtualList` |
| Additional `/component/*` pages | `AlertDialog`, `Clipboard`, `Empty`, `Focus Trap`, `HoverCard`, `Input Group`, `Plot`, `Shimmer`, `Table`, `TitleBar` |

The underlying `/base/primitives/*` layer covers `Accordion`, `Alert Dialog`, `Avatar`, `Button`, `Calendar`, `Checkbox`, `Collapsible`, `Color Picker`, `Combobox`, `Date Picker`, `Dialog`, `Editor`, `Grid Layout`, `Hover Card`, `Input`, `Link`, `Nav Stack`, `Number Input`, `OTP Input`, `Pagination`, `Popover`, `Popup`, `Progress`, `Radio`, `Radio Group`, `Resizable`, `Scrollbar`, `Select`, `Sheet`, `Slider`, `Switch`, `Table`, `Tabs`, `Textarea`, `Time Field`, `Toast`, `Toggle`, `Toggle Group`, `Tooltip`, and `Tree`, plus `Dock`, `History`, `Motion`, `Plot`, `Text Selection`, `TextView`, and `VirtualList`.

---

## Mapping components to Open TouchDeck's needs

### #476: Settings and large Plugin pages (section sidebar, 4 prototypes first)

Issue [#476](https://github.com/Duresa7/OpenTouchDeck/issues/476) replaces the single scrolling Settings column (and long Plugin pages like Spotify's 1,641-line `spotify.slint` in PR #467) with a responsive section sidebar: wide windows show icons with labels, narrow windows collapse to an icon rail, and four visual prototypes come first.

| Reference component | Issue / screen | Pattern to borrow (layout, states, sizing, a11y, keyboard) | What to avoid (our design rules) |
| --- | --- | --- | --- |
| `gpui-kit Sidebar` (`Sidebar`, `SidebarGroup`, `SidebarMenu`, `SidebarMenuItem`, `SidebarToggleButton`) | #476 Settings and Spotify Plugin sidebar (wide and narrow rail) | **Layout & sizing:** `DEFAULT_WIDTH` 255 px expanded, `COLLAPSED_WIDTH` 48 px icon rail (`SidebarCollapsible::Icon`). Hide section headings and trailing group actions while collapsed (`when(!collapsed)`), keeping the group label as the accessible name for its items. Render inner content at target width inside a clip-width wrapper so labels do not wrap or squeeze while collapsing. **Tooltips:** in collapsed rail mode, attach `Placement::Right` tooltips showing each icon's hidden label on hover/focus (`collapsed_tooltip()`). **Keyboard:** roving `Up`/`Down`/`Home`/`End` across non-disabled items, `Enter`/`Space` activation ignoring key repeat, RTL-aware `Left`/`Right` for nested items. | Do not draw a left-edge vertical bar to mark the active section; both `docs/design.md` and GPUI Kit's Design Guides use the item's own surface (`--fill-active` and `--ink`). Do not animate width on keyboard navigation (`docs/design.md`: keyboard actions never animate). Do not reintroduce a global app-wide left rail; #476's sidebar lives inside Settings and large Plugin pages, while top tabs (`Devices`, `Layout`, `Plugins`, `Settings`) stay on top. |
| `gpui-kit Settings` (`Settings`, `SettingPage`, `SettingSection`, `SettingGroup`, `SettingItem`, `SettingField`) | #476 Settings layout, Look pickers in Appearance, and Devices list | **Hierarchy:** `SettingSection` groups pages under sidebar headings (`General`, `Appearance`, `Devices`, with `General` open by default). **Responsive row threshold:** `STACKED_LAYOUT_MAX_WIDTH` 480 px inside the content pane switches `SettingItem` rows from horizontal (label left, control right) to stacked at narrow widths or 2.25x text scale. **State & keyboard:** external `SettingsState` selects `(page_ix, group_ix)` from commands or deep links (`About` from error toast). | Do not make the sidebar user-resizable with a drag splitter in the initial prototypes unless needed, as fixed wide/rail breakpoints keep `layout_caps.rs` predictable. Do not add a Settings search bar unless the section split still leaves pages hard to scan. Do not apply a sidebar to small Plugin pages (`PC`, `Volume`, `Media`, icon packs keep their single page). |
| `gpui-kit GroupBox` & `Rust/UI Card` / `Field` / `Item` | #476 Settings content pane, Spotify sections (`Connection`, `Tiles`, `Playback`) | **Layout & sizing:** `GroupBox` `fill` variant for grouped rows; `GroupBox::footer` placed 8 px below the surface for group-level hints so hints sit outside row borders. `Rust/UI Item` (`Sm` 12x16 px / `Xs` 8x12 px padding) for compact Device or target rows with leading icon, title/description, and trailing action. | Never stretch cards or rows across a 1920 or 2560 px window: cap Settings and detail content at `Theme.column` (760 px, 1160 px at 1.5x+ text scale). Never add a Save button or Save bar to Settings (`docs/design.md`: "Settings save themselves"). |
| `Rust/UI Tabs` (`TabsOrientation::Vertical`) & `gpui-kit Tabs` | #476 sidebar prototype variants and Look previews | **Variants & sizing:** test vertical tab trays (`Tray`, `Underline`, `Pill`, `Sheet`, `Capsule`) mapped to `Flavor.tabs` so all looks keep identical outer bounds without layout shift. | Do not duplicate the section list in two places, and keep `docs/design.md` rule: each setting and status lives on one page. |

### PR #467 & #471: Spotify icon controls and Spotify Tile looks

PR [#467](https://github.com/Duresa7/OpenTouchDeck/pull/467) implements the Spotify Plugin page (`app/crates/td-app/ui/spotify.slint`) with text `ActionButton`s (`Previous`, `Play`/`Pause`, `Next`, `Shuffle: On/Off`, `Repeat: Off/All/Track`, `−`, `+`) alongside `SpotifyLikeButton` (36x32 px using official Spotify Like SVGs). Issue [#471](https://github.com/Duresa7/OpenTouchDeck/issues/471) tracks follow-ups for Spotify now-playing Tile looks.

| Reference component | Issue / screen | Pattern to borrow (layout, states, sizing, a11y, keyboard) | What to avoid (our design rules) |
| --- | --- | --- | --- |
| `Rust/UI Button` (`Icon` 36 px, `IconSm` 32 px, `IconXs` 24 px) & `gpui-kit Button` | PR #467 Spotify transport and volume icon controls (`spotify.slint`) | **Sizing & states:** use compact 32x32 px (`IconSm` / `ActionButton` with `glyph` and `text: ""`) icon buttons for `Previous`, `Play`/`Pause`, `Next`, `−`, `+`, keeping `Play`/`Pause` as the single primary accent button in the row. **Pending state:** borrow `gpui-kit Button::loading_icon` or `ActionButton`'s ring while `Spotify.pending` is true so clicks cannot double-fire and in-progress state is visible. **A11y & tooltips:** per `gpui-kit Toolbar` and `Button`, every icon-only button requires a tooltip (`"Previous track"`, `"Play"`, `"Next track"`, `"Decrease volume"`, `"Increase volume"`) and a matching `accessible-label`. | Do not use `Rust/UI ButtonAction` press-and-hold on playback controls; media transport must fire on click/key activation. Do not use Spotify green (`#1ABC54`) on transport controls or hover rings; #471 limits Spotify green strictly to the official Spotify mark (`spotify-icon-green.svg`, `spotify-liked.svg`, and High Contrast overrides). Never hide critical transport buttons behind hover (`gpui-kit` Design Guides). |
| `Rust/UI ToggleGroup` / `Toolbar` & `gpui-kit Toggle` / `Toolbar` | PR #467 Shuffle, Repeat, and grouped playback strip | **States & a11y:** model Shuffle and Repeat as icon `Toggle` buttons with persistent selected fill (`--fill-active` / pressed state) rather than long text labels (`"Shuffle: Off"`). Expose `accessible-checkable` / `accessible-checked` for Shuffle, and dynamic `accessible-label` + tooltip for 3-state Repeat (`Repeat: Off`, `Repeat: All`, `Repeat: Track`), paired with Lucide glyphs (`shuffle`, `repeat`, `repeat-1`). **Layout:** group transport buttons in a quiet `Toolbar` strip (`gap: 4 to 8 px`) separated from Like and Volume by a `Separator::vertical()`. | Do not use a segmented control for independent toggles; `Toggle` / `ToolbarToggleGroup` lets Shuffle and Repeat be toggled independently. Keep visible tooltips free of redundant wording when a button already shows text (`docs/copy.md`). |
| `Rust/UI Progress` & `gpui-kit Progress` | PR #467 Spotify playback progress bar | **A11y & motion:** expose `accessible-role: progressbar` (matching `Rust/UI` `aria-valuemin`/`valuemax`/`valuenow`) with `tabular-nums` timestamps and transform-only (`scaleX`) fill animation, never animating `width`. | Do not use `Rust/UI Shimmer` or animated glow on stale playback; #471 and `docs/design.md` require dimming plus `"Stale"` words while keeping the Spotify logo at full opacity. |
| `gpui-kit Popover` & `ColorPicker` | #471 picker disabling, `colour-picker.slint`, and editor popovers | **Placement:** `gpui-kit Popover` pairs `anchor` with `offset` and `arrow(true)` so the arrow tracks the actual opening side (`docs/design.md`: open where room exists and point the chevron that way). **Picker states:** disable or grey out the Spotify look choice when a Tile is too small instead of failing silently, and keep custom hex input alongside shortcut swatches (`ColorPicker`). | Do not copy `Rust/UI Popover`'s CSS `@position-try` mechanism directly (browser-only); keep explicit geometry calculation in Slint as `clock-popover.slint` does. |

### #474, #473, #477, #455, #472, and #448: Editor canvas, Live tiles, and Plugin marketplace

| Reference component | Issue / screen | Pattern to borrow (layout, states, sizing, a11y, keyboard) | What to avoid (our design rules) |
| --- | --- | --- | --- |
| `gpui-kit` Design Guides (Geometry & containment) & `Rust/UI Pressable` | #474 Plain and GIF Tiles on `editor.slint` `DeviceCanvas` | **Geometry:** apply `inner radius = max(0, outer radius - gap)` and unified surface tokens so plain and GIF Tiles use `DeckTheme.tile` and `18 * scale` corner radius matching styled Tiles on the Virtual Device, keeping selection rings, resize handles, drop ghost, and focus rings aligned. | Do not add `Rust/UI Pressable` hover/press scale to static canvas Tiles during selection or drag, and keep `docs/design.md` rule that Tile selection and keyboard actions never animate. |
| `gpui-kit` Design Guides (Interaction states) & `Rust/UI Status` / `Badge` | #473 & #477 Plain widget values and stale state on Virtual Device | **States:** distinguish `Rest`, `Stale`, and `No data` using dimming plus explicit status words (`"Stale"`, `"No data"`), never color alone, matching firmware `ui_widget.c`. | Do not add green connected dots or connected counts (`docs/design.md`: "No connected count and no green dot beside a name"). Do not use `Rust/UI Status` pulsing dots on Tile surfaces. |
| `gpui-kit Plot` (`ScaleLinear`) & Design Guides (Data-heavy interfaces) | #472 Unit formatting & #455 Sparkline Live tiles | **Separation & typography:** keep `ScaleLinear` / `0 to 100` / `1-2-5` ceiling math in Rust (`td-core` / `live.rs`) separate from drawing, and enforce `tabular-nums` so updating numbers do not jitter horizontally. | Do not use `gpui-kit Chart` splines, area fills, plot boxes, axes, or gridlines on `Live` tiles; `docs/design.md` Graphs specifies raw linear segments, no area tint, and breaks for gaps. |
| `gpui-kit Empty`, `Progress`, & `Rust/UI Empty` | #448 Plugin marketplace & #449 / general empty states | **Empty hierarchy:** slot pattern (`EmptyMedia` + `EmptyTitle` + `EmptyDescription` + primary next-action `Button`) inviting one clear next step (`docs/copy.md`). **Install progress:** determinate/indeterminate state inside the action button (`Progress` / `ProgressCircle` / `Flavor.send`). | Do not use `Rust/UI Shimmer` or `Skeleton` placeholders unless real async loading causes noticeable delay, and avoid `Rust/UI Animate` decorative presets (`docs/design.md`: motion never decorates). |

---

## Licences and porting notes

Open TouchDeck is licensed under **Apache-2.0** ([`LICENSE`](../../LICENSE)).

| Source material | Upstream licence | Compatible with Apache-2.0? | Can it be ported? | Required attribution if anything is copied |
| --- | --- | --- | --- | --- |
| Rust/UI component Rust/RSX/Tailwind code (`rust-ui/ui`) | MIT (`Copyright (c) 2026 Max Wells`) | Yes | **Patterns only** (incompatible framework: Dioxus/Leptos + Tailwind v4 vs Slint). | If any pure-Rust helper logic were adapted, retain the MIT copyright and permission notice in the source and `About > Licences`. |
| Rust/UI `crates/icons` | MIT wrapping Lucide (ISC) | Yes | **Do not port from here.** Open TouchDeck already uses Lucide directly under ISC (`app/crates/td-app/ui/marks/LICENSE-lucide.txt`). | Keep `LICENSE-lucide.txt` and `About > Licences` entry (plus MIT notice if taken via `crates/icons`). |
| GPUI Kit component/base Rust code (`longbridge/gpui-kit`) | Apache-2.0 (`Copyright 2024 - 2026 Longbridge`) | Yes (same licence) | **Patterns only** for UI code (GPUI `Render`/`RenderOnce` builders do not run in Slint). Pure-Rust state logic (such as `SidebarLayout` or filter state machines) is legally portable, though writing Slint-native Rust models is cleaner. | Retain `LICENSE-APACHE` copyright notice, include NOTICE if present, and state modifications in changed files per Apache-2.0 Section 4. |
| GPUI Kit docs prose and illustrations (`LICENSE-DOCS.md`) | CC BY 4.0 (and Apache-2.0 for code examples) | Yes for docs; patterns/ideas need no licence | **Patterns only.** Do not copy prose or illustrations verbatim into app UI. | Learning ideas or facts requires no attribution. Copying or adapting protected prose/diagrams requires crediting **GPUI Kit**, linking the source page and `https://creativecommons.org/licenses/by/4.0/`, and indicating changes. |
| GPUI Kit `crates/assets` SVG icons (`LICENSE-LUCIDE`) | Crate: Apache-2.0; SVGs: Lucide ISC (`Copyright (c) 2026 Lucide Icons and Contributors`) and Feather subset MIT (`Copyright (c) 2013-present Cole Bemis`) | Yes | **Individual SVGs are portable** if needed, though fetching directly from upstream Lucide is preferred so Open TouchDeck does not track a second copy. | Retain Lucide's ISC notice (and Feather's MIT notice if the icon is in `LICENSE-LUCIDE`'s Feather list) in `app/crates/td-app/ui/marks/LICENSE-lucide.txt` and `About > Licences`. |

---

## Source links

- Rust/UI Components (Dioxus): <https://rust-ui.com/docs/components>
- Rust/UI Components (Leptos): <https://leptos.rust-ui.com/docs/components>
- Rust/UI Icons: <https://rust-ui.com/docs/components/icons>
- Rust/UI Repository & MIT Licence: <https://github.com/rust-ui/ui>, <https://raw.githubusercontent.com/rust-ui/ui/main/LICENSE>
- Rust/UI `crates/icons` Licence & Cargo manifest: <https://raw.githubusercontent.com/rust-ui/ui/main/crates/icons/LICENSE>, <https://raw.githubusercontent.com/rust-ui/ui/main/crates/icons/Cargo.toml>
- GPUI Kit Home & Component Index: <https://gpui-kit.com/>, <https://gpui-kit.com/component>
- GPUI Kit Design Guides: <https://gpui-kit.com/docs/design-guides>
- GPUI Kit Sidebar & Settings docs: <https://gpui-kit.com/component/sidebar>, <https://gpui-kit.com/component/settings>
- GPUI Kit Accessibility, Focus, Icons & Assets, Motion: <https://gpui-kit.com/docs/accessibility>, <https://gpui-kit.com/docs/focus>, <https://gpui-kit.com/docs/assets>, <https://gpui-kit.com/base/motion>
- GPUI Kit Repository & Licences: <https://github.com/longbridge/gpui-kit>, <https://raw.githubusercontent.com/longbridge/gpui-kit/main/LICENSE-APACHE>, <https://raw.githubusercontent.com/longbridge/gpui-kit/main/LICENSE-DOCS.md>, <https://raw.githubusercontent.com/longbridge/gpui-kit/main/crates/assets/LICENSE-LUCIDE>
