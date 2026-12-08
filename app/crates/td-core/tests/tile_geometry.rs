use serde::Deserialize;
use td_core::Layout;
use td_core::live::{PixelRect, ScreenSize, art_size, cell_rect, tile_rect};

#[derive(Deserialize)]
struct Size {
    w: u16,
    h: u16,
}

#[derive(Deserialize)]
struct Grid {
    rows: u8,
    cols: u8,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Span {
    row: u8,
    col: u8,
    row_span: u8,
    col_span: u8,
}

#[derive(Deserialize)]
struct Rect {
    x: i32,
    y: i32,
    w: u16,
    h: u16,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    screen: Size,
    full_screen: bool,
    grid: Grid,
    tile: Span,
    rect: Rect,
}

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[test]
fn cell_rects_match_the_firmware_vectors() {
    let vectors: Vectors = serde_json::from_str(include_str!(
        "../../../../schema/live/tile-geometry-vectors.json"
    ))
    .unwrap();
    for c in vectors.cases {
        let got = cell_rect(
            ScreenSize {
                w: c.screen.w,
                h: c.screen.h,
            },
            c.full_screen,
            [c.grid.rows, c.grid.cols],
            [c.tile.row, c.tile.col, c.tile.row_span, c.tile.col_span],
        );
        let want = (c.rect.w > 0).then_some(PixelRect {
            x: c.rect.x,
            y: c.rect.y,
            w: c.rect.w,
            h: c.rect.h,
        });
        assert_eq!(got, want, "{}", c.name);
    }
}

#[test]
fn hostile_grids_and_screens_have_no_rect() {
    let screen = ScreenSize { w: 1024, h: 600 };
    assert_eq!(cell_rect(screen, false, [1, 1], [0, 0, 255, 255]), None);
    assert_eq!(cell_rect(screen, false, [255, 255], [0, 0, 1, 1]), None);
    assert_eq!(cell_rect(screen, false, [0, 1], [0, 0, 1, 1]), None);
    assert_eq!(cell_rect(screen, false, [2, 2], [1, 1, 0, 1]), None);
    assert_eq!(
        cell_rect(ScreenSize { w: 0, h: 600 }, false, [1, 1], [0, 0, 1, 1]),
        None
    );
    assert!(
        cell_rect(
            ScreenSize { w: u16::MAX, h: 3 },
            false,
            [8, 8],
            [7, 7, 1, 1]
        )
        .is_some()
    );
    assert!(
        cell_rect(
            ScreenSize {
                w: u16::MAX,
                h: u16::MAX
            },
            true,
            [8, 8],
            [0, 0, 8, 8]
        )
        .is_some()
    );
}

#[test]
fn a_layout_tile_takes_its_page_grid_and_span() {
    let layout = Layout::parse(include_bytes!("../../../../schema/examples/graph.json")).unwrap();
    let td_core::layout::Page::Grid {
        id,
        rows,
        cols,
        tiles,
        ..
    } = &layout.pages[0]
    else {
        panic!("graph example starts with a grid Page");
    };
    let tile = &tiles[0];
    let screen = ScreenSize { w: 1024, h: 600 };
    assert_eq!(
        tile_rect(&layout, id, &tile.id, screen),
        cell_rect(
            screen,
            layout.full_screen,
            [*rows, *cols],
            [tile.row, tile.col, tile.row_span, tile.col_span]
        )
    );
    assert!(tile_rect(&layout, id, &tile.id, screen).is_some());
    assert_eq!(tile_rect(&layout, id, "missing", screen), None);
    assert_eq!(tile_rect(&layout, "missing", &tile.id, screen), None);
}

#[test]
fn art_sizes_match_the_shared_now_playing_vectors() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../schema/live/now-playing-vectors.json"
    ))
    .unwrap();
    for c in vectors["cases"].as_array().unwrap() {
        let w = u16::try_from(c["w"].as_u64().unwrap()).unwrap();
        let h = u16::try_from(c["h"].as_u64().unwrap()).unwrap();
        let want = c["art"]["size"].as_u64().map(|s| u16::try_from(s).unwrap());
        assert_eq!(art_size(w, h), want, "{}", c["name"]);
    }
    assert_eq!(art_size(u16::MAX, u16::MAX), Some(256));
    assert_eq!(art_size(0, 0), None);
}

