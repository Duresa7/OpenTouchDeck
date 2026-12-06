//! Mock builds only: deck evidence at a chosen screen size. `TOUCHDECK_VIRTUAL_SIZE=WxH` gives
//! the deck window that size at its monitor's top-left corner instead of the monitor's own, and
//! `TOUCHDECK_SNAPSHOT_DIR` saves the deck window to `<dir>/<name>` when `<dir>/deck-request`
//! names a file, as the main window's `request` does.
use crate::VirtualWindow;
use slint::ComponentHandle;
use std::path::PathBuf;
use td_host::monitors::RectPx;

pub(super) fn sized(bounds: RectPx) -> RectPx {
    let Some(size) = std::env::var("TOUCHDECK_VIRTUAL_SIZE").ok() else {
        return bounds;
    };
    let parsed = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
    match parsed {
        Some((w, h)) if w > 0 && h > 0 && i32::try_from(w.max(h)).is_ok() => {
            RectPx { w, h, ..bounds }
        }
        _ => {
            eprintln!("Open TouchDeck: TOUCHDECK_VIRTUAL_SIZE must be WIDTHxHEIGHT.");
            bounds
        }
    }
}

pub(super) fn watch(ui: &VirtualWindow) -> Option<[slint::Timer; 2]> {
    let dir = PathBuf::from(std::env::var_os("TOUCHDECK_SNAPSHOT_DIR")?);
    Some([
        crate::snapshot_timer(dir.clone(), "deck-request", ui.as_weak()),
        crate::snapshot_timer(dir, "virtual-device.request", ui.as_weak()),
    ])
}
