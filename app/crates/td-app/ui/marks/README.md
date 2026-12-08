# Plugin marks

The marks on the Plugins tiles and plugin pages. Each monochrome plugin SVG draws in black, and the
window tints it with `colorize`. The six Spotify SVGs come in fixed brand colours (green, white and
black) and are never tinted with `colorize`. The PC plugin shows the running system's mark
(`Theme.os`). The plugins use their official logos (the operator's decision, 2026-12-07, accepting
the trademark risk).

| File | Shows | Source | Licence |
| --- | --- | --- | --- |
| `windows.svg` | PC on Windows | The Windows logo (four squares), drawn for Open TouchDeck | Trademark of Microsoft |
| `macos.svg` | PC on macOS | Simple Icons `apple`, simple-icons 16.38.1 | CC0-1.0; trademark of Apple |
| `linux.svg` | PC on Linux | Simple Icons `linux` (Tux), simple-icons 16.38.1 | CC0-1.0; trademark of Linus Torvalds |
| `brandfetch.svg` | Brandfetch | Simple Icons `brandfetch`, simple-icons 16.38.1 | CC0-1.0; trademark of Brandfetch |
| `cliproxyapi.png` | CLIProxyAPI | The project's icon, `src-tauri/icons/icon.png` in router-for-me/EasyCLIProxyAPI (also its GitHub avatar), resized to 256 px | MIT (Router-For.ME); it shows OpenAI's mark, a trademark of OpenAI |
| `spotify-icon-green.svg`, `spotify-icon-black.svg`, `spotify-icon-white.svg` | Spotify (Plugin catalog and page header) | Official Spotify Icon (`Primary_Logo_*_RGB.svg`) from [Spotify Design & Branding Guidelines](https://developer.spotify.com/documentation/design) (`2024-spotify-logo-icon.zip`), unmodified | Proprietary trademark of Spotify AB; used under Spotify's Developer Terms and Design & Branding Guidelines |
| `spotify-full-black.svg`, `spotify-full-white.svg` | Spotify (Playback preview attribution) | Official Spotify Full Logo (`Full_Logo_*_RGB.svg`) from [Spotify Design & Branding Guidelines](https://developer.spotify.com/documentation/design) (`2024-spotify-full-logo.zip`), unmodified | Proprietary trademark of Spotify AB; used under Spotify's Developer Terms and Design & Branding Guidelines |
| `spotify-like.svg`, `spotify-liked.svg` | Spotify Like button (`+` / saved check) | Official Spotify Like Icon (`like-icon-like.svg`, `like-icon-liked.svg`) from [Spotify Design & Branding Guidelines](https://developer.spotify.com/documentation/design) (`like-icon-svg.zip`), stored unmodified (accessibility exception below) | Proprietary asset of Spotify AB; used under Spotify's Developer Terms and Design & Branding Guidelines |
| `media.svg` | Media | Lucide `music` | ISC |
| `volume.svg` | Volume | Lucide `volume-2` | ISC |
| `custom.svg` | Custom | Lucide `braces` | ISC |
| `spotify-full-green.svg`, `spotify-full-white.svg`, `spotify-full-black.svg` | Spotify full logo (Now playing attribution) | Spotify Design & Branding Guidelines (`2024-spotify-full-logo.zip`, `Full_Logo_*_RGB.svg`, unmodified) | Spotify Developer Terms of Service; trademark of Spotify AB (not open-source licensed) |
| `spotify-icon-green.svg`, `spotify-icon-white.svg`, `spotify-icon-black.svg` | Spotify icon (compact Now playing attribution) | Spotify Design & Branding Guidelines (`2024-spotify-logo-icon.zip`, `Primary_Logo_*_RGB.svg`, unmodified) | Spotify Developer Terms of Service; trademark of Spotify AB (not open-source licensed) |

`LICENSE-lucide.txt` is Lucide's licence, which the ISC files need beside them. Simple Icons
withdrew the Windows mark at its owner's request, so the four squares are drawn here. The
CLIProxyAPI icon is a full-colour picture and draws in its own colours; the Spotify icon and full
logo draw unmodified in their official green-on-black or black/white colourways with half-height
clear space and minimum digital widths (21 px icon, 70 px full logo); the other marks draw in
white on the brand colour of their tile (`TileColours` in `ui/plugin-tiles.slint`). Every mark is
listed with its source on the Licences page, which says the marks belong to their owners.

### Accessibility exception for the Spotify Like icon

The official `like-icon-like.svg` asset ships only as a white outline, which would be invisible on
light controls, so the window tints `spotify-like.svg` to the theme's control ink colour (and
disabled ink when disabled) for legibility across light, dark and High Contrast themes.
`spotify-liked.svg` draws unmodified in Spotify's `#1ABC54` green in light and dark themes, and
adopts the OS High Contrast highlight/disabled colour only while a system High Contrast theme is
active so the button meets OS contrast requirements. The Spotify Tile on the Virtual Device draws
the heart the same way.

## Tile picker icons

`ui/action-glyphs.slint` draws one icon per Tile action and per source in the Tile picker, as path
data rather than files. They are Lucide icons (ISC, `LICENSE-lucide.txt` here): `keyboard`,
`skip-forward`, `arrow-big-up`, `app-window`, `globe`, `layers`, `terminal`, `image`, `tag`,
`music`, `volume-2`, `cpu`, `memory-stick`, `gauge`, `hard-drive`, `arrow-down`, `arrow-up`,
`user`, `activity`, `braces`, `zap`, `monitor` and `sparkles`, some simplified.

`ui/media-glyphs.slint` holds the playback control icons that the Spotify Plugin page and the
Spotify Tiles share. They are Lucide icons too (ISC): `skip-back`, `play`, `pause`, `skip-forward`,
`shuffle`, `repeat`, `repeat-1`, `minus`, `plus` and `volume-1`.

## Trademarks

The Licences page carries the notice in `about::TRADEMARKS` (`src/about.rs`) and lists each mark
with its source. Simple Icons' CC0 covers the drawings, not the trademarks they show.
