"""Cuts the Virtual Device's bundled fonts. See README.md in this folder for the sources and the command."""
import sys

from fontTools import subset
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

# The glyph set of the Firmware's label fonts (docs/firmware.md, "Fonts").
TEXT = (
    list(range(0x20, 0x7F))
    + list(range(0xA0, 0x100))
    + [0x2013, 0x2014, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2026, 0x2212]
)
# The LVGL symbols the six `lv:` icons draw (schema/README.md, "Tiles").
SYMBOLS = [0xF026, 0xF027, 0xF028, 0xF048, 0xF04B, 0xF04C, 0xF051]


def rename(font, family, weight):
    name = font["name"]
    for name_id in (16, 17, 21, 22, 25):
        name.removeNames(nameID=name_id)
    name.setName(family, 1, 3, 1, 0x409)
    name.setName("Regular", 2, 3, 1, 0x409)
    name.setName(family, 4, 3, 1, 0x409)
    name.setName(family.replace(" ", "") + "-Regular", 6, 3, 1, 0x409)
    name.setName(family + ";" + family.replace(" ", ""), 3, 3, 1, 0x409)
    for record in list(name.names):
        if record.platformID != 3:
            name.names.remove(record)
    font["OS/2"].usWeightClass = weight


def keep(font, unicodes):
    options = subset.Options()
    options.layout_features = ["kern", "liga"]
    options.name_IDs = ["*"]
    options.notdef_outline = True
    options.hinting = False
    subsetter = subset.Subsetter(options)
    subsetter.populate(unicodes=unicodes)
    subsetter.subset(font)


def main(archivo, font_awesome, out):
    for family, wght, wdth, file in [
        ("Deck Archivo Medium", 520, 100, "DeckArchivo-Medium.ttf"),
        ("Deck Archivo Nameplate", 620, 118, "DeckArchivo-Nameplate.ttf"),
    ]:
        font = instancer.instantiateVariableFont(TTFont(archivo), {"wght": wght, "wdth": wdth})
        keep(font, TEXT)
        rename(font, family, wght)
        font.save(f"{out}/{file}")
    font = TTFont(font_awesome)
    keep(font, SYMBOLS)
    rename(font, "Deck Symbols", 900)
    font.save(f"{out}/DeckSymbols.ttf")


if __name__ == "__main__":
    main(*sys.argv[1:4])
