//! The window's life: where it opens, what closing it does, and the handle that opens it again.
use crate::{
    AppWindow,
    prefs::{Placement, Prefs},
};
use slint::{
    CloseRequestResponse, ComponentHandle, LogicalSize, PhysicalPosition, Timer, TimerMode,
    winit_030::{EventResult, WinitWindowAccessor, winit},
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

/// What closing the window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Close {
    /// Nothing could bring the window back, so the program ends.
    Quit,
    /// The first close with a tray: explain that the app keeps running.
    Notice,
    /// The tray keeps the app running; the window hides.
    Hide,
}

pub(crate) fn close_action(close_to_tray: bool, notice_shown: bool) -> Close {
    match (close_to_tray, notice_shown) {
        (false, _) => Close::Quit,
        (true, false) => Close::Notice,
        (true, true) => Close::Hide,
    }
}

#[cfg(windows)]
type RevealHook = Box<dyn Fn(&AppWindow)>;

pub(crate) struct State {
    prefs: RefCell<Prefs>,
    close_to_tray: bool,
    /// Writes `window.json` off the UI thread, newest value last.
    writer: std::sync::Arc<Writer>,
    /// Saves a moment after the window stops moving, so a killed process loses little.
    save_soon: Timer,
    quit_requested: Cell<bool>,
    unavailable: RefCell<Option<Box<dyn Fn()>>>,
    available: RefCell<Option<Box<dyn Fn()>>>,
    focus_lost: RefCell<Option<Box<dyn Fn()>>>,
    #[cfg(windows)]
    reveal: RefCell<Option<RevealHook>>,
    /// The tab, sub-page and trail back (`crate::nav`).
    pub(crate) trail: RefCell<crate::nav::Trail>,
    /// Runs after the window comes back from minimised or settles after a move.
    #[cfg(windows)]
    placed: RefCell<Option<RevealHook>>,
    /// Waits for a drag to settle before `placed` runs.
    #[cfg(windows)]
    placed_soon: Timer,
}
impl State {
    pub(crate) fn on_unavailable(&self, callback: impl Fn() + 'static) {
        self.unavailable.replace(Some(Box::new(callback)));
    }

    fn unavailable(&self) {
        if let Some(callback) = self.unavailable.borrow().as_ref() {
            callback();
        }
    }

    /// Called when the window is shown again, or comes back from minimised.
    pub(crate) fn on_available(&self, callback: impl Fn() + 'static) {
        self.available.replace(Some(Box::new(callback)));
    }

    fn available(&self) {
        if let Some(callback) = self.available.borrow().as_ref() {
            callback();
        }
    }

    /// Called when another window takes the keyboard focus from the main window.
    pub(crate) fn on_focus_lost(&self, callback: impl Fn() + 'static) {
        self.focus_lost.replace(Some(Box::new(callback)));
    }

    pub(crate) fn focus_lost(&self) {
        if let Some(callback) = self.focus_lost.borrow().as_ref() {
            callback();
        }
    }

    #[cfg(windows)]
    pub(crate) fn on_reveal(&self, reveal: impl Fn(&AppWindow) + 'static) {
        self.reveal.replace(Some(Box::new(reveal)));
    }

    /// Called with the window after it's restored from minimised or moved somewhere else.
    #[cfg(windows)]
    pub(crate) fn on_placed(&self, placed: impl Fn(&AppWindow) + 'static) {
        self.placed.replace(Some(Box::new(placed)));
    }

    #[cfg(windows)]
    fn placed(&self, ui: &AppWindow) {
        if let Some(callback) = self.placed.borrow().as_ref() {
            callback(ui);
        }
    }

    /// Records where the window is. While it's maximised the last normal place stays, so
    /// restoring it later returns there; a minimised or hidden window records nothing.
    pub(crate) fn remember(&self, window: &slint::Window) {
        if window.is_minimized() || !window.is_visible() {
            return;
        }
        let maximized = window.is_maximized();
        let mut prefs = self.prefs.borrow_mut();
        let placement = &mut prefs.value.placement;
        match placement {
            Some(known) if maximized => known.maximized = true,
            _ => {
                let size = window.size().to_logical(window.scale_factor());
                let position = window.position();
                *placement = Some(Placement {
                    x: position.x,
                    y: position.y,
                    width: size.width,
                    height: size.height,
                    maximized,
                });
            }
        }
    }

    /// Saves now, on this thread, after any background save in progress. It drops a queued
    /// background save, which holds an older copy, so this is the last word until the next change.
    pub(crate) fn save(&self) {
        self.writer.write_now(&self.prefs.borrow());
    }