#[test]
fn live_layouts_match_shared_vectors() {
    use serde_json::{Value, json};
    use td_core::live::{bar_layout, now_playing_layout};
    let rect = |r: PixelRect| json!({"x":r.x,"y":r.y,"w":r.w,"h":r.h});
    let players: Value = serde_json::from_str(include_str!(
        "../../../../schema/live/now-playing-vectors.json"
    ))
    .unwrap();
    for c in players["cases"].as_array().unwrap() {
        let l = now_playing_layout(
            c["w"].as_u64().unwrap() as u16,
            c["h"].as_u64().unwrap() as u16,
        );
        assert_eq!(
            l.art
                .map(|r| json!({"x":r.x,"y":r.y,"size":r.w}))
                .unwrap_or(Value::Null),
            c["art"]
        );
        assert_eq!(json!({"x":l.text_x,"w":l.text_w}), c["text"]);
        assert_eq!(l.controls, c["controls"].as_bool().unwrap());
        let parts: Vec<_> = l
            .parts
            .iter()
            .map(|(name, r)| {
                let mut v = rect(*r);
                v["part"] = json!(name);
                v
            })
            .collect();
        assert_eq!(json!(parts), c["parts"]);
        for hit in c["hits"].as_array().unwrap() {
            assert_eq!(
                json!(l.part_at(
                    hit["x"].as_i64().unwrap() as i32,
                    hit["y"].as_i64().unwrap() as i32,
                    hit["state"].as_u64().unwrap() as u8
                )),
                hit["part"]
            );
        }
    }
    let bars: Value =
        serde_json::from_str(include_str!("../../../../schema/live/bar-vectors.json")).unwrap();
    for c in bars["cases"].as_array().unwrap() {
        let l = bar_layout(
            c["w"].as_u64().unwrap() as u16,
            c["h"].as_u64().unwrap() as u16,
            c["muted_declared"].as_bool().unwrap(),
        );
        assert_eq!(rect(l.track), c["track"]);
        assert_eq!(l.capture.map(rect).unwrap_or(Value::Null), c["capture"]);
        assert_eq!(l.mute.map(rect).unwrap_or(Value::Null), c["mute"]);
        for hit in c["hits"].as_array().unwrap() {
            assert_eq!(
                json!(l.zone_at(
                    hit["x"].as_i64().unwrap() as i32,
                    hit["y"].as_i64().unwrap() as i32,
                    hit["fresh"].as_bool().unwrap(),
                    hit["input"].as_bool().unwrap()
                )),
                hit["zone"]
            );
        }
    }
}

