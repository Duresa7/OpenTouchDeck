//! The value of one live stream, as `v2.live.set` carries it and as an Integration reports it.

use serde::{Serialize, Serializer};
use unicode_normalization::UnicodeNormalization;

use crate::layout::StreamType;

/// The largest magnitude a number in a live value may have.
pub const VALUE_MAX: f64 = 1e9;

/// A live value, typed as a Tile stream declares it.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveValue {
    Number(f64),
    Series(Vec<f64>),
    Text(String),
    /// An Asset reference `sha256:<id>`, or `None` to clear the picture.
    Image(Option<String>),
}

impl LiveValue {
    pub fn kind(&self) -> StreamType {
        match self {
            LiveValue::Number(_) => StreamType::Number,
            LiveValue::Series(_) => StreamType::Series,
            LiveValue::Text(_) => StreamType::Text,
            LiveValue::Image(_) => StreamType::Image,
        }
    }

    /// Whether a Device with these caps accepts the value's shape: numbers finite and within ±1e9, a series of 1
    /// to `series` of them, and text of at most `text_bytes` bytes.
    pub fn fits(&self, series: usize, text_bytes: usize) -> bool {
        let number = |v: &f64| v.is_finite() && v.abs() <= VALUE_MAX;
        match self {
            LiveValue::Number(v) => number(v),
            LiveValue::Series(values) => {
                !values.is_empty() && values.len() <= series && values.iter().all(number)
            }
            LiveValue::Text(text) => text_bytes > 0 && text.len() <= text_bytes,
            LiveValue::Image(_) => true,
        }
    }
}

const LATIN_EXTENDED_A: [&str; 128] = [
    "A", "a", "A", "a", "A", "a", "C", "c", "C", "c", "C", "c", "C", "c", "D", "d", "D", "d", "E",
    "e", "E", "e", "E", "e", "E", "e", "E", "e", "G", "g", "G", "g", "G", "g", "G", "g", "H", "h",
    "H", "h", "I", "i", "I", "i", "I", "i", "I", "i", "I", "i", "IJ", "ij", "J", "j", "K", "k",
    "k", "L", "l", "L", "l", "L", "l", "L", "l", "L", "l", "N", "n", "N", "n", "N", "n", "'n", "N",
    "n", "O", "o", "O", "o", "O", "o", "OE", "oe", "R", "r", "R", "r", "R", "r", "S", "s", "S",
    "s", "S", "s", "S", "s", "T", "t", "T", "t", "T", "t", "U", "u", "U", "u", "U", "u", "U", "u",
    "U", "u", "U", "u", "W", "w", "Y", "y", "Y", "Z", "z", "Z", "z", "Z", "z", "s",
];

/// Text an Integration reports, made fit for a Device that draws `max_bytes` of the glyph set in `docs/design.md`
/// (Fonts on the Device), by the rules and vectors in `schema/live/text-vectors.json`.
pub fn fit_text(text: &str, max_bytes: usize) -> String {
    let mut folded = String::with_capacity(text.len());
    for c in text.nfc() {
        match c {
            '\u{0}'..='\u{1f}' | '\u{7f}'..='\u{9f}' | '\u{2028}' | '\u{2029}' => folded.push(' '),
            '\u{200b}'..='\u{200d}'
            | '\u{2060}'
            | '\u{feff}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{300}'..='\u{36f}' => {}
            '\u{100}'..='\u{17f}' => folded.push_str(LATIN_EXTENDED_A[c as usize - 0x100]),
            '\u{218}' => folded.push('S'),
            '\u{219}' => folded.push('s'),
            '\u{21a}' => folded.push('T'),
            '\u{21b}' => folded.push('t'),
            '\u{2010}'..='\u{2012}' | '\u{2015}' => folded.push('\u{2013}'),
            '\u{2000}'..='\u{200a}' | '\u{202f}' | '\u{205f}' | '\u{3000}' => folded.push(' '),
            '\u{2039}' => folded.push('<'),
            '\u{203a}' => folded.push('>'),
            c => folded.push(c),
        }
    }
    let mut fitted = String::with_capacity(max_bytes.min(folded.len()));
    for word in folded.split_whitespace() {
        let gap = usize::from(!fitted.is_empty());
        if fitted.len() + gap >= max_bytes {
            break;
        }
        if gap == 1 {
            fitted.push(' ');
        }
        for c in word.chars() {
            if fitted.len() + c.len_utf8() > max_bytes {
                return fitted.trim_end_matches(' ').to_owned();
            }
            fitted.push(c);
        }
    }
    fitted.trim_end_matches(' ').to_owned()
}

/// Seconds until a limit resets, as the meter caption prints them: "18 min left", "3 hr left", "Resets in 2 days".
pub fn format_time_left(seconds: f64) -> String {
    let seconds = seconds as u64;
    match seconds {
        0 => "0 min left".into(),
        1..3600 => format!("{} min left", (seconds / 60).max(1)),
        3600..86400 => format!("{} hr left", seconds / 3600),
        _ => {
            let days = seconds / 86400;
            let unit = if days == 1 { "day" } else { "days" };
            format!("Resets in {days} {unit}")
        }
    }
}

