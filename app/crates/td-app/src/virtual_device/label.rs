//! The Firmware's label-fitting rule (`fit_label` and `stack_icon` in
//! `firmware/components/ui/ui_deck.c`), decided in design pixels: the board's 1024 by 600 screen,
//! where the renderer then scales everything by the same factor as the Tile geometry.
//!
//! Text is measured with the bundled Archivo Medium (`app/fonts`), the font the Firmware's bitmap
//! fonts are cut from, the way LVGL measures them: each glyph's advance plus its kerning with the
//! next glyph, rounded to a whole pixel per glyph. The line heights are the Firmware fonts' own.
use std::sync::OnceLock;
use ttf_parser::{Face, GlyphId, gpos::PairAdjustment, gpos::PositioningSubtable};

const FONT: &[u8] = include_bytes!("../../../../fonts/DeckArchivo-Medium.ttf");
/// `ui_theme.media.label_inset`: a fitted label stays this far clear of the Tile's sides.
pub(crate) const LABEL_INSET: i32 = 16;
/// LVGL's dots mode ends a cut label in three full stops.
const DOTS: &str = "...";

/// The Firmware's three label fonts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TextSize {
    /// `font_legend`, Archivo Medium 44: a Tile's own text.
    Legend,
    /// `font_label`, Archivo Medium 26: a label under an icon, or one too wide for the legend.
    Label,
    /// `font_sub`, Archivo Medium 22: the last step down.
    Sub,
}

impl TextSize {
    pub(crate) fn px(self) -> i32 {
        match self {
            Self::Legend => 44,
            Self::Label => 26,
            Self::Sub => 22,
        }
    }

    /// The `line_height` of the Firmware's generated font.
    pub(crate) fn line_height(self) -> i32 {
        match self {
            Self::Legend => 42,
            Self::Label => 30,
            Self::Sub => 26,
        }
    }

    /// The `base_line` of the Firmware's generated font: the baseline's height above the bottom
    /// of the line.
    pub(crate) fn base_line(self) -> i32 {
        match self {
            Self::Legend => 9,
            Self::Label | Self::Sub => 5,
        }
    }
}

/// A label as the Firmware draws it: its font and its lines, centred. A cut label fills the
/// Tile's height from its top, as LVGL's dots mode does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fitted {
    pub size: TextSize,
    pub lines: Vec<String>,
    pub cut: bool,
}

/// A label with no icon: the legend font when it is Basic Latin and fits the Tile, else the
/// label and then the sub font when one line fits `tile_w - 2 * LABEL_INSET`, else the sub font
/// wrapped to that width and cut with dots where it is taller than the Tile.
pub(crate) fn fit_label(text: &str, tile_w: i32, tile_h: i32) -> Fitted {
    let one_line = |size| Fitted {
        size,
        lines: vec![text.to_owned()],
        cut: false,
    };
    if text.is_ascii()
        && width(text, TextSize::Legend) <= tile_w
        && TextSize::Legend.line_height() <= tile_h
    {
        return one_line(TextSize::Legend);
    }
    let max_w = tile_w - 2 * LABEL_INSET;
    for size in [TextSize::Label, TextSize::Sub] {
        if width(text, size) <= max_w && size.line_height() <= tile_h {
            return one_line(size);
        }
    }
    let size = TextSize::Sub;
    let mut lines = wrap(text, size, max_w);
    let shown = (tile_h / size.line_height()).max(1) as usize;
    let cut = lines.len() > shown;
    if cut {
        lines.truncate(shown);
        let last = lines.last_mut().expect("at least one line shows");
        *last = with_dots(last, size, max_w);
    }
    Fitted { size, lines, cut }
}

/// An icon caption shows the first line wrapped to the width between the Tile's insets.
pub(crate) fn caption(text: &str, tile_w: i32) -> String {
    let first = text.lines().next().unwrap_or_default();
    wrap(first, TextSize::Label, tile_w - 2 * LABEL_INSET)
        .into_iter()
        .next()
        .unwrap_or_default()
}

/// How wide LVGL draws `text` in one line, in design pixels.
pub(crate) fn width(text: &str, size: TextSize) -> i32 {
    let metrics = metrics();
    let glyphs: Vec<GlyphId> = text.chars().map(|c| metrics.glyph(c)).collect();
    glyphs
        .iter()
        .enumerate()
        .map(|(index, &glyph)| {
            let kern = glyphs
                .get(index + 1)
                .map_or(0, |&next| metrics.kerning(glyph, next));
            metrics.advance_px(glyph, kern, size)
        })
        .sum()
}

