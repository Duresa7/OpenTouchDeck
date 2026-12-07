//! The window's life: where it opens, what closing it does, and the handle that opens it again.
use crate::{
    AppWindow,
    prefs::{FlavorPrefs, Placement, Prefs},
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
/// Tells a secondary window that Settings › General › Theme changed.
#[cfg(any(windows, test))]
type AppearanceHook = Box<dyn Fn(crate::prefs::Appearance)>;

/// What `Presence` says to tell the window's listeners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Report {
    Unavailable,
    Available,
}

/// Off Windows: whether the window is out of sight, from what the platform says and from what the
/// app did, so each minimise or cover reports `unavailable` once and each restore `available` once.
/// Windows reports its restore as a move instead (in `shown`), so there nothing acts on it.
#[derive(Debug, Default)]
struct Presence {
    /// Hidden to the tray.
    hidden: bool,
    minimized: bool,
    /// Covered completely, or on another desktop.
    occluded: bool,
    /// The last thing the listeners heard was `unavailable`.
    told_away: bool,
}
impl Presence {
    fn away(&self) -> bool {
        self.hidden || self.minimized || self.occluded
    }

    /// The platform's view after one of its window events. `None` is something it can't tell,
    /// such as whether a Wayland window is minimised, or a part the event didn't cover.
    fn seen(&mut self, minimized: Option<bool>, occluded: Option<bool>) {
        // A window reported visible isn't minimised. An X11 window manager can say it's
        // visible before it clears its hidden state, and a stale "minimised" then would
        // report the window gone just after a reveal.
        let minimized = minimized.filter(|&minimized| !(minimized && occluded == Some(false)));
        if let Some(minimized) = minimized {
            self.minimized = minimized;
        }
        if let Some(occluded) = occluded {
            self.occluded = occluded;
        }
    }

    /// Whether `report` has news.
    fn due(&self) -> bool {
        self.away() != self.told_away
    }

    /// What to tell the listeners now, or `None` when they already know. The events of one
    /// restore, such as a resize and an end of occlusion, report once between them.
    fn report(&mut self) -> Option<Report> {
        let away = self.away();
        (away != self.told_away).then(|| {
            self.told_away = away;
            if away {
                Report::Unavailable
            } else {
                Report::Available
            }
        })
    }

    /// The window went to the tray. Returns whether that's news, so `unavailable` fires only
    /// when a minimise or a cover hasn't fired it already.
    fn hidden(&mut self) -> bool {
        self.hidden = true;
        !std::mem::replace(&mut self.told_away, true)
    }