/// A number as the Device's graph headline and ceiling print it, by the `graph_values` vectors in
/// `schema/live/text-vectors.json`: a percent whole, bytes and byte rates on a B, KB, MB, GB ladder with one decimal
/// below 10, and other numbers to at most three decimals with their unit after a space. A ceiling drops a `.0`.
pub fn format_number(value: f64, unit: &str, is_ceiling: bool) -> String {
    // Negative zero reads as zero.
    let value = if value == 0.0 { 0.0 } else { value };
    if unit == "%" {
        let whole = value.round() as i64;
        return format!("{whole}%");
    }

    const RATES: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    const SIZES: [&str; 4] = ["B", "KB", "MB", "GB"];
    let unit = match unit {
        "bytes/s" => "B/s",
        "bytes" => "B",
        unit => unit,
    };
    let ladder = if RATES.contains(&unit) {
        Some(RATES)
    } else if SIZES.contains(&unit) {
        Some(SIZES)
    } else {
        None
    };
    if let Some((rates, mut scale)) =
        ladder.and_then(|rates| Some((rates, rates.iter().position(|&rate| rate == unit)?)))
    {
        let mut rate = value;
        // Steps up a unit when the value, as it will print, reaches 1000: 999.96 KB/s prints
        // as "1.0 MB/s", not "1000 KB/s".
        let shown = |rate: f64| {
            if (rate * 10.0).round().abs() < 100.0 {
                (rate * 10.0).round() / 10.0
            } else {
                rate.round()
            }
        };
        while shown(rate).abs() >= 1_000.0 && scale + 1 < rates.len() {
            rate /= 1_000.0;
            scale += 1;
        }
        // A small negative value that rounds to zero reads as zero: adding 0.0 turns -0.0 into 0.0.
        let tenths = (rate * 10.0).round() / 10.0 + 0.0;
        let whole = rate.round() + 0.0;
        let rate_unit = rates[scale];
        return if tenths.abs() < 10.0 && (!is_ceiling || tenths.fract() != 0.0) {
            format!("{tenths:.1} {rate_unit}")
        } else {
            format!("{whole:.0} {rate_unit}")
        };
    }

    let mut formatted = if value != 0.0 && value.abs() < 0.001 {
        format!("{value:.2e}")
    } else {
        let decimal = format!("{value:.3}");
        let decimal = decimal.trim_end_matches('0').trim_end_matches('.');
        let decimal = if decimal == "-0" { "0" } else { decimal };
        let (whole, fraction) = decimal.split_once('.').unwrap_or((decimal, ""));
        let digits = whole.trim_start_matches('-');
        let mut grouped = String::new();
        if whole.starts_with('-') {
            grouped.push('-');
        }
        for (index, digit) in digits.chars().enumerate() {
            if index != 0 && (digits.len() - index).is_multiple_of(3) {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        if !fraction.is_empty() {
            grouped.push('.');
            grouped.push_str(fraction);
        }
        grouped
    };
    if !unit.is_empty() {
        formatted.push(' ');
        formatted.push_str(unit);
    }
    formatted
}

/// A whole number goes on the wire without a fraction, as `schema/protocol/golden-frames-v2.json` writes it.
fn wire_number<S: Serializer>(value: f64, serializer: S) -> Result<S::Ok, S::Error> {
    if value.fract() == 0.0 && value.abs() <= VALUE_MAX {
        serializer.serialize_i64(value as i64)
    } else {
        serializer.serialize_f64(value)
    }
}

impl Serialize for LiveValue {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Number(f64);
        impl Serialize for Number {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                wire_number(self.0, serializer)
            }
        }
        match self {
            LiveValue::Number(v) => wire_number(*v, serializer),
            LiveValue::Series(values) => serializer.collect_seq(values.iter().map(|v| Number(*v))),
            LiveValue::Text(text) => serializer.serialize_str(text),
            LiveValue::Image(image) => image.serialize(serializer),
        }
    }
}

/// A screen's size in pixels, in the orientation the Layout uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSize {
    pub w: u16,
    pub h: u16,
}

/// A Tile's rect in screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PixelRect {
    pub x: i32,
    pub y: i32,
    pub w: u16,
    pub h: u16,
}

/// Where a Tile sits on a Device's screen, as the Firmware draws it (`ui_geometry` and `ui_tile_rect` in
/// `firmware/components/td_ui_core`). None for a missing or non-grid Page, a missing Tile, an invalid grid or span,
/// or an empty screen.
pub fn tile_rect(
    layout: &crate::Layout,
    page_id: &str,
    tile_id: &str,
    screen: ScreenSize,
) -> Option<PixelRect> {
    layout.pages.iter().find_map(|page| match page {
        crate::layout::Page::Grid {
            id,
            rows,
            cols,
            tiles,
            ..
        } if id == page_id => {
            let tile = tiles.iter().find(|tile| tile.id == tile_id)?;
            cell_rect(
                screen,
                layout.full_screen,
                [*rows, *cols],
                [tile.row, tile.col, tile.row_span, tile.col_span],
            )
        }
        _ => None,
    })
}

/// The rect of a cell span `[row, col, row_span, col_span]` on a `[rows, cols]` grid, by the rules and vectors in
/// `schema/live/tile-geometry-vectors.json`.
pub fn cell_rect(
    screen: ScreenSize,
    full_screen: bool,
    grid: [u8; 2],
    cell: [u8; 4],
) -> Option<PixelRect> {
    const GRID_MAX: u32 = 8;
    let (w, h) = (u32::from(screen.w), u32::from(screen.h));
    let [rows, cols] = grid.map(u32::from);
    let [row, col, row_span, col_span] = cell.map(u32::from);
    let fits = |n| (1..=GRID_MAX).contains(&n);
    if w == 0
        || h == 0
        || !fits(rows)
        || !fits(cols)
        || row_span == 0
        || col_span == 0
        || row + row_span > rows
        || col + col_span > cols
    {
        return None;
    }
    let scaled = |px: u32| px * w.min(h) / 600;
    let (x, y, area_w, area_h) = if full_screen {
        (0, 0, w, h)
    } else {
        let title = scaled(56);
        let pager = scaled(36);
        let margin_x = scaled(28);
        let margin_y = scaled(20);
        let band_h = h.checked_sub(title + pager)?;
        (
            margin_x,
            title + margin_y,
            w.checked_sub(2 * margin_x)?,
            band_h.checked_sub(2 * margin_y)?,
        )
    };
    let gap = scaled(16);
    let edge = |length: u32, cells: u32, n: u32| n * (length + gap) / cells;
    let x0 = edge(area_w, cols, col);
    let x1 = edge(area_w, cols, col + col_span);
    let y0 = edge(area_h, rows, row);
    let y1 = edge(area_h, rows, row + row_span);
    Some(PixelRect {
        x: i32::try_from(x + x0).ok()?,
        y: i32::try_from(y + y0).ok()?,
        w: u16::try_from((x1 - x0).checked_sub(gap)?).ok()?,
        h: u16::try_from((y1 - y0).checked_sub(gap)?).ok()?,
    })
}

