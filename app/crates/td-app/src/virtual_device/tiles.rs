//! Turns the engine's view into the deck window's Tiles, title and pager.
use super::label;
use crate::{DeckTile, VirtualWindow};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use td_virtual::{ModifierLook, TileIcon, TileView, View};

pub(super) fn render(ui: &VirtualWindow, view: &View) {
    if ui.get_page_count() == 0 {
        let weak = ui.as_weak();
        ui.on_page_slide_finished(move || {
            if let Some(ui) = weak.upgrade() {
                let rows = ui.get_tiles();
                if let Some(model) = rows.as_any().downcast_ref::<VecModel<DeckTile>>() {
                    while let Some(last) = model.row_count().checked_sub(1) {
                        if !model.row_data(last).is_some_and(|row| row.departing) {
                            break;
                        }
                        model.remove(last);
                    }
                }
            }
        });
    }
    ui.set_screen_w(f32::from(view.screen.w));
    ui.set_screen_h(f32::from(view.screen.h));
    ui.set_page_title(view.page.title.as_str().into());
    let page = view.page.index as i32;
    let layout_generation = view.page.layout_generation as i32;
    let layout_changed = ui.get_layout_generation() != layout_generation;
    let page_changed = ui.get_page_index() != page;
    ui.set_strips(!view.page.full_screen);
    let mut rows: Vec<DeckTile> = view
        .tiles
        .iter()
        .map(|tile| deck_tile(view, tile))
        .collect();
    let model = ui.get_tiles();
    if layout_changed {
        ui.set_layout_generation(layout_generation);
        ui.invoke_snap_page(page);
    } else if page_changed {
        // Keep the old page's last frame while it leaves, including any decoded images.
        // The new page comes first so the image loader's row indices still line up.
        let images = ui.get_tile_images();
        rows.extend(
            model
                .iter()
                .take_while(|tile| !tile.departing)
                .enumerate()
                .map(|(index, mut tile)| {
                    tile.departing = true;
                    tile.pressed = false;
                    tile.image = images.row_data(index).unwrap_or_default();
                    tile
                }),
        );
    } else {
        rows.extend(model.iter().filter(|tile| tile.departing));
    }
    match model.as_any().downcast_ref::<VecModel<DeckTile>>() {
        Some(model) => update_rows(model, rows, page_changed || layout_changed),
        None => ui.set_tiles(ModelRc::new(VecModel::from(rows))),
    }
    ui.set_page_index(page);
    ui.set_page_count(view.page.count as i32);
    ui.set_page_bounce(view.page.bounce);
}

/// Writes `rows` over the model in place. The repeater then keeps each Tile's element and
/// changes only its properties, so a press animates its fill and a Page change builds no new
/// elements for the rows it already has. Rows that don't change aren't touched at all.
///
/// When `new_tiles` (the Page or Layout changed), an element still drawn pressed is built
/// again instead: written in place, a different Tile would slide in fading out of the press.
fn update_rows(model: &VecModel<DeckTile>, rows: Vec<DeckTile>, new_tiles: bool) {
    let count = rows.len();
    let mut added = Vec::new();
    for (index, mut row) in rows.into_iter().enumerate() {
        let Some(old) = model.row_data(index) else {
            added.push(row);
            continue;
        };
        // Equal lines keep their model, so the label's Text elements stay too.
        if old.lines.iter().eq(row.lines.iter()) {
            row.lines = old.lines.clone();
        }
        if rebuilds(&old, &row, new_tiles) {
            model.remove(index);
            model.insert(index, row);
        } else if old != row {
            model.set_row_data(index, row);
        }
    }
    model.extend(added);
    while let Some(last) = model
        .row_count()
        .checked_sub(1)
        .filter(|last| *last >= count)
    {
        model.remove(last);
    }
}

