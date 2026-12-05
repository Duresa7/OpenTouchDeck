use super::*;
use crate::testing::FakeMonitorSource;
use std::sync::mpsc;

fn monitor(id: &str, display: u32) -> Monitor {
    let bounds_px = RectPx {
        x: 0,
        y: 0,
        w: 1920,
        h: 1080,
    };
    Monitor {
        id: MonitorId::new(id),
        friendly_name: format!("Display {display}"),
        gdi_name: format!(r"\\.\DISPLAY{display}"),
        bounds_px,
        work_px: bounds_px,
        scale: 1.0,
        orientation: Orientation::Deg0,
        primary: false,
    }
}

#[test]
fn finds_a_monitor_after_renumbering_and_reports_it_missing_after_unplug() {
    let original = monitor("mock-touchscreen", 2);
    let renumbered = monitor("mock-touchscreen", 3);
    let id = serde_json::from_str(&serde_json::to_string(&original.id).unwrap()).unwrap();
    let new = MonitorSnapshot(vec![monitor("mock-other", 2), renumbered.clone()]);
    assert_eq!(find(&new, &id), Some(&renumbered));
    assert_eq!(
        find(&MonitorSnapshot(vec![monitor("mock-other", 2)]), &id),
        None
    );
}

#[test]
fn diff_tracks_arrival_departure_and_geometry_by_stable_id() {
    let old = MonitorSnapshot(vec![
        monitor("mock-unplugged", 1),
        monitor("mock-resolution", 2),
        monitor("mock-scale", 3),
        monitor("mock-rotation", 4),
        monitor("mock-renumbered", 5),
    ]);
    let mut new = MonitorSnapshot(vec![
        monitor("mock-renumbered", 7),
        monitor("mock-arrived", 5),
        monitor("mock-resolution", 2),
        monitor("mock-scale", 3),
        monitor("mock-rotation", 4),
    ]);
    new.0[2].bounds_px.w = 1600;
    new.0[3].scale = 1.25;
    new.0[4].orientation = Orientation::Deg180;

    let diff = changes(&old, &new);
    assert_eq!(diff.added, vec![&new.0[1]]);
    assert_eq!(diff.removed, vec![&old.0[0]]);
    assert_eq!(diff.changed, vec![&new.0[2], &new.0[3], &new.0[4]]);
}

#[test]
fn reported_screen_fits_either_orientation_without_upscaling() {
    assert_eq!(report_screen(3840, 2160), (3840, 2160));
    assert_eq!(report_screen(4096, 4096), (4096, 4096));
    assert_eq!(report_screen(7680, 4320), (4096, 2304));
    assert_eq!(report_screen(4320, 7680), (2304, 4096));
    assert_eq!(report_screen(5120, 1440), (4096, 1152));
    assert_eq!(report_screen(5000, 3333), (4096, 2730));
    assert_eq!(report_screen(u32::MAX, 1), (4096, 1));
    assert_eq!(report_screen(0, 0), (1, 1));
}

#[test]
fn debouncer_coalesces_a_burst_until_the_last_event_settles() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let mut debounce = Debouncer::default();
    assert!(!debounce.take_ready(at(0)));

    debounce.notify(at(0));
    debounce.notify(at(100));
    debounce.notify(at(240));
    assert_eq!(debounce.deadline(), Some(at(490)));
    assert!(!debounce.take_ready(at(489)));
    assert!(debounce.take_ready(at(490)));
    assert_eq!(debounce.deadline(), None);
    assert!(!debounce.take_ready(at(500)));

    debounce.notify(at(600));
    assert!(debounce.take_ready(at(850)));
}