/// The side of the square cover a `now-playing` Tile of this size draws, or None when it has no art box, by the
/// rules and vectors in `schema/live/now-playing-vectors.json`.
pub fn art_size(tile_w: u16, tile_h: u16) -> Option<u16> {
    now_playing_layout(tile_w, tile_h).art.map(|r| r.w)
}

impl ScreenSize {
    /// Orient native panel dimensions for the Layout.
    pub fn oriented(self, orientation: crate::layout::Orientation) -> Self {
        let (short, long) = (self.w.min(self.h), self.w.max(self.h));
        match orientation {
            crate::layout::Orientation::Portrait => Self { w: short, h: long },
            crate::layout::Orientation::Landscape => Self { w: long, h: short },
        }
    }
}

/// Inverse of cell edges, including the following gap. Outside indices are retained.
/// Returns None for invalid grids, screens or non-finite pointer coordinates.
pub fn cell_at(
    screen: ScreenSize,
    full_screen: bool,
    grid: [u8; 2],
    x: f64,
    y: f64,
) -> Option<[i32; 2]> {
    let area = cell_rect(screen, full_screen, grid, [0, 0, grid[0], grid[1]])?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let gap = f64::from(u32::from(screen.w.min(screen.h)) * 16 / 600);
    let index = |point: f64, origin: i32, length: u16, cells: u8| {
        (((point - f64::from(origin)).floor() + 1.0) * f64::from(cells) - 1.0)
            / (f64::from(length) + gap)
    };
    Some([
        index(y, area.y, area.h, grid[0]).floor() as i32,
        index(x, area.x, area.w, grid[1]).floor() as i32,
    ])
}

/// The four Now playing tile looks. Unknown values resolve to `Split`, matching `NowPlayingStyled`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NowPlayingStyle {
    Split,
    Poster,
    Pads,
    Text,
}

impl NowPlayingStyle {
    pub fn parse(style: &str) -> Self {
        match style {
            "poster" => Self::Poster,
            "pads" => Self::Pads,
            "text" => Self::Text,
            _ => Self::Split,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Split => "split",
            Self::Poster => "poster",
            Self::Pads => "pads",
            Self::Text => "text",
        }
    }
}

/// Which official Spotify mark fits the Tile's attribution header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotifyMarkKind {
    /// Official full logo (icon + wordmark), minimum 70 px wide.
    FullLogo,
    /// Official standalone icon, minimum 21 px wide.
    Icon,
}

/// Tile-local now-playing geometry. There is no progress bar on the Device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NowPlayingLayout {
    pub art: Option<PixelRect>,
    /// Corner radius in design pixels (12 for plain; 4 on small/medium and 8 on large Spotify Tiles).
    pub art_radius: u16,
    pub text_x: i32,
    pub text_y: i32,
    pub text_w: u16,
    pub text_h: u16,
    pub controls: bool,
    /// Bounding rectangle of the transport control strip, when present.
    pub controls_rect: Option<PixelRect>,
    /// Inner rectangle of the Spotify brand mark (excluding clear space), when present.
    pub mark: Option<PixelRect>,
    pub mark_kind: Option<SpotifyMarkKind>,
    /// Track link hit region (`"open_spotify"`), when present.
    pub link: Option<PixelRect>,
    /// Space kept beside the track link for a full-metadata button. Nothing draws or hits it
    /// yet: Open Spotify already shows the untruncated track, artist and album.
    pub metadata: Option<PixelRect>,
    /// Wire part name and its half-open rectangle.
    pub parts: Vec<(&'static str, PixelRect)>,
}

pub fn now_playing_layout(w: u16, h: u16) -> NowPlayingLayout {
    let size = h
        .saturating_sub(40)
        .min((u32::from(w.saturating_sub(40)) * 2 / 5) as u16)
        .min(256);
    let art = (size >= 48).then_some(PixelRect {
        x: 20,
        y: i32::from((h - size) / 2),
        w: size,
        h: size,
    });
    let text_x = art.map_or(20, |r| r.x + i32::from(r.w) + 20);
    let text_w = w.saturating_sub(20 + text_x as u16);
    let controls = h >= 200 && text_w >= 180;
    let controls_rect = controls.then_some(PixelRect {
        x: text_x,
        y: i32::from(h) - 76,
        w: text_w,
        h: 56,
    });
    let parts = if controls {
        let each = text_w / 3;
        ["previous", "play_pause", "next"]
            .into_iter()
            .enumerate()
            .map(|(i, name)| {
                (
                    name,
                    PixelRect {
                        x: text_x + i as i32 * i32::from(each),
                        y: i32::from(h) - 76,
                        w: if i == 2 { text_w - 2 * each } else { each },
                        h: 56,
                    },
                )
            })
            .collect()
    } else {
        vec![("play_pause", PixelRect { x: 0, y: 0, w, h })]
    };
    NowPlayingLayout {
        art,
        art_radius: 12,
        text_x,
        text_y: art.map_or(20, |r| r.y),
        text_w,
        text_h: if controls {
            (i32::from(h) - 96).max(0) as u16
        } else {
            h.saturating_sub(40)
        },
        controls,
        controls_rect,
        mark: None,
        mark_kind: None,
        link: None,
        metadata: None,
        parts,
    }
}