    pub(crate) fn appearance(&self) -> crate::prefs::Appearance {
        self.prefs.borrow().value.appearance
    }

    pub(crate) fn set_appearance(&self, appearance: crate::prefs::Appearance) {
        self.prefs.borrow_mut().value.appearance = appearance;
        self.save();
    }

    pub(crate) fn filmstrip_folded(&self) -> bool {
        self.prefs.borrow().value.filmstrip_folded
    }

    pub(crate) fn set_filmstrip_folded(&self, folded: bool, runtime: &tokio::runtime::Handle) {
        self.prefs.borrow_mut().value.filmstrip_folded = folded;
        self.save_in_background(runtime);
    }

    pub(crate) fn editor_device(&self) -> Option<String> {
        self.prefs.borrow().value.editor_device.clone()
    }

    pub(crate) fn set_editor_device(&self, device: &str, runtime: &tokio::runtime::Handle) {
        let mut prefs = self.prefs.borrow_mut();
        if prefs.value.editor_device.as_deref() == Some(device) {
            return;
        }
        prefs.value.editor_device = Some(device.to_owned());
        drop(prefs);
        self.save_in_background(runtime);
    }

    /// Saves on a blocking thread, so a click never waits for the disk. Saves that overlap
    /// write one after another, and the newest value is written last.
    fn save_in_background(&self, runtime: &tokio::runtime::Handle) {
        self.writer.queue(self.prefs.borrow().clone());
        let writer = self.writer.clone();
        runtime.spawn_blocking(move || writer.write_queued());
    }

    fn notice_seen(&self) {
        self.prefs.borrow_mut().value.close_notice_shown = true;
        self.save();
    }

    fn quit(&self) {
        self.quit_requested.set(true);
        // Fails only when no event loop runs, as in the headless tests.
        let _ = slint::quit_event_loop();
    }

    #[cfg(test)]
    pub(crate) fn quit_requested(&self) -> bool {
        self.quit_requested.get()
    }
}

/// The one way `window.json` is written. Every write, on the UI thread or a blocking one,
/// takes `turn`, so writes never overlap (they share one temporary file name) and an older
/// copy never lands after a newer one.
#[derive(Default)]
struct Writer {
    /// The newest preferences a background save hasn't written yet.
    pending: std::sync::Mutex<Option<Prefs>>,
    /// Held while writing.
    turn: std::sync::Mutex<()>,
}
impl Writer {
    fn queue(&self, prefs: Prefs) {
        *lock(&self.pending) = Some(prefs);
    }

    /// A background save: writes the queued copy, unless a later save already wrote.
    fn write_queued(&self) {
        let _turn = lock(&self.turn);
        let queued = lock(&self.pending).take();
        if let Some(prefs) = queued {
            report(&prefs);
        }
    }

    /// A save on the caller's thread. The queued copy is older than `prefs`, so it's dropped.
    fn write_now(&self, prefs: &Prefs) {
        let _turn = lock(&self.turn);
        lock(&self.pending).take();
        report(prefs);
    }
}