#[test]
fn inverse_preserves_rounded_edges_and_following_gaps() {
    use td_core::live::cell_at;
    for screen in [
        ScreenSize { w: 1024, h: 600 },
        ScreenSize { w: 600, h: 1024 },
    ] {
        for full in [false, true] {
            for rows in 1..=8 {
                for cols in 1..=8 {
                    for row in 0..rows {
                        for col in 0..cols {
                            let r =
                                cell_rect(screen, full, [rows, cols], [row, col, 1, 1]).unwrap();
                            for (x, y) in [
                                (f64::from(r.x), f64::from(r.y)),
                                (
                                    f64::from(r.x) + f64::from(r.w) + 15.9,
                                    f64::from(r.y) + f64::from(r.h) + 15.9,
                                ),
                            ] {
                                assert_eq!(
                                    cell_at(screen, full, [rows, cols], x, y),
                                    Some([i32::from(row), i32::from(col)])
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn outside_points_orientation_and_cover_crops() {
    use td_core::live::{cell_at, cover_crop};
    let screen = ScreenSize { w: 1024, h: 600 };
    assert_eq!(
        screen.oriented(td_core::layout::Orientation::Portrait),
        ScreenSize { w: 600, h: 1024 }
    );
    assert_eq!(cell_at(screen, false, [3, 4], 27.0, 75.0), Some([-1, -1]));
    assert_eq!(cell_at(screen, false, [3, 4], 1012.0, 76.0), Some([0, 4]));
    assert_eq!(cell_at(screen, false, [0, 4], 0.0, 0.0), None);
    assert_eq!(cell_at(screen, false, [3, 4], f64::NAN, 0.0), None);
    let art = PixelRect {
        x: 20,
        y: 20,
        w: 100,
        h: 100,
    };
    assert_eq!(
        cover_crop(screen, art),
        PixelRect {
            x: 462,
            y: 250,
            w: 100,
            h: 100
        }
    );
    assert_eq!(
        cover_crop(ScreenSize { w: 50, h: 60 }, art),
        PixelRect {
            x: 0,
            y: 0,
            w: 50,
            h: 60
        }
    );
    assert!(td_core::live::bar_layout(71, 200, true).capture.is_none());
}

#[test]
fn spotify_layouts_keep_controls_off_art_preserve_aspect_and_open_from_cover_and_title() {
    use td_core::live::{SpotifyMarkKind, now_playing_layout_for, spotify_variant_fits};

    let within_tile = |r: PixelRect, w: u16, h: u16| {
        r.x >= 0
            && r.y >= 0
            && r.w > 0
            && r.h > 0
            && i64::from(r.x) + i64::from(r.w) <= i64::from(w)
            && i64::from(r.y) + i64::from(r.h) <= i64::from(h)
    };

    let styles = ["split", "poster", "pads", "text"];
    let sizes = [
        (476, 306), // 4x3 grid 2x2 (large)
        (476, 145), // 4x3 grid 2x1 (medium wide)
        (230, 306), // 4x3 grid 1x2 (medium narrow tall)
        (312, 226), // 3x2 grid 1x1 (medium)
        (640, 226), // 3x2 grid 2x1 (wide)
        (722, 145), // 4x3 grid 3x1 (very wide short)
        (968, 145), // 4x3 grid 4x1 (widest one-row)
        (968, 306), // 4x3 grid 4x2 (very large)
        (968, 226), // 4x4 grid 4x2 (short and wide)
        (722, 226), // 4x4 grid 3x2
        (476, 226), // 4x4 grid 2x2
        (968, 105), // 4x4 grid 4x1 (short one-row)
        (722, 105), // 4x4 grid 3x1
        (476, 105), // 4x4 grid 2x1
    ];

    for style in styles {
        let mut tested_any = false;
        for (w, h) in sizes {
            let size = ScreenSize { w, h };
            if !spotify_variant_fits(size, style) {
                continue;
            }
            tested_any = true;
            let layout = now_playing_layout_for(w, h, style, "spotify");
            let large = w >= 400 && h >= 240;

            // Art aspect ratio, radius, and omission rules.
            if style != "text" || (w >= 380 && h >= 220) {
                let art = layout
                    .art
                    .unwrap_or_else(|| panic!("{style} {w}x{h} must include album art"));
                assert!(
                    within_tile(art, w, h),
                    "{style} {w}x{h} art {art:?} outside tile"
                );
                assert_eq!(art.w, art.h, "{style} {w}x{h} art must stay 1:1 uncropped");
                assert!(
                    (48..=256).contains(&art.w),
                    "{style} {w}x{h} art size {} out of range",
                    art.w
                );
                let expected_radius = if large { 8 } else { 4 };
                assert_eq!(
                    layout.art_radius, expected_radius,
                    "{style} {w}x{h} art corner radius"
                );
            } else {
                // Limited-space text look may omit art per Spotify design guidelines.
                assert_eq!(
                    layout.art, None,
                    "text {w}x{h} should omit art in limited space"
                );
            }

            // Spotify mark with official minimum sizes and half-icon-height clear space.
            let mark = layout
                .mark
                .unwrap_or_else(|| panic!("{style} {w}x{h} missing Spotify mark"));
            let kind = layout
                .mark_kind
                .unwrap_or_else(|| panic!("{style} {w}x{h} missing Spotify mark kind"));
            match kind {
                SpotifyMarkKind::FullLogo => {
                    assert!(
                        mark.w >= 70,
                        "{style} {w}x{h} full logo width {} < 70",
                        mark.w
                    );
                }
                SpotifyMarkKind::Icon => {
                    assert!(
                        mark.w >= 21 && mark.h >= 21,
                        "{style} {w}x{h} icon size {}x{} < 21",
                        mark.w,
                        mark.h
                    );
                }
            }
            let clear = mark.h.div_ceil(2);
            let exclusion = mark.expanded(clear);
            assert!(
                within_tile(exclusion, w, h),
                "{style} {w}x{h} mark exclusion {exclusion:?} exceeds tile"
            );

            // The cover and the title/artist area open what's playing; nothing else does.
            let open: Vec<PixelRect> = layout
                .parts
                .iter()
                .filter(|(name, _)| *name == "open")
                .map(|(_, rect)| *rect)
                .collect();
            let text_area = PixelRect {
                x: layout.text_x,
                y: layout.text_y,
                w: layout.text_w,
                h: layout.text_h,
            };
            let mut expected_open: Vec<PixelRect> = layout.art.into_iter().collect();
            expected_open.push(text_area);
            assert_eq!(
                open, expected_open,
                "{style} {w}x{h} the cover and the title are the open part"
            );
            for rect in &open {
                let (cx, cy) = (
                    rect.x + i32::from(rect.w) / 2,
                    rect.y + i32::from(rect.h) / 2,
                );
                assert_eq!(
                    layout.part_at(cx, cy, 2),
                    Some("open"),
                    "{style} {w}x{h} {rect:?} center must hit open"
                );
                assert_eq!(
                    layout.part_at(cx, cy, 0),
                    None,
                    "{style} {w}x{h} idle open must not fire"
                );
            }
            assert!(
                layout
                    .parts
                    .iter()
                    .all(|(name, _)| !matches!(*name, "open_spotify" | "metadata")),
                "{style} {w}x{h} no header pill or metadata part remains"
            );
            // The header carries only the mark: nothing in its band right of the mark is a part.
            let band_x = exclusion.x + i32::from(exclusion.w);
            let band_right = PixelRect {
                x: band_x,
                y: exclusion.y,
                w: u16::try_from(i32::from(w) - band_x).unwrap_or(0),
                h: exclusion.h,
            };
            // The header carries only the mark and, on a 2-row Tile, the Like heart.
            for (name, rect) in &layout.parts {
                assert!(
                    *name == "like" || !rect.intersects(band_right),
                    "{style} {w}x{h} part {name} {rect:?} sits in the header band"
                );
            }

            // The seek bar, time, volume slider and Like sit inside the Tile, off the art, the
            // mark's clear space, the title and every part but their own.
            let extras = [
                ("seek", layout.progress),
                ("time", layout.time),
                ("volume", layout.volume),
                ("like", layout.like),
            ];
            for (name, rect) in extras {
                let Some(rect) = rect else { continue };
                assert!(
                    within_tile(rect, w, h),
                    "{style} {w}x{h} {name} {rect:?} outside tile"
                );
                assert!(
                    !rect.intersects(exclusion),
                    "{style} {w}x{h} {name} {rect:?} enters mark exclusion {exclusion:?}"
                );
                if let Some(art) = layout.art {
                    assert!(
                        !rect.intersects(art),
                        "{style} {w}x{h} {name} {rect:?} overlaps art {art:?}"
                    );
                }
                let text_area = PixelRect {
                    x: layout.text_x,
                    y: layout.text_y,
                    w: layout.text_w,
                    h: layout.text_h,
                };
                assert!(
                    !rect.intersects(text_area),
                    "{style} {w}x{h} {name} {rect:?} overlaps the title {text_area:?}"
                );
                for (part, other) in &layout.parts {
                    assert!(
                        *part == name || !rect.intersects(*other),
                        "{style} {w}x{h} {name} {rect:?} overlaps part {part} {other:?}"
                    );
                }
            }

            // Transport controls exist.
            let transport: Vec<_> = layout
                .parts
                .iter()
                .filter(|(name, _)| matches!(*name, "previous" | "play_pause" | "next"))
                .collect();
            assert!(
                !transport.is_empty(),
                "{style} {w}x{h} must have at least one transport control"
            );

            // Text region sits inside tile and clear of art and mark exclusion.
            let text_rect = PixelRect {
                x: layout.text_x,
                y: layout.text_y,
                w: layout.text_w,
                h: layout.text_h,
            };
            assert!(
                within_tile(text_rect, w, h),
                "{style} {w}x{h} text {text_rect:?} outside tile"
            );
            assert!(
                !text_rect.intersects(exclusion),
                "{style} {w}x{h} text {text_rect:?} enters mark exclusion {exclusion:?}"
            );
            if let Some(art) = layout.art {
                assert!(
                    !art.intersects(exclusion),
                    "{style} {w}x{h} art {art:?} enters mark exclusion {exclusion:?}"
                );
                assert!(
                    !art.intersects(text_rect),
                    "{style} {w}x{h} text {text_rect:?} overlaps art {art:?}"
                );
            }

            // No part intersects art, mark exclusion, or any other part.
            for (i, (name, rect)) in layout.parts.iter().enumerate() {
                assert!(
                    within_tile(*rect, w, h),
                    "{style} {w}x{h} part {name} {rect:?} outside tile"
                );
                if let Some(art) = layout.art
                    && *name != "open"
                {
                    assert!(
                        !rect.intersects(art),
                        "{style} {w}x{h} part {name} {rect:?} intersects art {art:?}"
                    );
                }
                assert!(
                    !rect.intersects(exclusion),
                    "{style} {w}x{h} part {name} {rect:?} intersects mark exclusion {exclusion:?}"
                );
                for (other_name, other_rect) in &layout.parts[i + 1..] {
                    assert!(
                        !rect.intersects(*other_rect),
                        "{style} {w}x{h} parts {name} {rect:?} and {other_name} {other_rect:?} overlap"
                    );
                }
            }
        }
        assert!(tested_any, "no eligible test size exercised for {style}");
    }
}

/// The control parts of a Spotify layout, in drawing order.
fn spotify_controls(layout: &td_core::live::NowPlayingLayout) -> Vec<(&'static str, PixelRect)> {
    layout
        .parts
        .iter()
        .filter(|(name, _)| td_core::live::SPOTIFY_FIVE_PARTS.contains(name))
        .copied()
        .collect()
}

/// The extras a Spotify layout draws: seek bar, volume slider and Like.
fn spotify_extras(layout: &td_core::live::NowPlayingLayout) -> [bool; 3] {
    [
        layout.progress.is_some() && layout.time.is_some(),
        layout.volume.is_some(),
        layout.like.is_some(),
    ]
}

/// The center of `rect`.
fn center(rect: PixelRect) -> (i32, i32) {
    (
        rect.x + i32::from(rect.w) / 2,
        rect.y + i32::from(rect.h) / 2,
    )
}

#[test]
fn two_row_spotify_tiles_draw_everything_and_one_row_tiles_add_progress_only() {
    use td_core::live::now_playing_layout_for;

    for style in ["split", "poster", "pads", "text"] {
        // 2x2, 3x2 and 4x2 on a 4x3 grid, and the Media example's 2x2 on a 2-row grid.
        for (w, h) in [(476, 306), (722, 306), (968, 306), (476, 468)] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            assert_eq!(
                spotify_extras(&layout),
                [true; 3],
                "{style} {w}x{h} draws progress, volume and Like"
            );
            let (progress, volume) = (layout.progress.unwrap(), layout.volume.unwrap());
            let (like_x, like_y) = center(layout.like.unwrap());
            let up_x = volume.x + i32::from(volume.w) + 20;
            for (x, y, part) in [
                (volume.x - 20, volume.y + 20, "volume_down"),
                (up_x, volume.y + 20, "volume_up"),
                (like_x, like_y, "like"),
            ] {
                assert_eq!(
                    layout.part_at(x, y, 2),
                    Some(part),
                    "{style} {w}x{h} ({x}, {y})"
                );
                assert_eq!(layout.part_at(x, y, 0), None, "{style} {w}x{h} idle");
            }
            let (x, y) = center(progress);
            assert_eq!(layout.slider_at(x, y, 1), Some(("seek", progress)));
            let (x, y) = center(volume);
            assert_eq!(layout.slider_at(x, y, 2), Some(("volume", volume)));
            assert_eq!(layout.slider_at(x, y, 0), None, "{style} {w}x{h} idle");
            assert_eq!(layout.part_at(x, y, 2), None, "not a tap part");
            assert!(layout.text_h >= 44, "{style} {w}x{h} keeps the title");
        }
        // 3x1 and 4x1: the control row plus progress, no volume slider or Like.
        for (w, h) in [(722, 145), (968, 145)] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            assert_eq!(
                spotify_extras(&layout),
                [true, false, false],
                "{style} {w}x{h} adds progress only"
            );
            let (x, y) = center(layout.progress.unwrap());
            let seek = layout.slider_at(x, y, 2).map(|(name, _)| name);
            assert_eq!(seek, Some("seek"), "{style} {w}x{h}");
            assert!(layout.text_h >= 44, "{style} {w}x{h} keeps the title");
        }
        // 1x2 and 2x1: the three core controls only.
        for (w, h) in [(230, 306), (476, 145)] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            assert_eq!(spotify_extras(&layout), [false; 3], "{style} {w}x{h}");
            assert!(
                layout
                    .parts
                    .iter()
                    .all(|(name, _)| !matches!(*name, "volume_down" | "volume_up" | "like")),
                "{style} {w}x{h}"
            );
        }
    }
}

#[test]
fn a_wide_one_row_spotify_tile_puts_all_five_controls_right_of_the_text() {
    use td_core::live::now_playing_layout_for;

    // 3x1 and 4x1 on a 4x3 grid at 1024x600.
    for (w, h) in [(722, 145), (968, 145)] {
        for style in ["split", "poster", "pads", "text"] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            let controls = spotify_controls(&layout);
            let names: Vec<&str> = controls.iter().map(|(name, _)| *name).collect();
            assert_eq!(
                names,
                ["shuffle", "previous", "play_pause", "next", "repeat"],
                "{style} {w}x{h} draws all five controls"
            );
            assert!(layout.shuffle_repeat, "{style} {w}x{h}");
            let text_right = layout.text_x + i32::from(layout.text_w);
            for (name, rect) in controls {
                assert!(
                    rect.x >= text_right,
                    "{style} {w}x{h} {name} {rect:?} overlaps text ending at {text_right}"
                );
                assert!(
                    rect.x + i32::from(rect.w) <= i32::from(w),
                    "{style} {w}x{h} {name} {rect:?} stays inside the Tile"
                );
                assert!(
                    rect.w >= 48 && rect.h >= 44,
                    "{style} {w}x{h} {name} {rect:?} keeps a 48x44 target"
                );
            }
        }
    }
}

#[test]
fn two_row_spotify_tiles_draw_five_controls_and_small_ones_keep_three() {
    use td_core::live::now_playing_layout_for;

    // 2x2, 3x2 and 4x2 on a 4x3 grid: every look has room for shuffle and repeat.
    for (w, h) in [(476, 306), (722, 306), (968, 306)] {
        for style in ["split", "poster", "pads", "text"] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            let controls = spotify_controls(&layout);
            let names: Vec<&str> = controls.iter().map(|(name, _)| *name).collect();
            assert_eq!(
                names,
                ["shuffle", "previous", "play_pause", "next", "repeat"],
                "{style} {w}x{h} draws five controls in order"
            );
            // Left to right, touching, the same height, each at least 48x44.
            for pair in controls.windows(2) {
                let ((_, a), (_, b)) = (pair[0], pair[1]);
                assert_eq!(a.x + i32::from(a.w), b.x, "{style} {w}x{h} {a:?} {b:?}");
                assert_eq!((a.y, a.h), (b.y, b.h), "{style} {w}x{h}");
            }
            for (name, rect) in &controls {
                assert!(
                    rect.w >= 48 && rect.h >= 44,
                    "{style} {w}x{h} {name} {rect:?} keeps a 48x44 target"
                );
            }
        }
    }

    // 1x2 and 2x1: too small for five, so the three core controls (or one play/pause) stay.
    for (w, h) in [(230, 306), (476, 145)] {
        for style in ["split", "poster", "pads", "text"] {
            let layout = now_playing_layout_for(w, h, style, "spotify");
            if layout.mark.is_none() {
                continue;
            }
            let names: Vec<&str> = spotify_controls(&layout)
                .iter()
                .map(|(name, _)| *name)
                .collect();
            assert!(!layout.shuffle_repeat, "{style} {w}x{h}");
            assert!(
                names == ["previous", "play_pause", "next"] || names == ["play_pause"],
                "{style} {w}x{h} keeps the core controls only: {names:?}"
            );
        }
    }
    let one_by_two = now_playing_layout_for(230, 306, "pads", "spotify");
    let names: Vec<&str> = spotify_controls(&one_by_two)
        .iter()
        .map(|(name, _)| *name)
        .collect();
    assert_eq!(names, ["previous", "play_pause", "next"]);
}

#[test]
fn a_spotify_tile_without_a_cover_makes_its_title_the_link() {
    use td_core::live::now_playing_layout_for;

    // A 1x2 Text Tile leaves the cover out for space.
    let layout = now_playing_layout_for(230, 306, "text", "spotify");
    assert_eq!(layout.art, None);
    let open: Vec<PixelRect> = layout
        .parts
        .iter()
        .filter(|(name, _)| *name == "open")
        .map(|(_, rect)| *rect)
        .collect();
    let title = PixelRect {
        x: layout.text_x,
        y: layout.text_y,
        w: layout.text_w,
        h: layout.text_h,
    };
    assert_eq!(open, [title]);
    assert_eq!(
        layout.part_at(layout.text_x + 4, layout.text_y + 4, 1),
        Some("open")
    );
}

#[test]
fn spotify_variant_fits_refuses_too_small_sizes_and_gates_by_style() {
    use td_core::live::spotify_variant_fits;

    for style in ["split", "poster", "pads", "text", "unknown"] {
        for (w, h) in [(0, 0), (100, 100), (180, 145), (230, 145), (220, 180)] {
            assert!(
                !spotify_variant_fits(ScreenSize { w, h }, style),
                "{style} must refuse too-small {w}x{h}"
            );
        }
        for (w, h) in [(476, 145), (476, 306), (640, 226), (968, 306)] {
            assert!(
                spotify_variant_fits(ScreenSize { w, h }, style),
                "{style} must accept eligible {w}x{h}"
            );
        }
    }

    // Narrow tall 1x2 (230x306) is too narrow for side-by-side split, but vertical looks fit.
    let tall_narrow = ScreenSize { w: 230, h: 306 };
    assert!(!spotify_variant_fits(tall_narrow, "split"));
    assert!(spotify_variant_fits(tall_narrow, "poster"));
    assert!(spotify_variant_fits(tall_narrow, "pads"));
    assert!(spotify_variant_fits(tall_narrow, "text"));
}

#[test]
fn now_playing_layout_for_keeps_plain_geometry_for_empty_and_unknown_variants() {
    use td_core::live::{now_playing_layout, now_playing_layout_for};

    for (w, h) in [(230, 145), (476, 145), (476, 306)] {
        let plain = now_playing_layout(w, h);
        for style in ["split", "poster", "pads", "text"] {
            assert_eq!(now_playing_layout_for(w, h, style, ""), plain);
            assert_eq!(now_playing_layout_for(w, h, style, "other"), plain);
        }
    }
}

#[test]
fn wide_spotify_tiles_on_a_4x4_grid_get_volume() {
    use td_core::live::now_playing_layout_for;

    let screen = ScreenSize { w: 1024, h: 600 };
    let size = |cell| {
        let rect = cell_rect(screen, false, [4, 4], cell).unwrap();
        (rect.w, rect.h)
    };
    // The operator's Tiles: 4x2 and 4x1 on a 4x4 grid.
    assert_eq!(size([0, 0, 2, 4]), (968, 226));
    assert_eq!(size([0, 0, 1, 4]), (968, 105));

    for style in ["split", "poster", "pads", "text"] {
        // A 2-row Tile, 4, 3 or 2 columns wide: the volume slider, its steps and Like.
        for cols in [4, 3, 2] {
            let (w, h) = size([0, 0, 2, cols]);
            let layout = now_playing_layout_for(w, h, style, "spotify");
            assert!(layout.shuffle_repeat, "{style} {w}x{h}");
            let volume = layout
                .volume
                .unwrap_or_else(|| panic!("{style} {w}x{h} draws the volume slider"));
            let (x, y) = center(volume);
            assert_eq!(layout.slider_at(x, y, 2), Some(("volume", volume)));
            let [down, up] = layout.volume_steps.expect("the steps beside the slider");
            for (rect, part) in [(down, "volume_down"), (up, "volume_up")] {
                let (x, y) = center(rect);
                assert_eq!(layout.part_at(x, y, 2), Some(part), "{style} {w}x{h}");
            }
            assert!(layout.like.is_some(), "{style} {w}x{h} Like");
            assert!(layout.text_h >= 44, "{style} {w}x{h} keeps the title");
            // 4 and 3 columns keep the seek bar beside or under the volume row.
            if cols > 2 {
                assert!(
                    layout.progress.is_some() && layout.time.is_some(),
                    "{style} {w}x{h} seek bar"
                );
            }
        }

        // The 4x1 row: no slider, but the volume steps between the title and the controls.
        let (w, h) = size([0, 0, 1, 4]);
        let layout = now_playing_layout_for(w, h, style, "spotify");
        assert_eq!(layout.volume, None, "{style} {w}x{h}");
        let controls = spotify_controls(&layout);
        assert_eq!(controls.len(), 5, "{style} {w}x{h} five controls");
        let [down, up] = layout
            .volume_steps
            .unwrap_or_else(|| panic!("{style} {w}x{h} draws the volume steps"));
        let text_right = layout.text_x + i32::from(layout.text_w);
        assert!(
            down.x >= text_right,
            "{style} {w}x{h} {down:?} right of the title"
        );
        assert!(
            up.x + i32::from(up.w) <= controls[0].1.x,
            "{style} {w}x{h} {up:?} left of the controls"
        );
        for (rect, part) in [(down, "volume_down"), (up, "volume_up")] {
            assert!(
                rect.w >= 44 && rect.h >= 44,
                "{style} {w}x{h} {part} {rect:?}"
            );
            let (x, y) = center(rect);
            assert_eq!(layout.part_at(x, y, 2), Some(part), "{style} {w}x{h}");
            assert_eq!(layout.part_at(x, y, 0), None, "{style} {w}x{h} idle");
        }
        assert!(
            layout.text_w >= 2 * 140,
            "{style} {w}x{h} the title keeps room to read"
        );
    }
}