const SPOTIFY_ART_MIN: u16 = 48;
const SPOTIFY_ART_MAX: u16 = 256;
const SPOTIFY_LINK_W_LARGE: u16 = 124;
const SPOTIFY_LINK_H_LARGE: u16 = 32;
const SPOTIFY_META_LARGE: u16 = 32;
const SPOTIFY_LINK_W_COMPACT: u16 = 112;
const SPOTIFY_LINK_H_COMPACT: u16 = 30;
const SPOTIFY_META_COMPACT: u16 = 30;
const SPOTIFY_HEADER_GAP: u16 = 6;
const SPOTIFY_TEXT_MIN_W: u16 = 140;
const SPOTIFY_TEXT_MIN_H: u16 = 44;
/// The pad row of a wide one-row Pads Tile, and the column width that moves it beside the text.
const SPOTIFY_PADS_ROW_W: u16 = 216;
const SPOTIFY_PADS_ROW_MIN_W: u16 = SPOTIFY_PADS_ROW_W + 12 + 2 * SPOTIFY_TEXT_MIN_W;

struct SpotifyHeader {
    mark: PixelRect,
    mark_kind: SpotifyMarkKind,
    link: PixelRect,
    metadata: PixelRect,
    bottom: i32,
}

struct HeaderCandidate {
    kind: SpotifyMarkKind,
    mark_w: u16,
    mark_h: u16,
    link_w: u16,
    link_h: u16,
    meta_s: u16,
}

const LARGE_HEADER_CANDIDATES: &[HeaderCandidate] = &[
    HeaderCandidate {
        kind: SpotifyMarkKind::FullLogo,
        mark_w: 81,
        mark_h: 22,
        link_w: SPOTIFY_LINK_W_LARGE,
        link_h: SPOTIFY_LINK_H_LARGE,
        meta_s: SPOTIFY_META_LARGE,
    },
    HeaderCandidate {
        kind: SpotifyMarkKind::FullLogo,
        mark_w: 74,
        mark_h: 20,
        link_w: SPOTIFY_LINK_W_COMPACT,
        link_h: SPOTIFY_LINK_H_COMPACT,
        meta_s: SPOTIFY_META_COMPACT,
    },
    HeaderCandidate {
        kind: SpotifyMarkKind::Icon,
        mark_w: 23,
        mark_h: 22,
        link_w: SPOTIFY_LINK_W_COMPACT,
        link_h: SPOTIFY_LINK_H_COMPACT,
        meta_s: SPOTIFY_META_COMPACT,
    },
];

const COMPACT_HEADER_CANDIDATES: &[HeaderCandidate] = &[
    HeaderCandidate {
        kind: SpotifyMarkKind::FullLogo,
        mark_w: 74,
        mark_h: 20,
        link_w: SPOTIFY_LINK_W_COMPACT,
        link_h: SPOTIFY_LINK_H_COMPACT,
        meta_s: SPOTIFY_META_COMPACT,
    },
    HeaderCandidate {
        kind: SpotifyMarkKind::Icon,
        mark_w: 23,
        mark_h: 22,
        link_w: SPOTIFY_LINK_W_COMPACT,
        link_h: SPOTIFY_LINK_H_COMPACT,
        meta_s: SPOTIFY_META_COMPACT,
    },
];

fn spotify_header(x: i32, y: i32, w: u16, large: bool) -> Option<SpotifyHeader> {
    // Prefer the full logo (>= 70 px wide); fall back to the standalone icon (>= 21 px).
    // Exclusion zone is half the icon height (rounded up) on all four sides.
    let candidates = if large {
        LARGE_HEADER_CANDIDATES
    } else {
        COMPACT_HEADER_CANDIDATES
    };

    for c in candidates {
        let clear = c.mark_h.div_ceil(2);
        let mark_outer_w = c.mark_w + 2 * clear;
        let band_h = (c.mark_h + 2 * clear).max(c.link_h).max(c.meta_s);
        let min_w = mark_outer_w + c.link_w + SPOTIFY_HEADER_GAP + c.meta_s;
        if w >= min_w {
            let mark = PixelRect {
                x: x + i32::from(clear),
                y: y + i32::from((band_h - c.mark_h) / 2),
                w: c.mark_w,
                h: c.mark_h,
            };
            let meta_x = x + i32::from(w - c.meta_s);
            let link_x = meta_x - i32::from(SPOTIFY_HEADER_GAP + c.link_w);
            let link = PixelRect {
                x: link_x,
                y: y + i32::from((band_h - c.link_h) / 2),
                w: c.link_w,
                h: c.link_h,
            };
            let metadata = PixelRect {
                x: meta_x,
                y: y + i32::from((band_h - c.meta_s) / 2),
                w: c.meta_s,
                h: c.meta_s,
            };
            return Some(SpotifyHeader {
                mark,
                mark_kind: c.kind,
                link,
                metadata,
                bottom: y + i32::from(band_h),
            });
        }
    }
    None
}

fn spotify_build_layout(
    art: Option<PixelRect>,
    art_radius: u16,
    text: PixelRect,
    controls: bool,
    controls_rect: PixelRect,
    header: SpotifyHeader,
) -> NowPlayingLayout {
    let mut parts = Vec::with_capacity(4);
    if controls {
        let each = controls_rect.w / 3;
        for (i, name) in ["previous", "play_pause", "next"].into_iter().enumerate() {
            parts.push((
                name,
                PixelRect {
                    x: controls_rect.x + i as i32 * i32::from(each),
                    y: controls_rect.y,
                    w: if i == 2 {
                        controls_rect.w - 2 * each
                    } else {
                        each
                    },
                    h: controls_rect.h,
                },
            ));
        }
    } else {
        parts.push(("play_pause", controls_rect));
    }
    parts.push(("open_spotify", header.link));
    NowPlayingLayout {
        art,
        art_radius,
        text_x: text.x,
        text_y: text.y,
        text_w: text.w,
        text_h: text.h,
        controls,
        controls_rect: Some(controls_rect),
        mark: Some(header.mark),
        mark_kind: Some(header.mark_kind),
        link: Some(header.link),
        metadata: Some(header.metadata),
        parts,
    }
}

