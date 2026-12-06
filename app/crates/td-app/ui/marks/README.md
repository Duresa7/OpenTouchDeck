# Plugin marks

Single-colour 24 px marks for the Plugins list and the PC plugin. Each file draws in black; the
window tints it with `colorize`. The PC plugin shows the running system's mark (`Theme.os`).

| File | Shows | Source | Licence |
| --- | --- | --- | --- |
| `linux.svg` | PC on Linux | Simple Icons `linux`, simple-icons 16.38.1 | CC0-1.0 |
| `macos.svg` | PC on macOS | Simple Icons `apple`, simple-icons 16.38.1 | CC0-1.0 |
| `windows.svg` | PC on Windows | Lucide `monitor`, lucide-static 1.80.0 | ISC |
| `media.svg` | Media | Lucide `music` | ISC |
| `volume.svg` | Volume | Lucide `volume-2` | ISC |
| `custom.svg` | Custom | Lucide `braces` | ISC |
| `neutral-ai.svg` | CLIProxyAPI | Lucide `sparkles` | ISC |
| `neutral-logo.svg` | Brandfetch | Lucide `shapes` | ISC |

`LICENSE-lucide.txt` is Lucide's licence, which the ISC files need beside them.

## Why some plugins have a neutral glyph

- **Windows.** Simple Icons no longer carries the Windows mark: it was withdrawn at its owner's
  request. A generic monitor stands in.
- **CLIProxyAPI.** The project (MIT) has no logo of its own; its repository only carries the
  logos of the AI providers it connects to.
- **Brandfetch.** Its terms keep all rights in its brand assets and grant no use of its own logo,
  and its logo fair-use guide says a third-party logo on your own product isn't fair use.

Use an official mark only when its owner's terms allow it in a GPL app, and record the source here.

## Tile picker icons

`ui/action-glyphs.slint` draws one icon per Tile action and per source in the Tile picker, as path
data rather than files. They are Lucide icons (ISC, `LICENSE-lucide.txt` here): `keyboard`,
`skip-forward`, `arrow-big-up`, `app-window`, `globe`, `layers`, `terminal`, `image`, `tag`,
`music`, `volume-2`, `cpu`, `memory-stick`, `gauge`, `hard-drive`, `arrow-down`, `arrow-up`,
`user`, `activity`, `braces`, `zap`, `monitor` and `sparkles`, some simplified.

## Trademarks

The Licences page carries this line (`about::TRADEMARKS` in `src/about.rs`):

> Windows is a trademark of Microsoft. Linux is a trademark of Linus Torvalds. macOS is a
> trademark of Apple. Other names and logos belong to their owners. Showing them doesn't mean
> they endorse Open TouchDeck.

Simple Icons' CC0 covers the drawings, not the trademarks they show.
