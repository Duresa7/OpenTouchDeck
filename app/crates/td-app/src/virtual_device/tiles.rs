//! Turns the engine's view into the deck window's Tiles, title and pager.
use super::label;
use crate::{DeckTile, VirtualWindow};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel};
use td_virtual::{ModifierLook, TileIcon, TileView, View};

pub(super) fn render(ui: &VirtualWindow, view: &View) {
    ui.set_screen_w(f32::from(view.screen.w));
    ui.set_screen_h(f32::from(view.screen.h));
    ui.set_page_title(view.page.title.as_str().into());
    ui.set_page_index(view.page.index as i32);
    ui.set_page_count(view.page.count as i32);
    ui.set_strips(!view.page.full_screen);
    let rows: Vec<DeckTile> = view
        .tiles
        .iter()
        .map(|tile| deck_tile(view, tile))
        .collect();
    // Rows change in place while the count stays, so a press animates its fill.
    let model = ui.get_tiles();
    match model.as_any().downcast_ref::<VecModel<DeckTile>>() {
        Some(model) if model.row_count() == rows.len() => {
            for (index, row) in rows.into_iter().enumerate() {
                model.set_row_data(index, row);
            }
        }
        _ => ui.set_tiles(ModelRc::new(VecModel::from(rows))),
    }
}

fn deck_tile(view: &View, tile: &TileView) -> DeckTile {
    let (screen_w, screen_h) = (f32::from(view.screen.w), f32::from(view.screen.h));
    // The Firmware decides in the board's pixels; the deck draws them scaled by this factor.
    let factor = f32::from(view.screen.w.min(view.screen.h)) / 600.0;
    let design = |px: u16| (f32::from(px) / factor).floor() as i32;
    let (tile_w, tile_h) = (design(tile.rect.w), design(tile.rect.h));
    let symbol = match tile.icon {
        TileIcon::Symbol(symbol) => symbol.glyphs(),
        _ => "",
    };
    let image = match &tile.icon {
        TileIcon::File {
            tdi1: Some(bytes), ..
        } => icon_image(bytes),
        _ => None,
    };
    // A missing or unreadable file icon draws as the Firmware draws it: the label alone.
    let has_icon = image.is_some() || !symbol.is_empty() || tile.asset.is_some();
    let fitted = if has_icon {
        label::caption(&tile.label, tile_w)
    } else {
        label::fit_label(&tile.label, tile_w, tile_h)
    };
    let line_height = fitted.size.line_height();
    let text_block = if fitted.cut {
        tile_h
    } else {
        fitted.lines.len() as i32 * line_height
    };
    let lines: Vec<SharedString> = fitted.lines.iter().map(SharedString::from).collect();
    DeckTile {
        left: tile.rect.x as f32 / screen_w,
        top: tile.rect.y as f32 / screen_h,
        width: f32::from(tile.rect.w) / screen_w,
        height: f32::from(tile.rect.h) / screen_h,
        name: tile.name.as_str().into(),
        label: tile.label.as_str().into(),
        gif: tile.gif,
        live: super::live::render(tile, view.screen),
        lines: ModelRc::new(VecModel::from(lines)),
        text_size: fitted.size.px() as f32,
        line_height: line_height as f32,
        base_line: fitted.size.base_line() as f32,
        text_block: text_block as f32,
        symbol: symbol.into(),
        has_image: image.is_some(),
        image: image.unwrap_or_default(),
        pressed: tile.pressed,
        modifier: match tile.modifier {
            ModifierLook::Off => 0,
            ModifierLook::OneShot => 1,
            ModifierLook::Locked => 2,
        },
    }
}

/// A TDI1 icon at its own 64 by 64 pixels; the window scales it smoothly to the Tile.
fn icon_image(tdi1: &[u8]) -> Option<Image> {
    let rgba = td_host::deck_assets::decode_tdi1(tdi1).ok()?;
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        rgba.as_raw(),
        rgba.width(),
        rgba.height(),
    );
    Some(Image::from_rgba8(buffer))
}