/// Computes the Spotify-compliant layout for a Tile of `(w, h)` design pixels and `style`,
/// returning `None` when the Tile cannot fit the required art, brand mark with clear space,
/// track link, full-metadata trigger and transport controls without overlap.
pub fn spotify_now_playing_layout(
    w: u16,
    h: u16,
    style: NowPlayingStyle,
) -> Option<NowPlayingLayout> {
    let large = w >= 400 && h >= 240;
    let art_radius = if large { 8 } else { 4 };

    match style {
        NowPlayingStyle::Split => {
            let pad = if large { 16 } else { 12 };
            let art_s = h
                .checked_sub(2 * pad)?
                .min(((u32::from(w.checked_sub(2 * pad)?) * 2) / 5) as u16)
                .min(SPOTIFY_ART_MAX);
            if art_s < SPOTIFY_ART_MIN {
                return None;
            }
            let art = PixelRect {
                x: i32::from(pad),
                y: i32::from((h - art_s) / 2),
                w: art_s,
                h: art_s,
            };
            let col_x = art.x + i32::from(art.w + pad);
            let col_w = w.checked_sub(u16::try_from(col_x).ok()?.checked_add(pad)?)?;
            let header = spotify_header(col_x, if large { 6 } else { 2 }, col_w, large)?;
            let body_y = header.bottom + 4;
            let body_bottom = i32::from(h.checked_sub(pad)?);
            if body_bottom <= body_y {
                return None;
            }
            let body_h = u16::try_from(body_bottom - body_y).ok()?;
            if body_h >= SPOTIFY_TEXT_MIN_H + 8 + 52 && col_w >= 174 {
                let controls_rect = PixelRect {
                    x: col_x,
                    y: body_bottom - 52,
                    w: col_w,
                    h: 52,
                };
                let text = PixelRect {
                    x: col_x,
                    y: body_y,
                    w: col_w,
                    h: u16::try_from(controls_rect.y - body_y - 8).ok()?,
                };
                Some(spotify_build_layout(
                    Some(art),
                    art_radius,
                    text,
                    true,
                    controls_rect,
                    header,
                ))
            } else {
                if body_h < SPOTIFY_TEXT_MIN_H {
                    return None;
                }
                let ctrl_h = body_h.min(52);
                if ctrl_h < 44 {
                    return None;
                }
                if col_w >= SPOTIFY_TEXT_MIN_W + 12 + 168 {
                    let ctrl_w = 180.min(col_w - SPOTIFY_TEXT_MIN_W - 12);
                    let controls_rect = PixelRect {
                        x: col_x + i32::from(col_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: col_x,
                        y: body_y,
                        w: col_w - ctrl_w - 12,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        true,
                        controls_rect,
                        header,
                    ))
                } else if col_w >= SPOTIFY_TEXT_MIN_W + 10 + 52 {
                    let ctrl_w = 56.min(col_w - SPOTIFY_TEXT_MIN_W - 10);
                    let controls_rect = PixelRect {
                        x: col_x + i32::from(col_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: col_x,
                        y: body_y,
                        w: col_w - ctrl_w - 10,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        false,
                        controls_rect,
                        header,
                    ))
                } else {
                    None
                }
            }
        }
        NowPlayingStyle::Poster => {
            let pad = if large { 16 } else { 12 };
            if h >= 220 {
                let inner_w = w.checked_sub(2 * pad)?;
                let header =
                    spotify_header(i32::from(pad), if large { 4 } else { 2 }, inner_w, large)?;
                if w >= 380 {
                    let dock_h: u16 = 72;
                    let dock_y = i32::from(h.checked_sub(dock_h)?);
                    if dock_y <= header.bottom {
                        return None;
                    }
                    let stage_h = u16::try_from(dock_y - header.bottom).ok()?;
                    let art_s = stage_h.saturating_sub(16).min(inner_w).min(SPOTIFY_ART_MAX);
                    if art_s < SPOTIFY_ART_MIN {
                        return None;
                    }
                    let art = PixelRect {
                        x: i32::from((w - art_s) / 2),
                        y: header.bottom + i32::from((stage_h - art_s) / 2),
                        w: art_s,
                        h: art_s,
                    };
                    let ctrl_w = (inner_w / 2).clamp(174, 216);
                    let text_w = inner_w.checked_sub(ctrl_w + 14)?;
                    if text_w < SPOTIFY_TEXT_MIN_W {
                        return None;
                    }
                    let controls_rect = PixelRect {
                        x: i32::from(pad + inner_w - ctrl_w),
                        y: dock_y + 12,
                        w: ctrl_w,
                        h: 48,
                    };
                    let text = PixelRect {
                        x: i32::from(pad),
                        y: dock_y + 10,
                        w: text_w,
                        h: 52,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        true,
                        controls_rect,
                        header,
                    ))
                } else {
                    if inner_w < SPOTIFY_TEXT_MIN_W {
                        return None;
                    }
                    let dock_h: u16 = if h >= 260 { 112 } else { 104 };
                    let ctrl_h: u16 = 44;
                    let dock_y = i32::from(h.checked_sub(dock_h)?);
                    if dock_y <= header.bottom {
                        return None;
                    }
                    let stage_h = u16::try_from(dock_y - header.bottom).ok()?;
                    let art_s = stage_h.saturating_sub(12).min(inner_w).min(SPOTIFY_ART_MAX);
                    if art_s < SPOTIFY_ART_MIN {
                        return None;
                    }
                    let art = PixelRect {
                        x: i32::from((w - art_s) / 2),
                        y: header.bottom + i32::from((stage_h - art_s) / 2),
                        w: art_s,
                        h: art_s,
                    };
                    let controls_rect = PixelRect {
                        x: i32::from(pad),
                        y: i32::from(h - 10 - ctrl_h),
                        w: inner_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: i32::from(pad),
                        y: dock_y + 6,
                        w: inner_w,
                        h: 44,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        inner_w >= 174,
                        controls_rect,
                        header,
                    ))
                }
            } else {
                let art_s = h
                    .checked_sub(2 * pad)?
                    .min(((u32::from(w.checked_sub(2 * pad)?) * 2) / 5) as u16)
                    .min(SPOTIFY_ART_MAX);
                if art_s < SPOTIFY_ART_MIN {
                    return None;
                }
                let art = PixelRect {
                    x: i32::from(pad),
                    y: i32::from((h - art_s) / 2),
                    w: art_s,
                    h: art_s,
                };
                let panel_x = art.x + i32::from(art.w) + 18;
                let panel_w = w.checked_sub(u16::try_from(panel_x).ok()?.checked_add(pad)?)?;
                let header = spotify_header(panel_x, 2, panel_w, false)?;
                let body_y = header.bottom + 4;
                let body_bottom = i32::from(h.checked_sub(pad)?);
                if body_bottom <= body_y {
                    return None;
                }
                let body_h = u16::try_from(body_bottom - body_y).ok()?;
                if body_h < SPOTIFY_TEXT_MIN_H {
                    return None;
                }
                let ctrl_h = body_h.min(52);
                if ctrl_h < 44 {
                    return None;
                }
                if panel_w >= SPOTIFY_TEXT_MIN_W + 12 + 168 {
                    let ctrl_w = 180.min(panel_w - SPOTIFY_TEXT_MIN_W - 12);
                    let controls_rect = PixelRect {
                        x: panel_x + i32::from(panel_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: panel_x,
                        y: body_y,
                        w: panel_w - ctrl_w - 12,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        true,
                        controls_rect,
                        header,
                    ))
                } else if panel_w >= SPOTIFY_TEXT_MIN_W + 10 + 52 {
                    let ctrl_w = 56.min(panel_w - SPOTIFY_TEXT_MIN_W - 10);
                    let controls_rect = PixelRect {
                        x: panel_x + i32::from(panel_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: panel_x,
                        y: body_y,
                        w: panel_w - ctrl_w - 10,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        false,
                        controls_rect,
                        header,
                    ))
                } else {
                    None
                }
            }
        }
        NowPlayingStyle::Pads => {
            let pad = if large { 16 } else { 12 };
            if h >= 210 {
                let inner_w = w.checked_sub(2 * pad)?;
                let pads_h: u16 = if large { 56 } else { 48 };
                let pads_y = i32::from(h.checked_sub(pad + pads_h)?);
                let controls_rect = PixelRect {
                    x: i32::from(pad),
                    y: pads_y,
                    w: inner_w,
                    h: pads_h,
                };
                let three = inner_w >= 174;
                if w >= 360 {
                    let top_h = u16::try_from(pads_y - 12 - i32::from(pad)).ok()?;
                    let art_s = top_h
                        .min(((u32::from(inner_w) * 2) / 5) as u16)
                        .min(SPOTIFY_ART_MAX);
                    if art_s < SPOTIFY_ART_MIN {
                        return None;
                    }
                    let art = PixelRect {
                        x: i32::from(pad),
                        y: i32::from(pad) + i32::from((top_h - art_s) / 2),
                        w: art_s,
                        h: art_s,
                    };
                    let col_x = art.x + i32::from(art.w + pad);
                    let col_w = w.checked_sub(u16::try_from(col_x).ok()?.checked_add(pad)?)?;
                    let header = spotify_header(col_x, if large { 6 } else { 2 }, col_w, large)?;
                    let text_y = header.bottom + 6;
                    let text_h = u16::try_from(pads_y - 10 - text_y).ok()?;
                    if text_h < SPOTIFY_TEXT_MIN_H || col_w < SPOTIFY_TEXT_MIN_W {
                        return None;
                    }
                    let text = PixelRect {
                        x: col_x,
                        y: text_y,
                        w: col_w,
                        h: text_h,
                    };
                    Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        three,
                        controls_rect,
                        header,
                    ))
                } else {
                    let header = spotify_header(i32::from(pad), 2, inner_w, false)?;
                    let mid_y = header.bottom + 4;
                    let mid_bottom = pads_y - 8;
                    if mid_bottom <= mid_y {
                        return None;
                    }
                    let mid_h = u16::try_from(mid_bottom - mid_y).ok()?;
                    if inner_w >= 240 {
                        let art_s = mid_h.min(inner_w - 10 - SPOTIFY_TEXT_MIN_W).min(112);
                        if art_s < SPOTIFY_ART_MIN || mid_h < SPOTIFY_TEXT_MIN_H {
                            return None;
                        }
                        let art = PixelRect {
                            x: i32::from(pad),
                            y: mid_y + i32::from((mid_h - art_s) / 2),
                            w: art_s,
                            h: art_s,
                        };
                        let text = PixelRect {
                            x: art.x + i32::from(art.w + 10),
                            y: mid_y,
                            w: inner_w - art_s - 10,
                            h: mid_h,
                        };
                        Some(spotify_build_layout(
                            Some(art),
                            art_radius,
                            text,
                            three,
                            controls_rect,
                            header,
                        ))
                    } else {
                        if inner_w < SPOTIFY_TEXT_MIN_W {
                            return None;
                        }
                        let text_h: u16 = 46;
                        let gap: u16 = 8;
                        let art_s = mid_h.checked_sub(text_h + gap + 4)?.min(inner_w).min(120);
                        if art_s < SPOTIFY_ART_MIN {
                            return None;
                        }
                        let stack_h = art_s + gap + text_h;
                        let stack_y = mid_y + i32::from((mid_h - stack_h) / 2);
                        let art = PixelRect {
                            x: i32::from((w - art_s) / 2),
                            y: stack_y,
                            w: art_s,
                            h: art_s,
                        };
                        let text = PixelRect {
                            x: i32::from(pad),
                            y: art.y + i32::from(art.h + gap),
                            w: inner_w,
                            h: text_h,
                        };
                        Some(spotify_build_layout(
                            Some(art),
                            art_radius,
                            text,
                            three,
                            controls_rect,
                            header,
                        ))
                    }
                }
            } else {
                let art_s = h
                    .checked_sub(2 * pad)?
                    .min(((u32::from(w.checked_sub(2 * pad)?) * 2) / 5) as u16)
                    .min(SPOTIFY_ART_MAX);
                if art_s < SPOTIFY_ART_MIN {
                    return None;
                }
                let art = PixelRect {
                    x: i32::from(pad),
                    y: i32::from((h - art_s) / 2),
                    w: art_s,
                    h: art_s,
                };
                let col_x = art.x + i32::from(art.w + pad);
                let col_w = w.checked_sub(u16::try_from(col_x).ok()?.checked_add(pad)?)?;
                let header = spotify_header(col_x, 0, col_w, false)?;
                if col_w >= SPOTIFY_PADS_ROW_MIN_W {
                    // A wide one-row Tile (3x1, 4x1): the three pads sit right of the text,
                    // as the other looks place their controls, instead of a long strip below it.
                    let body_y = header.bottom + 4;
                    let body_h = u16::try_from(i32::from(h.checked_sub(pad)?) - body_y).ok()?;
                    let ctrl_h = body_h.min(56);
                    if body_h < SPOTIFY_TEXT_MIN_H || ctrl_h < 44 {
                        return None;
                    }
                    let ctrl_w = SPOTIFY_PADS_ROW_W;
                    let controls_rect = PixelRect {
                        x: col_x + i32::from(col_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: col_x,
                        y: body_y,
                        w: col_w - ctrl_w - 12,
                        h: body_h,
                    };
                    return Some(spotify_build_layout(
                        Some(art),
                        art_radius,
                        text,
                        true,
                        controls_rect,
                        header,
                    ));
                }
                let pads_h: u16 = 42;
                let pads_y = i32::from(h.checked_sub(pad + pads_h)?);
                let text_y = header.bottom + 2;
                let text_h = u16::try_from(pads_y - 4 - text_y).ok()?;
                if col_w < SPOTIFY_TEXT_MIN_W || text_h < SPOTIFY_TEXT_MIN_H {
                    return None;
                }
                let controls_rect = PixelRect {
                    x: col_x,
                    y: pads_y,
                    w: col_w,
                    h: pads_h,
                };
                let text = PixelRect {
                    x: col_x,
                    y: text_y,
                    w: col_w,
                    h: text_h,
                };
                Some(spotify_build_layout(
                    Some(art),
                    art_radius,
                    text,
                    col_w >= 200,
                    controls_rect,
                    header,
                ))
            }
        }
        NowPlayingStyle::Text => {
            let pad_x = if large { 20 } else { 14 };
            let pad_y = if large { 14 } else { 10 };
            let inner_w = w.checked_sub(2 * pad_x)?;
            let header =
                spotify_header(i32::from(pad_x), if large { 4 } else { 2 }, inner_w, large)?;
            if h >= 210 {
                let ctrl_h: u16 = if large { 50 } else { 44 };
                let ctrl_y = i32::from(h.checked_sub(pad_y + ctrl_h)?);
                let controls_rect = PixelRect {
                    x: i32::from(pad_x),
                    y: ctrl_y,
                    w: inner_w,
                    h: ctrl_h,
                };
                let mid_y = header.bottom + 8;
                let mid_bottom = ctrl_y - 12;
                if mid_bottom <= mid_y {
                    return None;
                }
                let mid_h = u16::try_from(mid_bottom - mid_y).ok()?;
                if mid_h < SPOTIFY_TEXT_MIN_H {
                    return None;
                }
                let (art, text_x, text_w) = if w >= 380 && h >= 220 {
                    let art_s = mid_h.min(96);
                    if art_s < SPOTIFY_ART_MIN {
                        return None;
                    }
                    let text_w = inner_w.checked_sub(art_s + 16)?;
                    if text_w < SPOTIFY_TEXT_MIN_W {
                        return None;
                    }
                    let art = PixelRect {
                        x: i32::from(pad_x),
                        y: mid_y + i32::from((mid_h - art_s) / 2),
                        w: art_s,
                        h: art_s,
                    };
                    (Some(art), i32::from(pad_x + art_s + 16), text_w)
                } else {
                    if inner_w < SPOTIFY_TEXT_MIN_W {
                        return None;
                    }
                    (None, i32::from(pad_x), inner_w)
                };
                let (text_y, text_h) = if art.is_some() {
                    (mid_y, mid_h)
                } else {
                    // Narrow tall Text (1x2) omits art: sit right below the header instead of
                    // leaving a large void above "Playing".
                    let top_gap = (mid_h - SPOTIFY_TEXT_MIN_H).min(6);
                    (mid_y + i32::from(top_gap), (mid_h - top_gap).min(104))
                };
                let text = PixelRect {
                    x: text_x,
                    y: text_y,
                    w: text_w,
                    h: text_h,
                };
                Some(spotify_build_layout(
                    art,
                    art_radius,
                    text,
                    inner_w >= 174,
                    controls_rect,
                    header,
                ))
            } else {
                let body_y = header.bottom + 4;
                let body_bottom = i32::from(h.checked_sub(pad_y)?);
                if body_bottom <= body_y {
                    return None;
                }
                let body_h = u16::try_from(body_bottom - body_y).ok()?;
                if body_h < SPOTIFY_TEXT_MIN_H {
                    return None;
                }
                let ctrl_h = body_h.min(50);
                if ctrl_h < 44 {
                    return None;
                }
                if inner_w >= SPOTIFY_TEXT_MIN_W + 14 + 174 {
                    let ctrl_w = 186.min(inner_w - SPOTIFY_TEXT_MIN_W - 14);
                    let controls_rect = PixelRect {
                        x: i32::from(pad_x + inner_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: i32::from(pad_x),
                        y: body_y,
                        w: inner_w - ctrl_w - 14,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        None,
                        art_radius,
                        text,
                        true,
                        controls_rect,
                        header,
                    ))
                } else if inner_w >= SPOTIFY_TEXT_MIN_W + 12 + 52 {
                    let ctrl_w = 56.min(inner_w - SPOTIFY_TEXT_MIN_W - 12);
                    let controls_rect = PixelRect {
                        x: i32::from(pad_x + inner_w - ctrl_w),
                        y: body_y + i32::from((body_h - ctrl_h) / 2),
                        w: ctrl_w,
                        h: ctrl_h,
                    };
                    let text = PixelRect {
                        x: i32::from(pad_x),
                        y: body_y,
                        w: inner_w - ctrl_w - 12,
                        h: body_h,
                    };
                    Some(spotify_build_layout(
                        None,
                        art_radius,
                        text,
                        false,
                        controls_rect,
                        header,
                    ))
                } else {
                    None
                }
            }
        }
    }
}

