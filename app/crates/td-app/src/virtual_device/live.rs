use std::fmt::Write;

use td_core::{
    layout::TileRender,
    live::{LiveValue, ScreenSize, now_playing_layout},
};
use td_virtual::{LiveStreamView, TileView};

use crate::{DeckLiveData, DeckLiveKind};

#[cfg(all(test, feature = "mock", windows))]
mod snapshots;

pub(super) fn render(tile: &TileView, screen: ScreenSize) -> DeckLiveData {
    let stream = |id| tile.live.iter().find(|stream| stream.id == id);
    let reading = stream("value");
    let unit = f64::from(screen.w.min(screen.h)) / 600.0;
    let mut data = DeckLiveData {
        pressed_part: tile.pressed_part().unwrap_or_default().into(),
        ..DeckLiveData::default()
    };
    match tile.render {
        Some(TileRender::Graph) => {
            data.kind = DeckLiveKind::Graph;
            data.available = reading.is_some();
            data.stale = stale(reading);
            let w = tile.rect.w.saturating_sub(2 * (20.0 * unit) as u16);
            let h = tile
                .rect
                .h
                .saturating_sub((56.0 * unit) as u16 + (20.0 * unit) as u16);
            data.graph_width = f32::from(w);
            data.graph_height = f32::from(h);
            if let Some(reading) = reading {
                let samples: Vec<_> = reading.samples().collect();
                data.graph_line = graph_path(&samples, w, h).into();
            }
        }
        Some(TileRender::Bar) => {
            data.kind = DeckLiveKind::Bar;
            data.available = reading.is_some();
            data.stale = stale(reading);
            data.level = tile
                .drag_level()
                .or_else(|| number(reading))
                .unwrap_or_default() as f32;
            data.muted = number(stream("muted")).is_some_and(|muted| muted != 0.0);
        }
        Some(TileRender::NowPlaying) => {
            data.kind = DeckLiveKind::NowPlaying;
            let state = number(stream("state"));
            data.state = match state {
                Some(1.0) => 1,
                Some(2.0) => 2,
                Some(_) => 0,
                None => -1,
            };
            data.stale = state.is_none() || tile.live.iter().any(|stream| stream.stale);
            data.title = match data.state {
                -1 => "--",
                0 => "Nothing playing",
                _ => text(stream("title")).unwrap_or("--"),
            }
            .into();
            data.artist = text(stream("artist")).unwrap_or_default().into();
            let layout = now_playing_layout(
                (f64::from(tile.rect.w) / unit) as u16,
                (f64::from(tile.rect.h) / unit) as u16,
            );
            if let Some(art) = layout.art {
                data.art_x = art.x as f32;
                data.art_y = art.y as f32;
                data.art_size = f32::from(art.w);
            }
            data.text_x = layout.text_x as f32;
            data.text_width = f32::from(layout.text_w);
            data.controls = layout.controls;
            data.controls_y = layout.parts[0].1.y as f32;
            // #435 resolves the "cover" stream's Asset reference into data.cover.
        }
        _ => {}
    }
    data
}

fn number(stream: Option<&LiveStreamView>) -> Option<f64> {
    match &stream?.value {
        LiveValue::Number(number) => Some(*number),
        _ => None,
    }
}

fn text(stream: Option<&LiveStreamView>) -> Option<&str> {
    match &stream?.value {
        LiveValue::Text(text) => Some(text),
        _ => None,
    }
}

fn stale(stream: Option<&LiveStreamView>) -> bool {
    stream.is_some_and(|stream| stream.stale)
}

// The Firmware (ui_graph.c) rounds the positive and negative bounds independently
// to the next 1/2/5 decade and right-aligns samples in a 32-slot plot.
fn graph_path(samples: &[f64], w: u16, h: u16) -> String {
    const CAP: usize = 32;
    if samples.len() < 2 || w < 2 || h < 2 {
        return String::new();
    }
    let samples = &samples[samples.len().saturating_sub(CAP)..];
    let (low, high) = samples
        .iter()
        .fold((0.0_f64, 0.0_f64), |(low, high), &sample| {
            (low.min(sample), high.max(sample))
        });
    let low = -ceiling(-low);
    let high = ceiling(high);
    let range = if high == low { 1.0 } else { high - low };
    let mut commands = String::new();
    for (index, sample) in samples.iter().enumerate() {
        let slot = CAP - samples.len() + index;
        let x = slot * usize::from(w - 1) / (CAP - 1);
        let y = f64::from(h - 1) - ((sample - low) * f64::from(h - 1) / range).round();
        let command = if index == 0 { 'M' } else { 'L' };
        write!(&mut commands, "{command} {x} {y:.0} ").expect("writing to a String");
    }
    commands
}

fn ceiling(magnitude: f64) -> f64 {
    if magnitude == 0.0 {
        return 0.0;
    }
    let mut power = 1.0;
    while power < magnitude {
        power *= 10.0;
    }
    while power / 10.0 >= magnitude {
        power /= 10.0;
    }
    let tenth = power / 10.0;
    if magnitude <= tenth * 2.0 {
        tenth * 2.0
    } else if magnitude <= tenth * 5.0 {
        tenth * 5.0
    } else {
        power
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_path_matches_shared_vectors() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../schema/live/graph-vectors.json"
        ))
        .expect("graph vectors are valid JSON");
        let mut checked = 0;
        for case in vectors["cases"].as_array().expect("cases is an array") {
            let cap = case["cap"].as_u64().expect("cap is an integer");
            let samples: Vec<f64> = case["samples"]
                .as_array()
                .expect("samples is an array")
                .iter()
                .map(|sample| sample.as_f64().expect("sample is a number"))
                .collect();
            if cap != 32 || samples.len() < 2 {
                continue;
            }
            let w = case["w"].as_u64().expect("w is an integer");
            let h = case["h"].as_u64().expect("h is an integer");
            let expected: Vec<(i64, i64)> = case["points"]
                .as_array()
                .expect("points is an array")
                .iter()
                .map(|point| {
                    (
                        point[0].as_i64().expect("x is an integer"),
                        point[1].as_i64().expect("y is an integer"),
                    )
                })
                .collect();
            let path = graph_path(&samples, w as u16, h as u16);
            let tokens = path.split_whitespace().collect::<Vec<_>>();
            let actual: Vec<(i64, i64)> = tokens
                .as_chunks::<3>()
                .0
                .iter()
                .map(|command| {
                    (
                        command[1].parse::<i64>().expect("x is an integer"),
                        command[2].parse::<i64>().expect("y is an integer"),
                    )
                })
                .collect();
            assert_eq!(
                actual,
                expected,
                "case {:?} graph path mismatch",
                case["name"].as_str().expect("name is a string")
            );
            checked += 1;
        }
        assert!(checked > 0, "at least one shared graph vector applies");
    }
}