/// LVGL's word wrap: lines break after spaces, and a word wider than a whole line breaks
/// between letters.
fn wrap(text: &str, size: TextSize, max_w: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        let joined = format!("{line}{word}");
        if line.is_empty() || width(joined.trim_end(), size) <= max_w {
            line = joined;
        } else {
            lines.push(std::mem::take(&mut line).trim_end().to_owned());
            line = word.to_owned();
        }
        while width(line.trim_end(), size) > max_w && line.chars().count() > 1 {
            let mut head = String::new();
            for c in line.chars() {
                let next = format!("{head}{c}");
                if !head.is_empty() && width(&next, size) > max_w {
                    break;
                }
                head = next;
            }
            line = line[head.len()..].to_owned();
            lines.push(head);
        }
    }
    if !line.trim_end().is_empty() || lines.is_empty() {
        lines.push(line.trim_end().to_owned());
    }
    lines
}

/// The last line shown of a cut label: the letters that leave room for the dots, then the dots.
fn with_dots(line: &str, size: TextSize, max_w: i32) -> String {
    let room = max_w - width(DOTS, size);
    let mut kept = String::new();
    for c in line.chars() {
        let next = format!("{kept}{c}");
        if width(&next, size) > room {
            break;
        }
        kept = next;
    }
    kept + DOTS
}

struct Metrics {
    face: Face<'static>,
    units: f32,
}

fn metrics() -> &'static Metrics {
    static METRICS: OnceLock<Metrics> = OnceLock::new();
    METRICS.get_or_init(|| {
        let face = Face::parse(FONT, 0).expect("the bundled font parses");
        let units = f32::from(face.units_per_em());
        Metrics { face, units }
    })
}

impl Metrics {
    /// A letter outside the font measures as the font's missing-glyph box.
    fn glyph(&self, c: char) -> GlyphId {
        self.face.glyph_index(c).unwrap_or(GlyphId(0))
    }

    /// lv_font_conv stores advances and kerning in sixteenths of a pixel, and LVGL rounds their
    /// sum to a whole pixel for each glyph.
    fn advance_px(&self, glyph: GlyphId, kern: i16, size: TextSize) -> i32 {
        let sixteenths = |units: f32| (units * size.px() as f32 * 16.0 / self.units).round() as i32;
        let advance = sixteenths(f32::from(self.face.glyph_hor_advance(glyph).unwrap_or(0)));
        (advance + sixteenths(f32::from(kern)) + 8) >> 4
    }