#[test]
fn debouncer_fires_within_two_seconds_during_continuous_notifications() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let mut debounce = Debouncer::default();

    for millis in (0..2000).step_by(100) {
        debounce.notify(at(millis));
        assert!(!debounce.take_ready(at(millis)));
    }
    assert_eq!(debounce.deadline(), Some(at(2000)));
    assert!(!debounce.take_ready(at(1999)));
    debounce.notify(at(2000));
    assert!(debounce.take_ready(at(2000)));
    assert!(!debounce.take_ready(at(2000)));

    debounce.notify(at(2100));
    assert_eq!(debounce.deadline(), Some(at(2350)));
    assert!(debounce.take_ready(at(2350)));
}

#[test]
fn fake_publishes_the_new_snapshot_and_stops_on_guard_drop() {
    let source = FakeMonitorSource::new(MonitorSnapshot(vec![monitor("mock-touchscreen", 2)]));
    let observer = source.clone();
    let (sent, received) = mpsc::channel();
    let guard = source
        .watch(Box::new(move || {
            sent.send(observer.snapshot().unwrap()).unwrap()
        }))
        .unwrap();
    source.set_snapshot(MonitorSnapshot::default());
    assert_eq!(received.try_recv().unwrap(), MonitorSnapshot::default());

    let replugged = MonitorSnapshot(vec![monitor("mock-touchscreen", 3)]);
    source.set_snapshot(replugged.clone());
    assert_eq!(received.try_recv().unwrap(), replugged);
    drop(guard);

    source.set_snapshot(MonitorSnapshot::default());
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}

#[cfg(not(windows))]
#[test]
fn platform_source_reports_unsupported() {
    let source = PlatformMonitorSource;
    assert!(matches!(source.snapshot(), Err(MonitorError::NotSupported)));
    assert!(matches!(
        source.watch(Box::new(|| {})),
        Err(MonitorError::NotSupported)
    ));
}

#[cfg(windows)]
#[test]
fn snapshot_skips_failed_paths_if_any_monitor_can_be_read() {
    let first = monitor("mock-first", 1);
    let last = monitor("mock-last", 2);
    let failed_path = || {
        Err(MonitorError::Platform {
            operation: "GetDpiForMonitor",
            code: -1,
        })
    };
    let paths = [
        Ok(Some(first.clone())),
        failed_path(),
        Ok(Some(last.clone())),
    ];
    let snapshot = windows::collect_snapshot(paths, |path, _| path).unwrap();
    assert_eq!(snapshot.0, vec![first, last]);

    let paths = [failed_path(), failed_path()];
    assert!(matches!(
        windows::collect_snapshot(paths, |path, _| path),
        Err(MonitorError::Platform {
            operation: "GetDpiForMonitor",
            code: -1
        })
    ));
}

#[cfg(windows)]
#[test]
#[ignore = "requires an interactive Windows desktop with an active monitor"]
fn windows_snapshot_smoke() {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, GetLastError};
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };

    // SAFETY: this test process has no windows, so set the same awareness as td-app.
    if unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } == 0 {
        // SAFETY: GetLastError reads the failure code on this thread.
        assert_eq!(unsafe { GetLastError() }, ERROR_ACCESS_DENIED);
    }
    let snapshot = PlatformMonitorSource::default().snapshot().unwrap();
    assert!(!snapshot.0.is_empty());
    for monitor in snapshot.0 {
        assert!(!monitor.id.as_str().is_empty());
        assert!(monitor.bounds_px.w > 0 && monitor.bounds_px.h > 0);
        println!(
            "{} ({} × {})",
            monitor.friendly_name, monitor.bounds_px.w, monitor.bounds_px.h
        );
    }
}

#[cfg(windows)]
#[test]
#[ignore = "requires Windows monitor interface notification registration"]
fn windows_watch_smoke() {
    let source = PlatformMonitorSource::default();
    let window_source = source.clone();
    let (sent, received) = mpsc::channel();
    let guard = source
        .watch(Box::new(move || sent.send(()).unwrap()))
        .unwrap();
    window_source.notify_display_change();
    received.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(guard);
    window_source.notify_display_change();
    assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Disconnected));
}
