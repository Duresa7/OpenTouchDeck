# Virtual Device fonts

The Virtual Device draws its Tiles with the fonts the Firmware draws with, so a Layout looks the same on a
board and on a monitor.

| File | Family | Source | Licence |
| --- | --- | --- | --- |
| `DeckArchivo-Medium.ttf` | Deck Archivo Medium | Archivo, `wght=520 wdth=100`: the Firmware's legend, label and sub fonts | SIL OFL 1.1, [OFL-Archivo.txt](OFL-Archivo.txt) |
| `DeckArchivo-Nameplate.ttf` | Deck Archivo Nameplate | Archivo, `wght=620 wdth=118`: the Firmware's Page title font | SIL OFL 1.1, [OFL-Archivo.txt](OFL-Archivo.txt) |
| `DeckSymbols.ttf` | Deck Symbols | Font Awesome 5 Free Solid 5.15.4: the glyphs of the six `lv:` icons | SIL OFL 1.1, [LICENSE-font-awesome.txt](LICENSE-font-awesome.txt) |

Archivo is the variable font the Firmware's fonts are cut from, `Archivo[wdth,wght].ttf` version 2.001 at commit
`b5d63988ce19d044d3e10362de730af00526b672` (see [docs/firmware.md](../../docs/firmware.md#fonts)). Each Archivo
file keeps the Firmware's glyph set. The `lv:` icons are LVGL symbols, which LVGL takes from Font Awesome 5 Free;
`DeckSymbols.ttf` keeps only the seven glyphs those icons use, from `webfonts/fa-solid-900.ttf` in
`fontawesome-free-5.15.4-web.zip` of the Font Awesome 5.15.4 release.

The files carry their own family names so an installed Archivo or Font Awesome can't take their place. To cut them
again, install fontTools 4.60.1 (`pip install fonttools==4.60.1`) and run:

```sh
python cut.py "Archivo[wdth,wght].ttf" fa-solid-900.ttf .
```
