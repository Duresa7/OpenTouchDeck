//! Opt-in timings for rendered frames in mock builds.

use slint::{RenderingState, Window};
use std::{
    sync::mpsc::sync_channel,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

/// Writes one stderr row per rendered frame when TOUCHDECK_TRACE_FRAMES is set.
pub(crate) fn attach(window: &Window, name: &'static str) {
    if std::env::var_os("TOUCHDECK_TRACE_FRAMES").is_none() {
        return;
    }
    let (tx, rx) = sync_channel(256);
    let mut start = None;
    let mut sequence = 0_u64;
    let result = window.set_rendering_notifier(move |state, _| match state {
        RenderingState::BeforeRendering => start = Some((Instant::now(), SystemTime::now())),
        RenderingState::AfterRendering => {
            if let Some((start, wall)) = start.take() {
                sequence += 1;
                // Sequence gaps expose dropped samples if the output stream stalls.
                let _ = tx.try_send((sequence, wall, start.elapsed()));
            }
        }
        _ => {}
    });
    if let Err(error) = result {
        eprintln!("TouchDeck frame trace unavailable for {name}: {error:?}");
        return;
    }
    // Detached on purpose: the thread ends when the rendering notifier, and with it `tx`, is
    // dropped along with the window.
    std::thread::spawn(move || {
        for (sequence, wall, elapsed) in rx {
            if let Ok(at) = wall.duration_since(UNIX_EPOCH) {
                eprintln!(
                    "td-frame {name} {sequence} {} {}",
                    at.as_micros(),
                    elapsed.as_micros()
                );
            }
        }
    });
}