/// Whether `row` replaces `old` with a new element rather than writing over it.
fn rebuilds(old: &DeckTile, row: &DeckTile, new_tiles: bool) -> bool {
    new_tiles && old.pressed && !row.pressed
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
    // Keep the legend ready while the async image loader resolves an icon.
    let fitted = label::fit_label(&tile.label, tile_w, tile_h);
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
        caption: label::caption(&tile.label, tile_w).into(),
        gif: tile.gif,
        live: super::live::render(tile, view.screen),
        lines: ModelRc::new(VecModel::from(lines)),
        text_size: fitted.size.px() as f32,
        line_height: line_height as f32,
        base_line: fitted.size.base_line() as f32,
        text_block: text_block as f32,
        symbol: symbol.into(),
        image: Default::default(),
        departing: false,
        pressed: tile.pressed,
        dimmed: !view.online && tile.dim_when_offline,
        modifier: match tile.modifier {
            ModifierLook::Off => 0,
            ModifierLook::OneShot => 1,
            ModifierLook::Locked => 2,
        },
    }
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
    use i_slint_backend_testing::{ElementHandle, mock_elapsed_time};
    use label::TextSize;
    use slint::{
        Image, LogicalPosition, LogicalSize, Rgba8Pixel, SharedPixelBuffer,
        platform::{PointerEventButton, WindowEvent},
    };
    use std::time::Duration;
    use td_core::{
        ModState,
        layout::TileRender,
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
            unit: None,
            warn: None,
            style: None,
            variant: None,
            live: Vec::new(),
            asset: None,
            gif: false,
            name: label.into(),
            icon,
            pressed: false,
            modifier: ModifierLook::Off,
            dim_when_offline: false,
            widget: None,
        }
    }

    fn view(tiles: Vec<TileView>) -> View {
        View {
            name: "Desk".into(),
            screen: SCREEN,
            online: true,
            page: PageView {
                index: 1,
                count: 3,
                layout_generation: 0,
                title: "Media".into(),
                full_screen: false,
                bounce: 0,
            },
            controls: 0,
            tiles,
            modifiers: [ModState::Off; 4],
            overlay: Overlay {
                idle: IdleView::Active,
                dim_percent: 0,
                clock: Default::default(),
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

    fn file() -> TileIcon {
        TileIcon::File {
            id: "0123456789abcdef".into(),
        }
    }

    #[test]
    fn a_decoded_file_icon_shows_over_its_caption() {
        let (ui, rows) = shown(vec![tile("Photos", file())]);
        let image = Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::new(64, 64));
        ui.set_tile_images(ModelRc::new(VecModel::from(vec![image])));
        ui.show().unwrap();
        assert_eq!(rows[0].caption, "Photos");
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "DeckTileView::file-icon").count(),
            1
        );
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "DeckTileView::caption").count(),
            1
        );
    }

    #[test]
    fn a_missing_or_unreadable_asset_draws_the_label_alone_as_the_firmware_does() {
        let mut unreadable = tile("Photos", file());
        unreadable.asset = Some("file:0123456789abcdef".into());
        let (ui, rows) = shown(vec![
            tile("Photos", file()),
            unreadable,
            tile("Photos", TileIcon::None),
        ]);
        ui.show().unwrap();
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "DeckTileView::file-icon").count(),
            0
        );
        assert_eq!(
            ElementHandle::find_by_element_id(&ui, "DeckTileView::caption").count(),
            0
        );
        for row in &rows[..2] {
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
        assert_eq!(rows[0].caption, "Play/Pause");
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

    #[test]
    fn a_tap_that_changes_page_rebuilds_the_pressed_row_instead_of_fading_it() {
        let (_, rows) = shown(vec![tile("Next", TileIcon::None)]);
        let mut held = rows[0].clone();
        held.pressed = true;
        let released = rows[0].clone();
        // The release and the Page jump usually arrive as one view, because the deck reads the
        // latest view from a watch channel: a new Tile, not pressed.
        assert!(rebuilds(&held, &released, true));
        // A release on the same Page keeps the element, so its fill animates back.
        assert!(!rebuilds(&held, &released, false));
        assert!(!rebuilds(&released, &released, true));
        assert!(!rebuilds(&released, &held, true));
    }

    #[test]
    fn a_page_change_updates_the_tile_rows_in_place() {
        let (ui, _) = shown(vec![tile("F1", TileIcon::None), tile("F2", TileIcon::None)]);
        let before = ui.get_tiles();
        let mut next = view(vec![tile("Prev", TileIcon::None)]);
        next.page.index = 2;
        render(&ui, &next);
        let after = ui.get_tiles();
        assert_eq!(before, after, "the same model keeps the Tile elements");
        let rows: Vec<_> = after.iter().map(|row| (row.label, row.departing)).collect();
        assert_eq!(
            rows,
            [
                ("Prev".into(), false),
                ("F1".into(), true),
                ("F2".into(), true)
            ]
        );

        // A new Layout drops the departing rows, still in the same model.
        next.page.index = 0;
        next.page.layout_generation += 1;
        render(&ui, &next);
        assert_eq!(ui.get_tiles(), before);
        assert_eq!(before.row_count(), 1);
        assert!(!before.row_data(0).unwrap().departing);
    }

    #[test]
    fn an_unchanged_tile_keeps_its_label_lines() {
        let (ui, rows) = shown(vec![tile("F1", TileIcon::None), tile("F2", TileIcon::None)]);
        let mut pressed = view(vec![tile("F1", TileIcon::None), tile("F3", TileIcon::None)]);
        pressed.tiles[0].pressed = true;
        render(&ui, &pressed);
        let after = ui.get_tiles();
        // Equal lines keep their model, so the label's Text elements stay.
        assert_eq!(after.row_data(0).unwrap().lines, rows[0].lines);
        assert_ne!(after.row_data(1).unwrap().lines, rows[1].lines);
        assert_eq!(after.row_data(1).unwrap().lines.row_data(0).unwrap(), "F3");
    }

    #[test]
    fn page_strip_slides_by_the_page_distance_and_prunes_departures_at_260_ms() {
        let (ui, _) = shown(vec![tile("Old page", TileIcon::None)]);
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        mock_elapsed_time(Duration::ZERO);

        let strip = ElementHandle::find_by_element_id(&ui, "DeckPageStrip::strip")
            .next()
            .unwrap();
        let width = strip.size().width;
        assert!(width > 0.0);
        assert_eq!(strip.absolute_position().x, 0.0);
        for (index, distance) in [(4, 3.0), (1, -3.0)] {
            let mut next = view(vec![tile("New page", TileIcon::None)]);
            next.page.index = index;
            next.page.count = 5;
            render(&ui, &next);
            mock_elapsed_time(Duration::ZERO);
            assert_eq!(ui.get_tiles().row_count(), 2);
            assert!(ui.get_tiles().row_data(1).unwrap().departing);
            assert_eq!(strip.absolute_position().x, distance * width);

            mock_elapsed_time(Duration::from_millis(130));
            let fraction = strip.absolute_position().x / (distance * width);
            assert!(
                (0.30..0.33).contains(&fraction),
                "halfway offset {fraction}"
            );

            mock_elapsed_time(Duration::from_millis(130));
            assert_eq!(strip.absolute_position().x, 0.0);
            assert_eq!(ui.get_tiles().row_count(), 1);
        }
    }

    #[test]
    fn with_reduce_motion_a_page_change_shows_the_new_page_at_once() {
        let (ui, _) = shown(vec![tile("Old page", TileIcon::None)]);
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        ui.set_reduce_motion(true);
        mock_elapsed_time(Duration::ZERO);
        let strip = ElementHandle::find_by_element_id(&ui, "DeckPageStrip::strip")
            .next()
            .unwrap();

        let mut next = view(vec![tile("New page", TileIcon::None)]);
        next.page.index = 4;
        next.page.count = 5;
        render(&ui, &next);
        mock_elapsed_time(Duration::ZERO);
        assert_eq!(strip.absolute_position().x, 0.0, "no slide");
        assert_eq!(
            ui.get_tiles().row_count(),
            1,
            "the old Page is gone at once"
        );

        // An edge swipe doesn't bounce the strip either.
        next.page.bounce = 1;
        render(&ui, &next);
        mock_elapsed_time(Duration::from_millis(50));
        assert_eq!(strip.absolute_position().x, 0.0, "no bounce");
    }

    #[test]
    fn a_new_layout_snaps_to_page_zero_and_drops_departing_tiles() {
        let (ui, _) = shown(vec![tile("First layout", TileIcon::None)]);
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        mock_elapsed_time(Duration::ZERO);
        let strip = ElementHandle::find_by_element_id(&ui, "DeckPageStrip::strip")
            .next()
            .unwrap();

        let mut next = view(vec![tile("Third page", TileIcon::None)]);
        next.page.index = 2;
        render(&ui, &next);
        mock_elapsed_time(Duration::ZERO);
        assert_ne!(strip.absolute_position().x, 0.0);
        assert!(ui.get_tiles().row_data(1).unwrap().departing);

        next.page.index = 0;
        next.page.layout_generation += 1;
        next.tiles[0].label = "New layout".into();
        render(&ui, &next);
        mock_elapsed_time(Duration::ZERO);
        assert_eq!(ui.get_page_index(), 0);
        let tiles = ui.get_tiles();
        assert_eq!(tiles.row_count(), 1);
        let tile = tiles.row_data(0).unwrap();
        assert_eq!(tile.label, "New layout");
        assert!(!tile.departing);
        assert_eq!(strip.absolute_position().x, 0.0);
        mock_elapsed_time(Duration::from_millis(130));
        assert_eq!(strip.absolute_position().x, 0.0);
    }

    #[test]
    fn a_second_jump_rebases_the_moving_strip_and_a_press_settles_it() {
        let (ui, _) = shown(vec![tile("First page", TileIcon::None)]);
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        mock_elapsed_time(Duration::ZERO);
        let strip = ElementHandle::find_by_element_id(&ui, "DeckPageStrip::strip")
            .next()
            .unwrap();
        let mut next = view(vec![tile("Fourth page", TileIcon::None)]);
        next.page.index = 3;
        next.page.count = 4;
        render(&ui, &next);
        mock_elapsed_time(Duration::ZERO);
        mock_elapsed_time(Duration::from_millis(65));
        let before = strip.absolute_position().x;

        next.page.index = 2;
        next.tiles[0].label = "Third page".into();
        render(&ui, &next);
        mock_elapsed_time(Duration::ZERO);
        assert!((strip.absolute_position().x - (before - strip.size().width)).abs() < 1.0);

        ui.window().dispatch_event(WindowEvent::PointerPressed {
            position: LogicalPosition::new(20.0, 20.0),
            button: PointerEventButton::Left,
        });
        mock_elapsed_time(Duration::ZERO);
        assert_eq!(strip.absolute_position().x, 0.0);
        assert_eq!(ui.get_tiles().row_count(), 1);
    }

    #[test]
    fn an_edge_bounce_keeps_the_current_page_index() {
        let (ui, _) = shown(vec![tile("First page", TileIcon::None)]);
        ui.show().unwrap();
        mock_elapsed_time(Duration::ZERO);
        let mut first = view(vec![tile("First page", TileIcon::None)]);
        render(&ui, &first);
        first.page.bounce = 1;
        render(&ui, &first);
        mock_elapsed_time(Duration::ZERO);
        mock_elapsed_time(Duration::from_millis(110));
        assert_eq!(ui.get_page_index(), first.page.index as i32);
        mock_elapsed_time(Duration::from_millis(150));
        assert_eq!(ui.get_page_index(), first.page.index as i32);
    }

    #[test]
    fn only_offline_app_and_widget_rows_are_dimmed() {
        let mut launch = tile("Launch", TileIcon::None);
        launch.dim_when_offline = true;
        let mut view = view(vec![launch, tile("Next Page", TileIcon::None)]);
        assert!(!deck_tile(&view, &view.tiles[0]).dimmed);
        view.online = false;
        assert!(deck_tile(&view, &view.tiles[0]).dimmed);
        assert!(!deck_tile(&view, &view.tiles[1]).dimmed);
    }

    #[test]
    fn a_missing_graph_value_shows_the_headline_above_the_label_and_status() {
        let mut graph = tile("Long graph label", TileIcon::None);
        graph.render = Some(TileRender::Graph);
        let (ui, rows) = shown(vec![graph]);
        assert_eq!(rows[0].live.headline, "--");
        assert_eq!(rows[0].live.status, "No data");
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        mock_elapsed_time(Duration::ZERO);

        let find = |id| {
            ElementHandle::find_by_element_id(&ui, id)
                .next()
                .unwrap_or_else(|| panic!("missing {id}"))
        };
        let headline = find("GraphTile::headline");
        let label = find("GraphTile::graph-label");
        let status = find("GraphTile::status-label");
        assert!(label.size().width > 0.0);
        assert!(
            label.absolute_position().y >= headline.absolute_position().y + headline.size().height
        );
        assert!(status.absolute_position().x >= label.absolute_position().x + label.size().width);
    }

    #[test]
    fn a_plain_widget_tile_draws_its_value_and_reads_stale_with_a_word() {
        let mut widget = tile("CPU", TileIcon::None);
        widget.widget = Some(td_virtual::WidgetValue {
            value: "62%".into(),
            caption: "Load".into(),
            bar: 0.62,
            stale: false,
        });
        let (ui, rows) = shown(vec![widget.clone()]);
        assert_eq!(rows[0].live.kind, crate::DeckLiveKind::Widget);
        assert_eq!(rows[0].live.headline, "62%");
        assert_eq!(rows[0].live.caption, "Load");
        assert_eq!(rows[0].live.widget_bar, 0.62);
        assert!(!rows[0].live.stale);
        ui.show().unwrap();
        ui.window().set_size(LogicalSize::new(800.0, 450.0));
        mock_elapsed_time(Duration::ZERO);
        let find = |ui: &VirtualWindow, id: &str| ElementHandle::find_by_element_id(ui, id).next();
        let value = find(&ui, "WidgetTile::widget-value").expect("the value draws");
        let caption = find(&ui, "WidgetTile::widget-caption").expect("the caption draws");
        assert!(value.size().width > 0.0 && caption.size().width > 0.0);
        assert!(caption.absolute_position().y >= value.absolute_position().y + value.size().height);
        assert!(find(&ui, "WidgetTile::widget-status").is_none());
        // The Tile is still one button named for its label, and the value doesn't leak into it.
        let button = ElementHandle::find_by_accessible_label(&ui, "CPU")
            .next()
            .expect("the Tile stays one button");
        assert_eq!(button.accessible_label().unwrap(), "CPU");

        widget.widget.as_mut().unwrap().stale = true;
        render(&ui, &view(vec![widget]));
        mock_elapsed_time(Duration::from_millis(16));
        let row = ui.get_tiles().row_data(0).unwrap();
        assert!(row.live.stale);
        assert_eq!(row.live.status, "Stale");
        let status = find(&ui, "WidgetTile::widget-status").expect("stale shows a word");
        assert!(status.size().width > 0.0);
        assert!(find(&ui, "WidgetTile::widget-value").is_some());
    }

    #[test]
    fn a_plain_widget_tile_without_a_value_shows_dashes_and_its_label() {
        let mut widget = tile("CPU", TileIcon::None);
        widget.widget = Some(td_virtual::WidgetValue::default());
        let (_ui, rows) = shown(vec![widget]);
        assert_eq!(rows[0].live.kind, crate::DeckLiveKind::Widget);
        assert_eq!(rows[0].live.headline, "");
        assert_eq!(rows[0].live.caption, "");
        assert_eq!(rows[0].live.widget_bar, -1.0);
    }
}