    /// `show` or `focus` has just reported the window available and on screen, so the
    /// platform's own events for that restore have nothing left to report.
    fn shown(&mut self) {
        *self = Self::default();
    }
}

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
    #[cfg(any(windows, test))]
    appearance_changed: RefCell<Option<AppearanceHook>>,
    /// Off Windows, what the platform last said about the window being out of sight.
    presence: RefCell<Presence>,
    /// Reports a `presence` change once the event behind it is done, so the listeners see
    /// Slint's minimised state already updated, and the events of one restore report once.
    settle: Timer,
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

    /// The window went to the tray. Off Windows a minimise or cover may have reported it
    /// unavailable already; Windows reports it every time, as before.
    fn hidden(&self) {
        let news = self.presence.borrow_mut().hidden();
        if cfg!(windows) || news {
            self.unavailable();
        }
    }

    /// Off Windows: one of the platform's window events said whether the window is minimised
    /// or covered. A change is reported once that event is done.
    fn seen(self: &Rc<Self>, minimized: Option<bool>, occluded: Option<bool>) {
        let mut presence = self.presence.borrow_mut();
        presence.seen(minimized, occluded);
        if !presence.due() {
            return;
        }
        drop(presence);
        let state = Rc::downgrade(self);
        self.settle
            .start(TimerMode::SingleShot, Duration::ZERO, move || {
                if let Some(state) = state.upgrade() {
                    state.settled();
                }
            });
    }

    fn settled(&self) {
        let report = self.presence.borrow_mut().report();
        match report {
            Some(Report::Unavailable) => self.unavailable(),
            Some(Report::Available) => self.available(),
            None => {}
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

    /// Called when the user changes Settings › General › Theme, so secondary windows follow it.
    #[cfg(any(windows, test))]
    pub(crate) fn on_appearance(&self, callback: impl Fn(crate::prefs::Appearance) + 'static) {
        self.appearance_changed.replace(Some(Box::new(callback)));
    }

    pub(crate) fn set_appearance(&self, appearance: crate::prefs::Appearance) {
        self.prefs.borrow_mut().value.appearance = appearance;
        self.save();
        #[cfg(any(windows, test))]
        if let Some(callback) = self.appearance_changed.borrow().as_ref() {
            callback(appearance);
        }
    }

    pub(crate) fn flavor(&self) -> FlavorPrefs {
        self.prefs.borrow().value.flavor
    }

    pub(crate) fn set_flavor(&self, flavor: FlavorPrefs) {
        self.prefs.borrow_mut().value.flavor = flavor;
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
        #[cfg(any(windows, test))]
        appearance_changed: Default::default(),
        presence: Default::default(),
        settle: Timer::default(),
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
        // Windows or Restart Manager is closing the app: an uninstall or update waits for it.
        let close_to_tray = on_close.close_to_tray && !session_ending();
        match close_action(close_to_tray, shown) {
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
                on_close.hidden();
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
            keep.hidden();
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
    #[cfg(windows)]
    {
        let quitting = Rc::downgrade(state);
        let ui = ui.as_weak();
        crate::session_end::watch(window, move || {
            if let (Some(state), Some(ui)) = (quitting.upgrade(), ui.upgrade()) {
                state.remember(ui.window());
                state.save();
                state.quit();
            }
        });
    }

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
        // Off Windows a restore from the taskbar or the window manager arrives as these, which
        // Slint also reads its minimised state from; Windows sends a move, handled below.
        if !cfg!(windows)
            && let Some(state) = weak.upgrade()
        {
            let occluded = match event {
                winit::event::WindowEvent::Occluded(occluded) => Some(*occluded),
                _ => None,
            };
            if occluded.is_some() || matches!(event, winit::event::WindowEvent::Resized(_)) {
                let minimized = window
                    .with_winit_window(|window| window.is_minimized())
                    .flatten();
                state.seen(minimized, occluded);
            }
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

fn session_ending() -> bool {
    #[cfg(windows)]
    return crate::session_end::ending();
    #[cfg(not(windows))]
    false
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
        state.presence.borrow_mut().shown();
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
        // Elsewhere it's reported here, since Wayland sends nothing for it; `Presence` drops
        // what X11 and macOS send for the same restore.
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
    fn a_minimise_and_a_restore_from_the_window_manager_each_report_once() {
        let mut presence = Presence::default();
        assert_eq!(presence.report(), None, "a window starts on screen");

        // X11 and macOS: the minimise arrives as a resize and as an occlusion.
        presence.seen(Some(true), None);
        assert_eq!(presence.report(), Some(Report::Unavailable));
        presence.seen(Some(true), Some(true));
        assert_eq!(presence.report(), None, "the same minimise again");

        // The restore arrives as a resize and as the end of the occlusion.
        presence.seen(Some(false), None);
        assert_eq!(presence.report(), None, "still covered");
        presence.seen(Some(false), Some(false));
        assert_eq!(presence.report(), Some(Report::Available));
        presence.seen(Some(false), Some(false));
        assert_eq!(presence.report(), None, "the same restore again");
    }

    #[test]
    fn a_window_uncovered_by_another_is_available_again() {
        let mut presence = Presence::default();
        presence.seen(Some(false), Some(true));
        assert_eq!(presence.report(), Some(Report::Unavailable));
        presence.seen(Some(false), Some(false));
        assert_eq!(presence.report(), Some(Report::Available));
    }

    #[test]
    fn what_a_platform_cannot_tell_changes_nothing() {
        // Wayland can't tell a window it's minimised.
        let mut presence = Presence::default();
        presence.seen(None, None);
        assert_eq!(presence.report(), None);
        presence.seen(Some(true), None);
        presence.seen(None, None);
        assert_eq!(presence.report(), Some(Report::Unavailable));
    }

    #[test]
    fn a_restore_shown_from_the_tray_is_not_reported_again_by_the_platform() {
        let mut presence = Presence::default();
        presence.seen(Some(true), Some(true));
        assert_eq!(presence.report(), Some(Report::Unavailable));

        // `focus` restores it and reports it available itself.
        presence.shown();
        // Then the window manager's events for that restore arrive.
        presence.seen(Some(false), None);
        presence.seen(Some(false), Some(false));
        assert!(!presence.due());
        assert_eq!(presence.report(), None);
    }

    #[test]
    fn hiding_to_the_tray_is_news_only_while_the_window_was_on_screen() {
        let mut on_screen = Presence::default();
        assert!(on_screen.hidden());
        // macOS then reports the hidden window occluded.
        on_screen.seen(None, Some(true));
        assert_eq!(on_screen.report(), None);

        let mut minimised = Presence::default();
        minimised.seen(Some(true), None);
        assert_eq!(minimised.report(), Some(Report::Unavailable));
        assert!(!minimised.hidden(), "the minimise reported it already");
        assert_eq!(minimised.report(), None);
    }

    /// Each report the listeners heard, and whether the window was still minimised then.
    type Heard = Rc<RefCell<Vec<(Report, bool)>>>;

    /// A window on the testing backend whose state records each report it makes.
    fn reported(dir: &std::path::Path) -> (AppWindow, Rc<State>, Heard) {
        crate::ui_tests::init();
        let ui = AppWindow::new().unwrap();
        let state = attach(&ui, Prefs::load(dir), true);
        let log = Rc::new(RefCell::new(Vec::new()));
        for report in [Report::Unavailable, Report::Available] {
            let (record, weak) = (log.clone(), ui.as_weak());
            let callback = move || {
                let minimized = weak.upgrade().unwrap().window().is_minimized();
                record.borrow_mut().push((report, minimized));
            };
            match report {
                Report::Unavailable => state.on_unavailable(callback),
                Report::Available => state.on_available(callback),
            }
        }
        (ui, state, log)
    }

    /// The platform minimises the window: its event reaches the hook first, then Slint updates
    /// its own minimised state, then the loop runs timers.
    fn platform_minimises(ui: &AppWindow, state: &Rc<State>) {
        state.seen(Some(true), None);
        ui.window().set_minimized(true);
        slint::platform::update_timers_and_animations();
    }

    #[test]
    fn a_window_restored_from_the_taskbar_is_available_once_slint_sees_it_restored() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, state, log) = reported(dir.path());
        ui.show().unwrap();
        platform_minimises(&ui, &state);

        // The restore arrives as a resize and the end of an occlusion, then Slint catches up.
        state.seen(Some(false), None);
        state.seen(Some(false), Some(false));
        ui.window().set_minimized(false);
        slint::platform::update_timers_and_animations();

        // The editor's refresh reads Slint's minimised state, so it must be current by then.
        assert_eq!(
            *log.borrow(),
            [(Report::Unavailable, true), (Report::Available, false)]
        );
    }

    #[test]
    fn a_minimised_window_revealed_from_the_tray_is_available_once() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, state, log) = reported(dir.path());
        ui.show().unwrap();
        platform_minimises(&ui, &state);

        reveal(&ui);
        // Then the window manager's events for that restore.
        state.seen(Some(false), None);
        state.seen(Some(false), Some(false));
        slint::platform::update_timers_and_animations();

        // Windows reports it from `show`, still minimised, and later from the move event.
        let shown = cfg!(windows);
        assert_eq!(
            *log.borrow(),
            [(Report::Unavailable, true), (Report::Available, shown)]
        );
    }

    #[test]
    fn hiding_a_minimised_window_to_the_tray_reports_unavailable_once_off_windows() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, state, log) = reported(dir.path());
        ui.show().unwrap();
        platform_minimises(&ui, &state);

        ui.invoke_keep_running();
        // macOS reports the hidden window occluded.
        state.seen(None, Some(true));
        slint::platform::update_timers_and_animations();
        reveal(&ui);
        state.seen(Some(false), Some(false));
        slint::platform::update_timers_and_animations();

        let mut expected = vec![(Report::Unavailable, true)];
        // Windows reports each hide to the tray, as before.
        if cfg!(windows) {
            expected.push((Report::Unavailable, true));
        }
        expected.push((Report::Available, cfg!(windows)));
        assert_eq!(*log.borrow(), expected);
    }

    #[test]
    fn hiding_a_window_on_screen_to_the_tray_reports_unavailable_then_available_on_reveal() {
        let dir = tempfile::tempdir().unwrap();
        let (ui, state, log) = reported(dir.path());
        ui.show().unwrap();
        ui.invoke_keep_running();
        slint::platform::update_timers_and_animations();
        reveal(&ui);
        state.seen(Some(false), Some(false));
        slint::platform::update_timers_and_animations();
        assert_eq!(
            *log.borrow(),
            [(Report::Unavailable, false), (Report::Available, false)]
        );
    }

    #[test]
    fn a_stale_minimised_state_beside_a_visible_window_is_ignored() {
        let mut presence = Presence::default();
        // An X11 window manager says the revealed window is visible before it clears "hidden".
        presence.seen(Some(true), Some(false));
        assert_eq!(presence.report(), None);
        // Without the visibility, a minimise still counts.
        presence.seen(Some(true), None);
        assert_eq!(presence.report(), Some(Report::Unavailable));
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

    #[test]
    fn set_appearance_notifies_secondary_window_listeners() {
        use crate::prefs::Appearance;
        crate::ui_tests::init();
        let dir = tempfile::tempdir().unwrap();
        let ui = AppWindow::new().unwrap();
        let state = attach(&ui, Prefs::load(dir.path()), false);
        let seen = Rc::new(RefCell::new(Vec::new()));
        let record = seen.clone();
        state.on_appearance(move |appearance| record.borrow_mut().push(appearance));
        state.set_appearance(Appearance::Light);
        state.set_appearance(Appearance::Dark);
        state.set_appearance(Appearance::System);
        assert_eq!(
            *seen.borrow(),
            [Appearance::Light, Appearance::Dark, Appearance::System]
        );
    }
}