/// The label size a Tile shows, for tests.
#[cfg(test)]
pub(super) fn text_size(tile: &DeckTile) -> Option<label::TextSize> {
    use label::TextSize;
    [TextSize::Legend, TextSize::Label, TextSize::Sub]
        .into_iter()
        .find(|size| size.px() as f32 == tile.text_size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_backend_testing::ElementHandle;
    use label::TextSize;
    use slint::ComponentHandle;
    use std::sync::Arc;
    use td_core::{
        ModState,
        live::{PixelRect, ScreenSize},
    };
    use td_virtual::{IdleView, Overlay, PageView, Symbol};

    const SCREEN: ScreenSize = ScreenSize { w: 1920, h: 1080 };

    fn tile(label: &str, icon: TileIcon) -> TileView {
        TileView {
            rect: PixelRect {
                x: 52,
                y: 142,
                w: 430,
                h: 256,
            },
            label: label.into(),
            render: None,
            live: Vec::new(),
            asset: None,
            gif: false,
            name: label.into(),
            icon,
            pressed: false,
            modifier: ModifierLook::Off,
        }
    }

    fn view(tiles: Vec<TileView>) -> View {
        View {
            screen: SCREEN,
            page: PageView {
                index: 1,
                count: 3,
                title: "Media".into(),
                full_screen: false,
            },
            tiles,
            modifiers: [ModState::Off; 4],
            overlay: Overlay {
                idle: IdleView::Active,
                dim_percent: 0,
            },
        }
    }

    fn shown(tiles: Vec<TileView>) -> (VirtualWindow, Vec<DeckTile>) {
        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        render(&ui, &view(tiles));
        let rows = ui.get_tiles().iter().collect();
        (ui, rows)
    }

    /// A TDI1 icon: opaque red over the left half, transparent over the right.
    fn tdi1() -> Arc<[u8]> {
        let mut bytes = b"TDI1".to_vec();
        bytes.extend_from_slice(&[64, 0, 64, 0, 1, 0, 0, 0]);
        bytes.extend(std::iter::repeat_n([0x00, 0xF8], 64 * 64).flatten());
        bytes.extend((0..64 * 64).map(|pixel| if pixel % 64 < 32 { 255 } else { 0 }));
        bytes.into()
    }

    fn file(tdi1: Option<Arc<[u8]>>) -> TileIcon {
        TileIcon::File {
            id: "0123456789abcdef".into(),
            tdi1,
        }
    }

    #[test]
    fn a_tdi1_icon_shows_over_its_caption() {
        let (_ui, rows) = shown(vec![tile("Photos", file(Some(tdi1())))]);
        let row = &rows[0];
        assert!(row.has_image);
        let size = row.image.size();
        assert_eq!((size.width, size.height), (64, 64));
        let pixels = row.image.to_rgba8().unwrap();
        assert_eq!(pixels.as_slice()[0], Rgba8Pixel::new(255, 0, 0, 255));
        assert_eq!(pixels.as_slice()[40].a, 0);
        assert_eq!(text_size(row), Some(TextSize::Label));
        assert_eq!(row.symbol, "");
    }

    #[test]
    fn a_missing_or_unreadable_asset_draws_the_label_alone_as_the_firmware_does() {
        let broken: Arc<[u8]> = Arc::from(&b"TDI1"[..]);
        let (_ui, rows) = shown(vec![
            tile("Photos", file(None)),
            tile("Photos", file(Some(broken))),
            tile("Photos", TileIcon::None),
        ]);
        for row in &rows[..2] {
            assert!(!row.has_image);
            assert_eq!(row.symbol, "");
            assert_eq!(text_size(row), text_size(&rows[2]));
            assert_eq!(row.lines.row_data(0).unwrap(), "Photos");
        }
        assert_eq!(text_size(&rows[2]), Some(TextSize::Legend));
    }

    #[test]
    fn a_symbol_icon_draws_its_lvgl_glyphs_and_the_page_strips_follow_the_view() {
        let (ui, rows) = shown(vec![tile(
            "Play/Pause",
            TileIcon::Symbol(Symbol::PlayPause),
        )]);
        assert_eq!(rows[0].symbol, "\u{F04B}\u{F04C}");
        assert_eq!(text_size(&rows[0]), Some(TextSize::Label));
        assert_eq!(ui.get_page_title(), "Media");
        assert_eq!((ui.get_page_index(), ui.get_page_count()), (1, 3));
        assert!(ui.get_strips());
        ui.show().unwrap();
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "Play/Pause")
                .next()
                .is_some()
        );
    }

    #[test]
    fn a_press_updates_the_row_in_place() {
        let (ui, _) = shown(vec![tile("F1", TileIcon::None)]);
        let before = ui.get_tiles();
        let mut pressed = tile("F1", TileIcon::None);
        pressed.pressed = true;
        pressed.modifier = ModifierLook::Locked;
        render(&ui, &view(vec![pressed]));
        let after = ui.get_tiles();
        assert_eq!(before, after, "the same model keeps the Tile's element");
        let row = after.row_data(0).unwrap();
        assert!(row.pressed);
        assert_eq!(row.modifier, 2);
    }
}