/// Whether a Tile of `size` (in 1024×600 design pixels) and `style` can fit the Spotify variant's
/// required art (when not omitted for limited space), brand mark with clear space, track link,
/// full-metadata trigger and transport controls.
pub fn spotify_variant_fits(size: ScreenSize, style: &str) -> bool {
    spotify_now_playing_layout(size.w, size.h, NowPlayingStyle::parse(style)).is_some()
}

/// Tile-local now-playing geometry for a given `style` (`"split"`, `"poster"`, `"pads"`, `"text"`)
/// and source `variant` (`""` or `"spotify"`). Unknown variants fall back to the plain look.
pub fn now_playing_layout_for(w: u16, h: u16, style: &str, variant: &str) -> NowPlayingLayout {
    if variant != "spotify" {
        return now_playing_layout(w, h);
    }
    let style = NowPlayingStyle::parse(style);
    spotify_now_playing_layout(w, h, style).unwrap_or_else(|| NowPlayingLayout {
        art: None,
        art_radius: if w >= 400 && h >= 240 { 8 } else { 4 },
        text_x: 0,
        text_y: 0,
        text_w: 0,
        text_h: 0,
        controls: false,
        controls_rect: None,
        mark: None,
        mark_kind: None,
        link: None,
        metadata: None,
        parts: Vec::new(),
    })
}