fn report(prefs: &Prefs) {
    if let Err(error) = prefs.save() {
        eprintln!(
            "Open TouchDeck: could not save {}: {error}",
            prefs.path().display()
        );
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

thread_local! {
    /// The window's state, for `reveal`. An `Opener` crosses threads, so it can't hold the `Rc`.
    static STATE: RefCell<Weak<State>> = const { RefCell::new(Weak::new()) };
}

/// Wires closing and the close notice.
pub(crate) fn attach(ui: &AppWindow, prefs: Prefs, close_to_tray: bool) -> Rc<State> {
    let state = Rc::new(State {
        prefs: RefCell::new(prefs),
        close_to_tray,
        writer: Default::default(),
        save_soon: Timer::default(),
        quit_requested: Cell::new(false),
        unavailable: Default::default(),
        available: Default::default(),
        focus_lost: Default::default(),
        #[cfg(windows)]
        reveal: Default::default(),
        trail: Default::default(),
        #[cfg(windows)]
        placed: Default::default(),
        #[cfg(windows)]
        placed_soon: Timer::default(),
    });
    STATE.with(|current| *current.borrow_mut() = Rc::downgrade(&state));

    let weak = ui.as_weak();
    let on_close = state.clone();
    ui.window().on_close_requested(move || {
        let Some(ui) = weak.upgrade() else {
            return CloseRequestResponse::HideWindow;
        };
        on_close.remember(ui.window());
        let shown = on_close.prefs.borrow().value.close_notice_shown;
        match close_action(on_close.close_to_tray, shown) {
            Close::Quit => {
                on_close.save();
                on_close.quit();
                CloseRequestResponse::HideWindow
            }
            Close::Notice => {
                ui.set_close_notice_open(true);
                CloseRequestResponse::KeepWindowShown
            }
            Close::Hide => {
                on_close.save();
                on_close.unavailable();
                CloseRequestResponse::HideWindow
            }
        }
    });

    let weak = ui.as_weak();
    let keep = state.clone();
    ui.on_keep_running(move || {
        keep.notice_seen();
        if let Some(ui) = weak.upgrade() {
            ui.set_close_notice_open(false);
            let _ = ui.hide();
            keep.unavailable();
        }
    });

    let weak = ui.as_weak();
    let quit = state.clone();
    ui.on_quit(move || {
        quit.notice_seen();
        if let Some(ui) = weak.upgrade() {
            ui.set_close_notice_open(false);
            let _ = ui.hide();
        }
        quit.quit();
    });

    state
}

/// Puts the window where it was last time. Call before the first `show`.
pub(crate) fn restore(ui: &AppWindow, state: &State) {
    if let Some(placement) = state.prefs.borrow().value.placement {
        ui.window()
            .set_size(LogicalSize::new(placement.width, placement.height));
        ui.window()
            .set_position(PhysicalPosition::new(placement.x, placement.y));
    }
}

/// After the first `show`: maximise if it was, bring it back if its monitor is gone, and start
/// following moves and resizes.
pub(crate) fn shown(ui: &AppWindow, state: &Rc<State>) {
    let window = ui.window();
    if state
        .prefs
        .borrow()
        .value
        .placement
        .is_some_and(|placement| placement.maximized)
    {
        window.set_maximized(true);
    }
    keep_on_screen(window);

    let weak = Rc::downgrade(state);
    #[cfg(windows)]
    let minimized = Cell::new(false);
    let back = ui.as_weak();
    #[cfg(windows)]
    let app = ui.as_weak();
    window.on_winit_window_event(move |window, event| {
        // The mouse's back button goes back wherever it lands, even over a control that
        // would otherwise take the press.
        if let winit::event::WindowEvent::MouseInput {
            state: pressed,
            button: winit::event::MouseButton::Back,
            ..
        } = event
        {
            if *pressed == winit::event::ElementState::Released
                && let Some(ui) = back.upgrade()
            {
                ui.invoke_mouse_back();
            }
            return EventResult::PreventDefault;
        }
        if let (Some(state), winit::event::WindowEvent::Focused(false)) = (weak.upgrade(), event) {
            state.focus_lost();
        }
        if let (
            Some(state),
            winit::event::WindowEvent::Moved(_) | winit::event::WindowEvent::Resized(_),
        ) = (weak.upgrade(), event)
        {
            #[cfg(windows)]
            {
                let now = window
                    .with_winit_window(|window| window.is_minimized().unwrap_or(false))
                    .unwrap_or(false);
                let was = minimized.replace(now);
                if now && !was {
                    state.placed_soon.stop();
                    state.unavailable();
                } else if was && !now {
                    // Back from minimised: re-check right away, before the deck shows on top.
                    state.placed_soon.stop();
                    state.available();
                    if let Some(ui) = app.upgrade() {
                        state.placed(&ui);
                    }
                } else if !now {
                    // A move or a resize: re-check once the window settles.
                    let (state_weak, app) = (Rc::downgrade(&state), app.clone());
                    state.placed_soon.start(
                        TimerMode::SingleShot,
                        Duration::from_millis(200),
                        move || {
                            if let (Some(state), Some(ui)) = (state_weak.upgrade(), app.upgrade()) {
                                state.placed(&ui);
                            }
                        },
                    );
                }
            }
            state.remember(window);
            let saver = Rc::downgrade(&state);
            state.save_soon.start(
                TimerMode::SingleShot,
                Duration::from_millis(750),
                move || {
                    if let Some(state) = saver.upgrade() {
                        state.save();
                    }
                },
            );
        }
        EventResult::Propagate
    });
}

/// A rectangle in physical screen pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Rect {
    fn overlap(self, other: Rect) -> (i64, i64) {
        let span = |a: i32, a_len: u32, b: i32, b_len: u32| {
            let start = i64::from(a.max(b));
            let end = (i64::from(a) + i64::from(a_len)).min(i64::from(b) + i64::from(b_len));
            (end - start).max(0)
        };
        (
            span(self.x, self.width, other.x, other.width),
            span(self.y, self.height, other.y, other.height),
        )
    }
}

/// The window can still be dragged: enough of its title bar is on some monitor.
pub(crate) fn reachable(window: Rect, monitors: &[Rect]) -> bool {
    let title_bar = Rect {
        height: window.height.min(32),
        ..window
    };
    let need_width = i64::from(window.width.min(64));
    let need_height = i64::from(title_bar.height.min(16));
    monitors.iter().any(|monitor| {
        let (width, height) = title_bar.overlap(*monitor);
        width >= need_width && height >= need_height && need_height > 0
    })
}

/// The top-left corner that centres `size` on `monitor`.
pub(crate) fn centred(monitor: Rect, width: u32, height: u32) -> (i32, i32) {
    let offset = |outer: u32, inner: u32| (i64::from(outer) - i64::from(inner)).max(0) / 2;
    (
        (i64::from(monitor.x) + offset(monitor.width, width)) as i32,
        (i64::from(monitor.y) + offset(monitor.height, height)) as i32,
    )
}

/// A window saved on a monitor that has since gone opens centred on the primary one.
/// Wayland doesn't let a window know or choose its position, so there it's left alone.
fn keep_on_screen(window: &slint::Window) {
    window.with_winit_window(|window| {
        let Ok(position) = window.outer_position() else {
            return;
        };
        let size = window.outer_size();
        let rect = |position: winit::dpi::PhysicalPosition<i32>,
                    size: winit::dpi::PhysicalSize<u32>| Rect {
            x: position.x,
            y: position.y,
            width: size.width,
            height: size.height,
        };
        let monitors: Vec<_> = window
            .available_monitors()
            .map(|monitor| rect(monitor.position(), monitor.size()))
            .collect();
        if monitors.is_empty() || reachable(rect(position, size), &monitors) {
            return;
        }
        let primary = window
            .primary_monitor()
            .map(|monitor| rect(monitor.position(), monitor.size()))
            .unwrap_or(monitors[0]);
        let (x, y) = centred(primary, size.width, size.height);
        window.set_outer_position(winit::dpi::PhysicalPosition::new(x, y));
    });
}

/// Opens the window from anywhere, such as the tray's thread.
#[derive(Clone)]
pub struct Opener(pub(crate) slint::Weak<AppWindow>);
impl Opener {
    /// Shows the window, restores it if minimised, and brings it to the front. It does nothing
    /// once the program is ending.
    pub fn open(&self) {
        let _ = self.0.upgrade_in_event_loop(|ui| {
            #[cfg(windows)]
            if let Some(state) = STATE.with(|state| state.borrow().upgrade())
                && let Some(reveal) = state.reveal.borrow().as_ref()
            {
                reveal(&ui);
                return;
            }
            reveal(&ui);
        });
    }
}

pub(crate) fn reveal(ui: &AppWindow) {
    let was_hidden = !ui.window().is_visible();
    if show(ui) {
        restore_reveal(ui, was_hidden);
        focus(ui);
    }
}

/// Shows the window and reports it available. Off Windows, a minimised window becomes available
/// only in the `focus` that follows, so call `focus` after this, as `reveal` does.
pub(crate) fn show(ui: &AppWindow) -> bool {
    if let Err(error) = ui.show() {
        eprintln!("Open TouchDeck: could not show the window: {error}");
        return false;
    }
    // Windows reports available here as before, and its restore also arrives as a move in
    // `shown`. Elsewhere `focus` reports a minimised window available once it's restored.
    if cfg!(windows) || !ui.window().is_minimized() {
        now_available();
    }
    true
}

fn now_available() {
    if let Some(state) = STATE.with(|state| state.borrow().upgrade()) {
        state.available();
    }
}

pub(crate) fn restore_reveal(ui: &AppWindow, was_hidden: bool) {
    let window = ui.window();
    // Some window managers place a window afresh each time it's shown (KWin with X11 does);
    // a window coming back from the tray returns to where it was.
    let placement = STATE.with(|state| {
        state
            .borrow()
            .upgrade()
            .and_then(|state| state.prefs.borrow().value.placement)
    });
    if let Some(placement) = placement.filter(|placement| was_hidden && !placement.maximized) {
        window.set_position(PhysicalPosition::new(placement.x, placement.y));
        // Its monitor may have gone while the window was hidden.
        keep_on_screen(window);
    }
}

pub(crate) fn focus(ui: &AppWindow) {
    let window = ui.window();
    if window.is_minimized() {
        window.set_minimized(false);
        // Windows reports the restore as a move, which makes the window available in `shown`.
        // Other platforms report nothing, so the editor's GIFs would stay paused.
        #[cfg(not(windows))]
        now_available();
    }
    window.with_winit_window(|window| window.focus_window());
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    const LEFT: Rect = Rect {
        x: -2560,
        y: -200,
        width: 2560,
        height: 1440,
    };

    fn window(x: i32, y: i32) -> Rect {
        Rect {
            x,
            y,
            width: 960,
            height: 640,
        }
    }

    #[test]
    fn a_background_save_that_runs_late_never_overwrites_a_newer_save() {
        let dir = tempfile::tempdir().unwrap();
        let writer = Writer::default();
        let mut older = Prefs::load(dir.path());
        older.value.filmstrip_folded = true;
        // Folding queued a background save, whose blocking task hasn't run yet.
        writer.queue(older.clone());
        // Quitting then saves the window's last place on the UI thread.
        let mut newer = older.clone();
        newer.value.placement = Some(crate::prefs::Placement {
            x: 10,
            y: 20,
            width: 800.0,
            height: 600.0,
            maximized: false,
        });
        writer.write_now(&newer);
        // The late background task finds nothing older to write.
        writer.write_queued();
        let saved = Prefs::load(dir.path()).value;
        assert_eq!(saved, newer.value);
    }

    /// A window on the testing backend whose state records, at each `available`, whether the
    /// window was still minimised.
    fn watched(dir: &std::path::Path) -> (AppWindow, Rc<State>, Rc<RefCell<Vec<bool>>>) {
        crate::ui_tests::init();
        let ui = AppWindow::new().unwrap();
        let state = attach(&ui, Prefs::load(dir), true);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let (record, weak) = (seen.clone(), ui.as_weak());
        state.on_available(move || {
            let minimized = weak.upgrade().unwrap().window().is_minimized();
            record.borrow_mut().push(minimized);
        });
        (ui, state, seen)
    }

    #[test]
    fn a_minimised_window_becomes_available_once_revealing_restores_it() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, _state, seen) = watched(dir.path());
        ui.show().unwrap();
        ui.window().set_minimized(true);

        reveal(&ui);

        assert!(!ui.window().is_minimized());
        // Windows reports the restore as a move event, which `shown` turns into `available`;
        // the testing backend sends none, so only the call from showing it is seen here.
        #[cfg(windows)]
        assert_eq!(
            *seen.borrow(),
            [true],
            "focus leaves the restore to the move event"
        );
        #[cfg(not(windows))]
        assert_eq!(*seen.borrow(), [false], "available once, after the restore");
    }

    #[test]
    fn a_window_back_from_the_tray_is_available_once() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, _state, seen) = watched(dir.path());
        assert!(!ui.window().is_visible());

        reveal(&ui);

        assert_eq!(*seen.borrow(), [false]);
    }

    #[test]
    fn closing_quits_without_a_tray_and_explains_once_with_one() {
        assert_eq!(close_action(false, false), Close::Quit);
        assert_eq!(close_action(false, true), Close::Quit);
        assert_eq!(close_action(true, false), Close::Notice);
        assert_eq!(close_action(true, true), Close::Hide);
    }

    #[test]
    fn a_window_on_a_connected_monitor_is_reachable() {
        assert!(reachable(window(100, 100), &[MAIN]));
        assert!(reachable(window(-1500, 300), &[MAIN, LEFT]));
        // Mostly off the right edge, but 200 px of title bar remain.
        assert!(reachable(window(1720, 400), &[MAIN]));
        // Windows puts a maximised window's frame a few pixels off screen.
        assert!(reachable(
            Rect {
                x: -8,
                y: -8,
                width: 1936,
                height: 1096
            },
            &[MAIN]
        ));
    }

    #[test]
    fn a_window_whose_monitor_is_gone_or_whose_title_bar_is_hidden_is_not() {
        assert!(!reachable(window(-1500, 300), &[MAIN]));
        assert!(!reachable(window(3000, 100), &[MAIN]));
        // The title bar is above the top of the screen.
        assert!(!reachable(window(100, -600), &[MAIN]));
        // Only a 20 px sliver at the right edge.
        assert!(!reachable(window(1900, 100), &[MAIN]));
        assert!(!reachable(window(100, 100), &[]));
    }

    #[test]
    fn centring_puts_the_window_in_the_middle_of_the_monitor() {
        assert_eq!(centred(MAIN, 960, 640), (480, 220));
        assert_eq!(centred(LEFT, 960, 640), (-2560 + 800, -200 + 400));
        assert_eq!(
            centred(MAIN, 4000, 3000),
            (0, 0),
            "a larger window starts at the corner"
        );
    }
}