    /// The pair kerning of the font's GPOS table, in font units.
    fn kerning(&self, first: GlyphId, second: GlyphId) -> i16 {
        let Some(gpos) = self.face.tables().gpos else {
            return 0;
        };
        let mut total = 0;
        for lookup in gpos.lookups {
            for subtable in lookup.subtables.into_iter::<PositioningSubtable>() {
                let PositioningSubtable::Pair(pair) = subtable else {
                    continue;
                };
                let found = match pair {
                    PairAdjustment::Format1 { coverage, sets } => coverage
                        .get(first)
                        .and_then(|index| sets.get(index))
                        .and_then(|set| set.get(second)),
                    PairAdjustment::Format2 {
                        coverage,
                        classes,
                        matrix,
                    } => coverage
                        .get(first)
                        .and_then(|_| matrix.get((classes.0.get(first), classes.1.get(second)))),
                };
                if let Some((value, _)) = found {
                    total += value.x_advance;
                    break;
                }
            }
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-column Tile of the Firmware's 4 by 3 landscape grid, in design pixels.
    const W: i32 = 230;
    const H: i32 = 136;

    #[test]
    fn a_short_label_keeps_the_legend_font() {
        let fitted = fit_label("F1", W, H);
        assert_eq!(fitted.size, TextSize::Legend);
        assert_eq!(fitted.lines, ["F1"]);
    }

    #[test]
    fn a_label_too_wide_for_the_legend_steps_down_to_the_label_then_the_sub_font() {
        let label = "Show desktop";
        assert!(width(label, TextSize::Legend) > W);
        assert_eq!(fit_label(label, W, H).size, TextSize::Label);
        let narrow = width(label, TextSize::Sub) + 2 * LABEL_INSET;
        assert!(width(label, TextSize::Label) > narrow - 2 * LABEL_INSET);
        let fitted = fit_label(label, narrow, H);
        assert_eq!((fitted.size, fitted.lines.len()), (TextSize::Sub, 1));
    }

    #[test]
    fn letters_outside_basic_latin_start_at_the_label_font() {
        assert_eq!(fit_label("Café", W, H).size, TextSize::Label);
    }

    #[test]
    fn a_long_label_wraps_in_the_sub_font_and_ends_in_dots_where_the_tile_is_too_short() {
        let label = "Open the browser";
        let wrapped = fit_label(label, 120, H);
        assert_eq!(wrapped.size, TextSize::Sub);
        assert!(wrapped.lines.len() > 1, "{wrapped:?}");
        assert_eq!(wrapped.lines.concat().replace(' ', ""), "Openthebrowser");
        for line in &wrapped.lines {
            assert!(
                width(line, TextSize::Sub) <= 120 - 2 * LABEL_INSET,
                "{line}"
            );
        }
        assert!(!wrapped.cut);
        let cut = fit_label(label, 120, 40);
        assert!(cut.cut);
        assert_eq!(cut.lines.len(), 1);
        assert!(cut.lines[0].ends_with(DOTS), "{cut:?}");
        assert!(width(&cut.lines[0], TextSize::Sub) <= 120 - 2 * LABEL_INSET);
    }

    #[test]
    fn an_unbreakable_label_breaks_between_letters() {
        let label = "Supercalifragil";
        let fitted = fit_label(label, 100, H);
        assert_eq!(fitted.size, TextSize::Sub);
        assert!(fitted.lines.len() > 1, "{fitted:?}");
        assert_eq!(fitted.lines.concat(), label);
        for line in &fitted.lines {
            assert!(
                width(line, TextSize::Sub) <= 100 - 2 * LABEL_INSET,
                "{line}"
            );
        }
        let cut = fit_label(label, 100, 30);
        assert_eq!(cut.lines.len(), 1);
        assert!(cut.lines[0].ends_with(DOTS));
    }

    #[test]
    fn a_short_tile_drops_the_legend_for_its_line_height() {
        assert_eq!(fit_label("F1", W, 41).size, TextSize::Label);
    }

    #[test]
    fn a_long_icon_caption_shows_the_first_wrapped_line() {
        let tile_w = 120;
        let max_w = tile_w - 2 * LABEL_INSET;
        let text = "Volume down now";
        let wrapped = wrap(text, TextSize::Label, max_w);
        let shown = caption(text, tile_w);
        assert!(wrapped.len() > 1);
        assert_eq!(shown, wrapped[0]);
        assert!(width(&shown, TextSize::Label) <= max_w);
        assert_eq!(caption("First line\nSecond line", W), "First line");
    }

    /// The advances match the Firmware's generated fonts to the sixteenth of a pixel that
    /// lv_font_conv stores, give or take its rounding.
    #[test]
    fn advances_match_the_firmware_fonts() {
        let fonts = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../firmware/components/ui/fonts"
        );
        for size in [TextSize::Legend, TextSize::Label, TextSize::Sub] {
            let path = format!("{fonts}/ui_font_medium_{}.c", size.px());
            let source = std::fs::read_to_string(&path).expect("the Firmware font is in the repo");
            let advances: Vec<i32> = source
                .lines()
                .filter_map(|line| line.split(".adv_w = ").nth(1))
                .map(|rest| rest.split(',').next().unwrap().parse().unwrap())
                .skip(1)
                .take(95)
                .collect();
            assert_eq!(advances.len(), 95);
            let metrics = metrics();
            for (offset, firmware) in advances.into_iter().enumerate() {
                let c = char::from(0x20 + offset as u8);
                let ours = metrics.face.glyph_hor_advance(metrics.glyph(c)).unwrap();
                let ours = (f32::from(ours) * size.px() as f32 * 16.0 / metrics.units).round();
                assert!(
                    (ours as i32 - firmware).abs() <= 1,
                    "{c:?} at {} px: {ours} against {firmware}",
                    size.px()
                );
            }
        }
    }
}