/// Centered source crop for a cover; smaller images retain their native size.
pub fn cover_crop(source: ScreenSize, art: PixelRect) -> PixelRect {
    let (w, h) = (source.w.min(art.w), source.h.min(art.h));
    PixelRect {
        x: i32::from((source.w - w) / 2),
        y: i32::from((source.h - h) / 2),
        w,
        h,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarLayout {
    pub glyph: PixelRect,
    pub track: PixelRect,
    pub capture: Option<PixelRect>,
    pub mute: Option<PixelRect>,
}

pub fn bar_layout(w: u16, h: u16, muted_declared: bool) -> BarLayout {
    let glyph = PixelRect {
        x: 20,
        y: 20,
        w: 32,
        h: 32,
    };
    let track = PixelRect {
        x: 20,
        y: i32::from(h) - 48,
        w: w.saturating_sub(40),
        h: 28,
    };
    let zones = w >= 72 && h >= 72;
    let top = (track.y - 24).max(20);
    let bottom = (track.y + 52).min(i32::from(h) - 20);
    BarLayout {
        glyph,
        track,
        capture: zones.then_some(PixelRect {
            x: 20,
            y: top,
            w: track.w,
            h: (bottom - top).max(0) as u16,
        }),
        mute: (zones && muted_declared).then_some(glyph),
    }
}

impl PixelRect {
    /// Half-open Device or Tile-local bounds.
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x
            && y >= self.y
            && i64::from(x) < i64::from(self.x) + i64::from(self.w)
            && i64::from(y) < i64::from(self.y) + i64::from(self.h)
    }

    /// Whether two half-open rectangles share at least one pixel.
    pub fn intersects(self, other: PixelRect) -> bool {
        self.w > 0
            && self.h > 0
            && other.w > 0
            && other.h > 0
            && i64::from(self.x) < i64::from(other.x) + i64::from(other.w)
            && i64::from(other.x) < i64::from(self.x) + i64::from(self.w)
            && i64::from(self.y) < i64::from(other.y) + i64::from(other.h)
            && i64::from(other.y) < i64::from(self.y) + i64::from(self.h)
    }

    /// Expands the rectangle outward by `margin` pixels on all four sides.
    pub fn expanded(self, margin: u16) -> PixelRect {
        let m = i32::from(margin);
        PixelRect {
            x: self.x - m,
            y: self.y - m,
            w: self.w.saturating_add(margin.saturating_mul(2)),
            h: self.h.saturating_add(margin.saturating_mul(2)),
        }
    }
}

impl NowPlayingLayout {
    /// Idle or unknown playback state has no actionable part.
    pub fn part_at(&self, x: i32, y: i32, state: u8) -> Option<&'static str> {
        if !matches!(state, 1 | 2) {
            return None;
        }
        self.parts
            .iter()
            .find(|(_, r)| r.contains(x, y))
            .map(|(part, _)| *part)
    }
}

impl BarLayout {
    pub fn zone_at(&self, x: i32, y: i32, fresh: bool, input: bool) -> Option<&'static str> {
        if !fresh {
            return None;
        }
        if self.mute.is_some_and(|r| r.contains(x, y)) {
            return Some("mute");
        }
        (input && self.capture.is_some_and(|r| r.contains(x, y))).then_some("value")
    }
}
