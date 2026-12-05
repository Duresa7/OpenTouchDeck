//! Mock builds only: deck evidence at a chosen screen size. `TOUCHDECK_VIRTUAL_SIZE=WxH` gives
//! the deck window that size at its monitor's top-left corner instead of the monitor's own, and
//! `TOUCHDECK_SNAPSHOT_DIR` saves the deck window to `<dir>/<name>` when `<dir>/deck-request`
//! names a file, as the main window's `request` does.
use crate::VirtualWindow;
use slint::ComponentHandle;
use std::{path::PathBuf, time::Duration};
use windows::Win32::Foundation::RECT;

pub(super) fn sized(bounds: RECT) -> RECT {
    let Some(size) = std::env::var("TOUCHDECK_VIRTUAL_SIZE").ok() else {
        return bounds;
    };
    let parsed = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<i32>().ok()?, h.parse::<i32>().ok()?)));
    match parsed {
        Some((w, h)) if w > 0 && h > 0 => RECT {
            right: bounds.left + w,
            bottom: bounds.top + h,
            ..bounds
        },
        _ => {
            eprintln!("Open TouchDeck: TOUCHDECK_VIRTUAL_SIZE must be WIDTHxHEIGHT.");
            bounds
        }
    }
}

pub(super) fn watch(ui: &VirtualWindow) -> Option<slint::Timer> {
    let dir = PathBuf::from(std::env::var_os("TOUCHDECK_SNAPSHOT_DIR")?);
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(200),
        move || {
            let request = dir.join("deck-request");
            let Ok(name) = std::fs::read_to_string(&request) else {
                return;
            };
            let _ = std::fs::remove_file(&request);
            let Some(ui) = weak.upgrade() else { return };
            let saved = ui
                .window()
                .take_snapshot()
                .map_err(|error| error.to_string());
            let saved = saved.and_then(|image| {
                crate::write_png(
                    &dir.join(name.trim()),
                    image.as_bytes(),
                    image.width(),
                    image.height(),
                )
                .map_err(|error| error.to_string())
            });
            if let Err(error) = saved {
                eprintln!("Open TouchDeck: deck snapshot failed: {error}");
            }
        },
    );
    Some(timer)
}
