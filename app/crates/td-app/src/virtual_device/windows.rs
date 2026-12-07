use super::{
    Handle,
    control_state::{
        CaptureLoss, Controls, PrimaryTouch, TouchPhase, TouchStep, can_take_foreground, overlaps,
        restore_focus,
    },
    floating::{Hit, floating_hit, minimum_size, place_on_screen},
    images::Images,
    render,
};
use crate::{AppWindow, Opener, VirtualWindow, window as main_window};
use slint::{
    ComponentHandle, LogicalPosition, PhysicalSize,
    winit_030::{
        EventResult, WinitWindowAccessor,
        winit::{
            event::{Touch, TouchPhase as WinitTouchPhase, WindowEvent as WinitEvent},
            platform::windows::WindowAttributesExtWindows,
            raw_window_handle::{HasWindowHandle, RawWindowHandle},
            window::{WindowAttributes, WindowLevel},
        },
    },
};
use std::{
    cell::{Cell, RefCell},
    error::Error,
    rc::Rc,
    sync::Arc,
    time::Duration,
};
use td_companion::{
    actions::Actions,
    devices::{VirtualDeviceError, VirtualDisplayState, VirtualMonitor},
};
use td_core::settings::FloatingBounds;
use td_host::monitors::RectPx;
use td_virtual::Deck;
use tokio::{
    sync::{mpsc, watch},
    task::{JoinError, JoinSet},
};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{
            DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmGetWindowAttribute,
            DwmSetWindowAttribute,
        },
        Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
            MONITORINFO, MonitorFromPoint, MonitorFromWindow, ScreenToClient,
        },
    },
    UI::{
        Input::KeyboardAndMouse::{IsWindowEnabled, SetActiveWindow},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    static CREATING: Cell<Option<bool>> = const { Cell::new(None) };
}

struct EdgeFallback {
    offset: u16,
    show_handle: bool,
}

// The band starts at the physical edge, and the touch handle ships for when Windows keeps
// a swipe that starts there for its own edge gesture.
const EDGE_FALLBACK: EdgeFallback = EdgeFallback {
    offset: 0,
    show_handle: true,
};
const CONTROLS_TIMEOUT: Duration = Duration::from_secs(8);
const HINT_TIMEOUT: Duration = Duration::from_secs(4);
const TABLET_DISABLE_PRESSANDHOLD: usize = 1;

/// Prints a trace line for the native Windows checks, in mock builds with
/// `TOUCHDECK_NATIVE_PROBE` set. Release builds compile it out.
macro_rules! probe {
    ($($arg:tt)*) => {
        #[cfg(feature = "mock")]
        {
            if probing() {
                eprintln!($($arg)*);
            }
        }
    };
}

#[cfg(feature = "mock")]
fn probing() -> bool {
    static PROBING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBING.get_or_init(|| std::env::var_os("TOUCHDECK_NATIVE_PROBE").is_some())
}

pub(crate) fn creating() -> bool {
    CREATING.get().is_some()
}

pub(crate) fn inactive_attributes(attributes: WindowAttributes) -> WindowAttributes {
    attributes
        .with_active(false)
        .with_visible(false)
        .with_decorations(false)
        .with_resizable(CREATING.get().unwrap_or(false))
        .with_skip_taskbar(true)
        .with_window_level(WindowLevel::AlwaysOnTop)
}

pub(super) async fn run(
    companion: Handle,
    runtime: tokio::runtime::Handle,
    opener: Opener,
    actions: mpsc::Sender<WindowAction>,
    mut requests: mpsc::Receiver<WindowAction>,
) -> Result<(), Box<dyn Error>> {
    let mut displays = companion.virtual_devices().observe_display();
    let hidden = companion.virtual_devices().observe_hidden();
    let mut visibility = hidden.clone();
    let hint_shown = Rc::new(Cell::new(false));
    let appearance = Rc::new(Cell::new(slint::language::ColorScheme::Unknown));
    let mut window: Option<MonitorWindow> = None;
    let mut display_work = JoinSet::new();

    loop {
        let display = displays.borrow_and_update().clone();
        if let Some(target) = display.target() {
            let result = match window.as_mut() {
                Some(current) if current.target.same_floating_window(target) => {
                    current.update_floating(&runtime, target).await
                }
                Some(current) if current.target.same_session(target) => {
                    current.update_monitor(target)
                }
                _ => {
                    drop(window.take());
                    MonitorWindow::open(
                        &companion,
                        &runtime,
                        &displays,
                        WindowOptions {
                            hidden: hidden.clone(),
                            displays: displays.clone(),
                            hint_shown: hint_shown.clone(),
                            appearance: appearance.clone(),
                            opener: opener.clone(),
                            actions: actions.clone(),
                        },
                        target,
                    )
                    .await
                    .map(|opened| window = Some(opened))
                }
            };
            if let Err(error) = result {
                window = None;
                if !matches!(
                    error.downcast_ref::<VirtualDeviceError>(),
                    Some(VirtualDeviceError::DisplayChanged | VirtualDeviceError::NotConfigured)
                ) {
                    eprintln!("Open TouchDeck: Virtual Device: {error}");
                    let handle = companion.clone();
                    let target = target.clone();
                    if let Err(error) = runtime
                        .spawn_blocking(move || handle.virtual_devices().display_lost(&target))
                        .await
                    {
                        eprintln!(
                            "Open TouchDeck: Virtual Device: display_lost task failed: {error}"
                        );
                    }
                }
            }
        } else {
            window = None;
        }

        while let Some(current) = window.as_mut() {
            tokio::select! {
                biased;
                changed = displays.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    break;
                }
                updated = visibility.changed() => {
                    if updated.is_err() {
                        return Ok(());
                    }
                    current.placement.refresh_visibility(current.hwnd);
                }
                Some((target, bounds)) = current.saves.recv(), if display_work.is_empty() => {
                    let handle = companion.clone();
                    display_work.spawn_blocking_on(move || {
                        handle.virtual_devices().save_floating_bounds(&target, bounds)
                    }, &runtime);
                }
                Some(result) = display_work.join_next(), if !display_work.is_empty() => {
                    report_change(result);
                }
                Some(action) = requests.recv(), if display_work.is_empty() => {
                    perform_action(
                        &companion,
                        &runtime,
                        Some(current),
                        &appearance,
                        action,
                        &mut display_work,
                    );
                }
                updated = current.views.changed() => {
                    if updated.is_err() {
                        window = None;
                        break;
                    }
                    let view = current.views.borrow_and_update().clone();
                    current.update_view(&view);
                }
            }
        }
        if window.is_none() {
            loop {
                tokio::select! {
                    updated = displays.changed() => {
                        if updated.is_err() {
                            return Ok(());
                        }
                        break;
                    }
                    Some(result) = display_work.join_next(), if !display_work.is_empty() => {
                        report_change(result);
                    }
                    Some(action) = requests.recv(), if display_work.is_empty() => {
                        perform_action(
                            &companion,
                            &runtime,
                            None,
                            &appearance,
                            action,
                            &mut display_work,
                        );
                    }
                }
            }
        }
    }
}

pub(super) enum WindowAction {
    OpenApp(slint::Weak<AppWindow>),
    /// The main window came back from minimised or moved: re-check Open app's cover.
    RecheckCover(slint::Weak<AppWindow>),
    /// The app's Theme preference changed, so theme-aware Live tiles follow it.
    SetAppearance(slint::language::ColorScheme),
    Change(td_companion::devices::DeviceId, DisplayAction),
}

#[derive(Clone, Copy)]
pub(super) enum DisplayAction {
    Float,
    FullScreen,
    Hide,
}

pub(super) fn send_action(sender: &mpsc::Sender<WindowAction>, action: WindowAction) {
    if let Err(error) = sender.try_send(action) {
        eprintln!("Open TouchDeck: couldn't queue the window action: {error}");
    }
}

fn perform_action(
    companion: &Handle,
    runtime: &tokio::runtime::Handle,
    current: Option<&MonitorWindow>,
    appearance: &Cell<slint::language::ColorScheme>,
    action: WindowAction,
    changes: &mut JoinSet<Result<(), VirtualDeviceError>>,
) {
    match action {
        WindowAction::SetAppearance(scheme) => {
            appearance.set(scheme);
            if let Some(current) = current {
                current.ui.set_appearance(scheme);
            }
        }
        WindowAction::Change(id, action) => {
            let handle = companion.clone();
            // JoinSet owns pending work. Once started, the blocking settings change runs
            // to completion under the Companion's configuration lock.
            changes.spawn_blocking_on(
                move || {
                    let devices = handle.virtual_devices();
                    match action {
                        DisplayAction::Float => devices.float(id.as_str()).map(|_| ()),
                        DisplayAction::FullScreen => devices.full_screen(id.as_str()).map(|_| ()),
                        DisplayAction::Hide => devices.set_hidden_for(id.as_str(), true),
                    }
                },
                runtime,
            );
        }
        WindowAction::RecheckCover(weak) => {
            if let Some(ui) = weak.upgrade() {
                recheck_cover(companion, current, &ui);
            }
        }
        WindowAction::OpenApp(weak) => {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            main_window::restore_reveal(&ui, !ui.window().is_visible());
            let bounds = app_bounds(&ui, true);
            if let Some(current) = current
                && !current.placement.floating
                && !current.placement.hidden()
                && bounds.is_some_and(|bounds| overlaps(bounds, current.target.bounds_px()))
            {
                companion
                    .virtual_devices()
                    .cover_by_main_window(&current.target.device_id);
                current.placement.close_controls(current.hwnd, false);
                current.placement.refresh_visibility(current.hwnd);
            }
            if main_window::show(&ui) {
                main_window::focus(&ui);
            }
            if let Some(current) = current {
                // The main window takes the focus, so the app that had it before the controls
                // opened doesn't get it back.
                current.placement.close_controls(current.hwnd, false);
                release_foreground(current.hwnd, HWND::default());
            }
        }
    }
}

fn recheck_cover(companion: &Handle, current: Option<&MonitorWindow>, ui: &AppWindow) {
    let Some(current) = current.filter(|current| !current.placement.floating) else {
        return;
    };
    if !ui.window().is_visible() {
        return;
    }
    if let Some(bounds) = app_bounds(ui, false) {
        companion.virtual_devices().recheck_main_window_cover(
            &current.target.device_id,
            overlaps(bounds, current.target.bounds_px()),
        );
    }
}

fn report_change(result: Result<Result<(), VirtualDeviceError>, JoinError>) {
    match result {
        Ok(Ok(()) | Err(VirtualDeviceError::NotConfigured)) => {}
        Ok(Err(error)) => eprintln!("Open TouchDeck: couldn't change the Virtual Device: {error}"),
        Err(error) => eprintln!("Open TouchDeck: Virtual Device action failed: {error}"),
    }
}

/// The main window's bounds. With `restore`, a minimised window is first restored without
/// activating it; without, a minimised window has none.
fn app_bounds(ui: &AppWindow, restore: bool) -> Option<RectPx> {
    ui.window()
        .with_winit_window(|window| {
            let raw = window.window_handle().ok()?.as_raw();
            let RawWindowHandle::Win32(raw) = raw else {
                return None;
            };
            let hwnd = HWND(raw.hwnd.get() as *mut _);
            // SAFETY: The live main window is owned by this UI thread. Restore its actual
            // bounds without activating it while the deck may still cover that monitor.
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    if !restore {
                        return None;
                    }
                    let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                }
            }
            window_rect(hwnd).ok()
        })
        .flatten()
}

struct WindowOptions {
    hidden: watch::Receiver<bool>,
    displays: watch::Receiver<VirtualDisplayState>,
    hint_shown: Rc<Cell<bool>>,
    appearance: Rc<Cell<slint::language::ColorScheme>>,
    opener: Opener,
    actions: mpsc::Sender<WindowAction>,
}

struct MonitorWindow {
    ui: VirtualWindow,
    hwnd: HWND,
    placement: Rc<Placement>,
    target: VirtualMonitor,
    views: watch::Receiver<Arc<td_virtual::View>>,
    saves: mpsc::UnboundedReceiver<(VirtualMonitor, FloatingBounds)>,
    images: Images,
    view_stamp: ViewStamp,
    #[cfg(feature = "mock")]
    _snapshots: Option<[slint::Timer; 2]>,
}

impl MonitorWindow {
    async fn open(
        companion: &Handle,
        runtime: &tokio::runtime::Handle,
        displays: &watch::Receiver<VirtualDisplayState>,
        options: WindowOptions,
        target: &VirtualMonitor,
    ) -> Result<Self, Box<dyn Error>> {
        let floating = target.floating_monitors().is_some();
        let ui = CREATING.with(|creating| {
            creating.set(Some(floating));
            let ui = VirtualWindow::new();
            creating.set(None);
            ui
        })?;
        ui.set_floating(floating);
        ui.set_can_full_screen(target.can_full_screen());
        ui.set_show_handle(!floating && EDGE_FALLBACK.show_handle);
        let scheme = options.appearance.get();
        if scheme != slint::language::ColorScheme::Unknown {
            ui.set_appearance(scheme);
        }
        crate::look::apply_virtual(&ui);
        #[cfg(feature = "trace-frames")]
        crate::frame_trace::attach(ui.window(), "deck");
        let window = ui.window().winit_window().await?;
        let bounds = if floating {
            let primary_scale = window
                .primary_monitor()
                .map_or_else(|| window.scale_factor(), |monitor| monitor.scale_factor());
            let work = work_areas(target, primary_scale)?;
            let stored = target.saved_floating_bounds(true).map(saved_rect);
            let placed = place_on_screen(stored, &work);
            let sized = window_bounds(placed);
            if placed == sized {
                placed
            } else {
                place_on_screen(Some(sized), &work)
            }
        } else {
            window_bounds(target.bounds_px())
        };
        ui.window().set_size(PhysicalSize::new(bounds.w, bounds.h));
        let RawWindowHandle::Win32(raw) = window.window_handle()?.as_raw() else {
            return Err("The Virtual Device needs a Win32 window.".into());
        };
        let hwnd = HWND(raw.hwnd.get() as *mut _);
        let (save, saves) = mpsc::unbounded_channel();
        let placement = Rc::new(Placement {
            actions: companion.actions().clone(),
            companion: companion.clone(),
            bounds: Cell::new(bounds),
            repin_message: register_message(windows::core::w!(
                "io.github.duresa7.touchdeck.VirtualDevice.Repin"
            ))?,
            capture_message: register_message(windows::core::w!(
                "io.github.duresa7.touchdeck.VirtualDevice.CheckCapture"
            ))?,
            floating,
            target: RefCell::new(target.clone()),
            ui: ui.as_weak(),
            drag_origin: Cell::new(None),
            reported_size: Cell::new(None),
            save,
            hidden: options.hidden,
            displays: options.displays,
            linked: Cell::new(false),
            hint_shown: options.hint_shown,
            hint_timer: slint::Timer::default(),
            controls: RefCell::default(),
            controls_timer: slint::Timer::default(),
            capture: RefCell::default(),
            touch: RefCell::default(),
        });
        subclass(hwnd, &placement)?;
        let weak = Rc::downgrade(&placement);
        ui.window().on_winit_window_event(move |window, event| {
            if let (Some(placement), WinitEvent::Touch(touch)) = (weak.upgrade(), event) {
                placement.touch(hwnd, window, touch);
                EventResult::PreventDefault
            } else {
                EventResult::Propagate
            }
        });
        pin(hwnd, bounds, SWP_FRAMECHANGED)?;
        let size = if floating {
            let (w, h) = client_size(hwnd)?;
            Some((w, h))
        } else {
            None
        };
        let link = link_window(companion, runtime, target, size).await?;
        let (current, views, images, view_stamp) = finish_link(link, |deck| {
            let current = displays
                .borrow()
                .target()
                .filter(|current| current.same_session(target))
                .cloned()
                .ok_or(VirtualDeviceError::DisplayChanged)?;
            let bounds = if floating {
                bounds
            } else {
                window_bounds(current.bounds_px())
            };
            placement.bounds.set(bounds);
            placement.reported_size.set(size);
            pin(hwnd, bounds, SET_WINDOW_POS_FLAGS::default())?;
            ui.set_can_full_screen(current.can_full_screen());
            bind_input(&ui, &deck, &placement, hwnd);
            bind_controls(&ui, &placement, hwnd, options.actions, options.opener);
            if floating {
                placement.report_size(hwnd, false);
            }
            let mut views = deck.subscribe_view();
            let images = Images::new(&ui, deck, runtime.clone())?;
            let first = views.borrow_and_update().clone();
            render(&ui, &first);
            images.update(&first);
            placement.linked.set(true);
            placement.sync_visibility(hwnd)?;
            Ok((current, views, images, ViewStamp::from(first.as_ref())))
        })?;
        #[cfg(feature = "mock")]
        let snapshots = super::snapshot::watch(&ui);
        Ok(Self {
            ui,
            hwnd,
            placement,
            target: current,
            views,
            saves,
            images,
            view_stamp,
            #[cfg(feature = "mock")]
            _snapshots: snapshots,
        })
    }

    fn pin(&self, bounds: RectPx) -> windows::core::Result<()> {
        self.placement.bounds.set(bounds);
        pin(self.hwnd, bounds, SET_WINDOW_POS_FLAGS::default())
    }

    fn update_monitor(&mut self, target: &VirtualMonitor) -> Result<(), Box<dyn Error>> {
        self.pin(window_bounds(target.bounds_px()))?;
        self.target = target.clone();
        self.placement.sync_visibility(self.hwnd)?;
        Ok(())
    }

    async fn update_floating(
        &mut self,
        runtime: &tokio::runtime::Handle,
        target: &VirtualMonitor,
    ) -> Result<(), Box<dyn Error>> {
        self.ui.set_can_full_screen(target.can_full_screen());
        self.placement.target.replace(target.clone());
        self.placement.sync_visibility(self.hwnd)?;
        if self.target.floating_monitors() != target.floating_monitors()
            && self.placement.drag_origin.get().is_none()
        {
            let work = work_areas(target, f64::from(self.ui.window().scale_factor()))?;
            let bounds = window_rect(self.hwnd)?;
            let saved = if self.target.same_floating_setup(target) {
                None
            } else {
                target.saved_floating_bounds(false).map(saved_rect)
            };
            let on_screen = place_on_screen(saved.or(Some(bounds)), &work);
            if on_screen != bounds {
                self.pin(on_screen)?;
                self.placement.report_size(self.hwnd, false);
            }
        }
        if !self.target.same_session(target) {
            self.placement.cancel_press(self.hwnd);
            let bounds = target.bounds_px();
            let deck = link_window(
                &self.placement.companion,
                runtime,
                target,
                Some((bounds.w, bounds.h)),
            )
            .await??;
            bind_input(&self.ui, &deck, &self.placement, self.hwnd);
            self.views = deck.subscribe_view();
            self.images = Images::new(&self.ui, deck, runtime.clone())?;
            let view = self.views.borrow_and_update().clone();
            self.view_stamp = ViewStamp::from(view.as_ref());
            render(&self.ui, &view);
            self.images.update(&view);
        }
        self.target = target.clone();
        self.placement.sync_visibility(self.hwnd)?;
        Ok(())
    }

    fn update_view(&mut self, view: &td_virtual::View) {
        let old = self.view_stamp;
        let next = ViewStamp::from(view);
        if old.page != next.page || old.layout != next.layout {
            self.placement.cancel_press(self.hwnd);
        } else if old.controls != next.controls {
            self.placement.open_controls(self.hwnd);
        }
        self.view_stamp = next;
        render(&self.ui, view);
        self.images.update(view);
    }
}

impl Drop for MonitorWindow {
    fn drop(&mut self) {
        self.placement.linked.set(false);
        self.placement.cancel_press(self.hwnd);
        let _ = self.ui.hide();
    }
}

#[derive(Clone, Copy)]
struct ViewStamp {
    page: usize,
    layout: u32,
    controls: u32,
}

impl From<&td_virtual::View> for ViewStamp {
    fn from(view: &td_virtual::View) -> Self {
        Self {
            page: view.page.index,
            layout: view.page.layout_generation,
            controls: view.controls,
        }
    }
}

fn window_bounds(bounds: RectPx) -> RectPx {
    #[cfg(feature = "mock")]
    let bounds = super::snapshot::sized(bounds);
    bounds
}

async fn link_window(
    companion: &Handle,
    runtime: &tokio::runtime::Handle,
    target: &VirtualMonitor,
    client: Option<(u32, u32)>,
) -> Result<Result<Deck, VirtualDeviceError>, tokio::task::JoinError> {
    let handle = companion.clone();
    let target = target.clone();
    runtime
        .spawn_blocking(move || {
            let devices = handle.virtual_devices();
            if let Some((w, h)) = client {
                devices.floating_ready(&target, w, h)
            } else {
                #[cfg(feature = "mock")]
                let target = {
                    let bounds = window_bounds(target.bounds_px());
                    target.with_mock_size(bounds.w, bounds.h)
                };
                devices.display_ready(&target)
            }
        })
        .await
}

fn finish_link<T>(
    link: Result<Deck, VirtualDeviceError>,
    ready: impl FnOnce(Deck) -> Result<T, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    ready(link?)
}

fn show_if_visible(ui: &VirtualWindow, hidden: bool) -> Result<bool, slint::PlatformError> {
    if hidden || ui.window().is_visible() {
        return Ok(false);
    }
    ui.show()?;
    Ok(true)
}

fn bind_input(ui: &VirtualWindow, deck: &Deck, placement: &Rc<Placement>, hwnd: HWND) {
    deck.set_edge_swipe(!placement.floating);
    deck.set_edge_swipe_offset(EDGE_FALLBACK.offset);
    let screen = deck.view().screen;
    let position = move |x: f32, y: f32| {
        (
            (x * f32::from(screen.w)).floor() as i32,
            (y * f32::from(screen.h)).floor() as i32,
        )
    };
    let active = Rc::new(Cell::new(false));
    let weak = ui.as_weak();
    let pressed = deck.clone();
    let down = active.clone();
    ui.on_touch_down(move |x, y| {
        let deck_area = weak.upgrade().is_some_and(|ui| {
            let window = ui.window();
            let size = window.size().to_logical(window.scale_factor());
            let (w, h) = (f64::from(size.width), f64::from(size.height));
            !ui.get_floating()
                || floating_hit(f64::from(x) * w, f64::from(y) * h, w, h) == Hit::Deck
        });
        down.set(deck_area);
        if deck_area {
            let (x, y) = position(x, y);
            pressed.pointer_down(x, y);
        }
    });
    let moved = deck.clone();
    let dragging = active.clone();
    ui.on_touch_move(move |x, y| {
        if dragging.get() {
            let (x, y) = position(x, y);
            moved.pointer_move(x, y);
        }
    });
    let released = deck.clone();
    let up = active.clone();
    ui.on_touch_up(move |x, y| {
        if up.replace(false) {
            let (x, y) = position(x, y);
            released.pointer_up(x, y);
        }
    });
    let cancelled = deck.clone();
    let placement = Rc::downgrade(placement);
    ui.on_touch_cancel(move || {
        if active.replace(false) {
            cancelled.pointer_cancel();
        }
        if let Some(placement) = placement.upgrade() {
            placement.close_controls(hwnd, true);
        }
    });
}

fn bind_controls(
    ui: &VirtualWindow,
    placement: &Rc<Placement>,
    hwnd: HWND,
    actions: mpsc::Sender<WindowAction>,
    opener: Opener,
) {
    let weak = Rc::downgrade(placement);
    ui.on_controls_requested(move || {
        if let Some(placement) = weak.upgrade() {
            placement.open_controls(hwnd);
        }
    });
    let weak = Rc::downgrade(placement);
    ui.on_controls_dismissed(move || {
        if let Some(placement) = weak.upgrade() {
            placement.close_controls(hwnd, true);
        }
    });
    let weak = Rc::downgrade(placement);
    ui.on_controls_held(move |held| {
        if let Some(placement) = weak.upgrade() {
            let expired = placement.controls.borrow_mut().held(held);
            if expired {
                // The release can also choose a button in this event. Let its action run
                // first, including Open app which hands focus directly to the main window.
                let weak = Rc::downgrade(&placement);
                placement.controls_timer.start(
                    slint::TimerMode::SingleShot,
                    Duration::ZERO,
                    move || {
                        if let Some(placement) = weak.upgrade() {
                            placement.close_controls(hwnd, true);
                        }
                    },
                );
            }
        }
    });
    let weak = Rc::downgrade(placement);
    let change = move |action| {
        if let Some(placement) = weak.upgrade() {
            placement.close_controls(hwnd, true);
            let id = placement.target.borrow().device_id.clone();
            send_action(&actions, WindowAction::Change(id, action));
        }
    };
    let float = change.clone();
    ui.on_float_chosen(move || float(DisplayAction::Float));
    let full_screen = change.clone();
    ui.on_full_screen_chosen(move || full_screen(DisplayAction::FullScreen));
    ui.on_hide_chosen(move || change(DisplayAction::Hide));
    let weak = Rc::downgrade(placement);
    ui.on_open_app_chosen(move || {
        if weak.upgrade().is_some() {
            opener.open();
        }
    });
}

struct Placement {
    actions: Actions,
    companion: Handle,
    bounds: Cell<RectPx>,
    repin_message: u32,
    capture_message: u32,
    floating: bool,
    target: RefCell<VirtualMonitor>,
    ui: slint::Weak<VirtualWindow>,
    drag_origin: Cell<Option<RectPx>>,
    reported_size: Cell<Option<(u32, u32)>>,
    save: mpsc::UnboundedSender<(VirtualMonitor, FloatingBounds)>,
    hidden: watch::Receiver<bool>,
    displays: watch::Receiver<VirtualDisplayState>,
    linked: Cell<bool>,
    hint_shown: Rc<Cell<bool>>,
    hint_timer: slint::Timer,
    controls: RefCell<Controls<HWND>>,
    controls_timer: slint::Timer,
    capture: RefCell<CaptureLoss>,
    touch: RefCell<PrimaryTouch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Interruption {
    Mouse,
    All,
    Contact(u64),
}

fn interruption(message: u32, wparam: WPARAM, capture_changed_away: bool) -> Option<Interruption> {
    match message {
        WM_CANCELMODE => Some(Interruption::All),
        WM_CAPTURECHANGED if capture_changed_away => Some(Interruption::Mouse),
        WM_POINTERCAPTURECHANGED => Some(Interruption::Contact(pointer_id(wparam))),
        WM_POINTERDOWN | WM_POINTERUPDATE | WM_POINTERUP
            if (wparam.0 >> 16) & POINTER_MESSAGE_FLAG_CANCELED as usize != 0 =>
        {
            Some(Interruption::Contact(pointer_id(wparam)))
        }
        _ => None,
    }
}

/// The pointer ID in the low word, which winit also reports as the touch ID.
fn pointer_id(wparam: WPARAM) -> u64 {
    u16::try_from(wparam.0 & usize::from(u16::MAX)).map_or(0, u64::from)
}

fn register_message(name: windows::core::PCWSTR) -> windows::core::Result<u32> {
    // SAFETY: callers pass a static NUL-terminated UTF-16 string from `windows::core::w!`.
    let message = unsafe { RegisterWindowMessageW(name) };
    if message == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(message)
}

fn deck_ex_style(style: u32, controls_open: bool) -> u32 {
    let style = (style | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0;
    if controls_open {
        style & !WS_EX_NOACTIVATE.0
    } else {
        style | WS_EX_NOACTIVATE.0
    }
}

fn deck_style(style: u32, floating: bool) -> u32 {
    let style =
        style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0;
    if floating {
        style | WS_THICKFRAME.0
    } else {
        style
    }
}

fn subclass(hwnd: HWND, placement: &Rc<Placement>) -> windows::core::Result<()> {
    // SAFETY: hwnd is a live window owned by this UI thread. The installed subclass owns
    // the raw Rc until WM_NCDESTROY. Reclaim that reference here if installation fails.
    unsafe {
        let data = Rc::into_raw(placement.clone());
        if let Err(error) = SetWindowSubclass(hwnd, Some(deck_proc), 1, data as usize).ok() {
            drop(Rc::from_raw(data));
            return Err(error);
        }
    }
    // SAFETY: hwnd still belongs to this UI thread. The tablet property is a Win32 bitmask
    // in a HANDLE-sized value. The DWM attribute receives a live enum with its exact size.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, deck_ex_style(style, false) as i32);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            deck_style(style, placement.floating) as i32,
        );
        SetPropW(
            hwnd,
            windows::core::w!("MicrosoftTabletPenServiceProperty"),
            Some(windows::Win32::Foundation::HANDLE(
                TABLET_DISABLE_PRESSANDHOLD as *mut _,
            )),
        )?;
        if placement.floating {
            // Windows 10 doesn't support this attribute.
            let corners = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                std::ptr::from_ref(&corners).cast(),
                size_of_val(&corners) as u32,
            );
        }
    }
    Ok(())
}

fn pin(hwnd: HWND, bounds: RectPx, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
    // SAFETY: `hwnd` is a live window handle owned by this UI thread, and `HWND_TOPMOST` is a
    // valid Win32 sentinel handle.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            bounds.x,
            bounds.y,
            bounds.w as i32,
            bounds.h as i32,
            SWP_NOACTIVATE | flags,
        )
    }
}

fn window_rect(hwnd: HWND) -> windows::core::Result<RectPx> {
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is a live window handle owned by this UI thread and `&mut rect` is a valid
    // writable `RECT`.
    unsafe { GetWindowRect(hwnd, &mut rect)? };
    Ok(from_rect(rect))
}

fn client_size(hwnd: HWND) -> windows::core::Result<(u32, u32)> {
    let mut rect = RECT::default();
    // SAFETY: `hwnd` is a live window handle owned by this UI thread and `&mut rect` is a valid
    // writable `RECT`.
    unsafe { GetClientRect(hwnd, &mut rect)? };
    let rect = from_rect(rect);
    Ok((rect.w, rect.h))
}

fn from_rect(rect: RECT) -> RectPx {
    RectPx {
        x: rect.left,
        y: rect.top,
        w: rect.right.abs_diff(rect.left),
        h: rect.bottom.abs_diff(rect.top),
    }
}

fn saved_rect(bounds: FloatingBounds) -> RectPx {
    RectPx {
        x: bounds.x,
        y: bounds.y,
        w: bounds.width,
        h: bounds.height,
    }
}

fn work_area(monitor: HMONITOR) -> windows::core::Result<RectPx> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `monitor` is a valid `HMONITOR` from `MonitorFromPoint`/`MonitorFromWindow`, and
    // `&mut info` is a writable `MONITORINFO` with `cbSize` set to `size_of::<MONITORINFO>()`.
    unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
    Ok(from_rect(info.rcWork))
}

fn work_areas(
    target: &VirtualMonitor,
    fallback_scale: f64,
) -> windows::core::Result<Vec<(RectPx, f64)>> {
    let mut monitors: Vec<_> = target
        .floating_monitors()
        .into_iter()
        .flat_map(|snapshot| &snapshot.0)
        .filter(|monitor| monitor.work_px.w > 0 && monitor.work_px.h > 0)
        .collect();
    monitors.sort_by_key(|monitor| !monitor.primary);
    let mut work: Vec<_> = monitors
        .into_iter()
        .map(|monitor| (monitor.work_px, monitor.scale))
        .collect();
    if work.is_empty() {
        // SAFETY: `MonitorFromPoint` takes a value `POINT` and `MONITOR_DEFAULTTOPRIMARY` always
        // returns a valid `HMONITOR` for the primary monitor.
        let primary = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
        work.push((work_area(primary)?, fallback_scale));
    }
    Ok(work)
}

fn hit_test(hwnd: HWND, ui: &slint::Weak<VirtualWindow>, coords: LPARAM) -> Option<LRESULT> {
    let (w, h) = client_size(hwnd).ok()?;
    let mut point = POINT {
        x: i32::from(coords.0 as i16),
        y: i32::from((coords.0 >> 16) as i16),
    };
    // SAFETY: `hwnd` is the live window passed to `deck_proc` on the UI thread, and `&mut point`
    // is a valid writable `POINT`.
    unsafe { ScreenToClient(hwnd, &mut point).ok().ok()? };
    if point.x < 0 || point.y < 0 || point.x as u32 >= w || point.y as u32 >= h {
        return Some(LRESULT(HTNOWHERE as isize));
    }
    let scale = f64::from(ui.upgrade()?.window().scale_factor());
    let hit = floating_hit(
        f64::from(point.x) / scale,
        f64::from(point.y) / scale,
        f64::from(w) / scale,
        f64::from(h) / scale,
    );
    let code = match hit {
        Hit::Deck => HTCLIENT,
        Hit::Move => HTCAPTION,
        Hit::Left => HTLEFT,
        Hit::Right => HTRIGHT,
        Hit::Top => HTTOP,
        Hit::Bottom => HTBOTTOM,
        Hit::TopLeft => HTTOPLEFT,
        Hit::TopRight => HTTOPRIGHT,
        Hit::BottomLeft => HTBOTTOMLEFT,
        Hit::BottomRight => HTBOTTOMRIGHT,
    };
    Some(LRESULT(code as isize))
}

impl Placement {
    fn hidden(&self) -> bool {
        *self.hidden.borrow()
            || !self
                .displays
                .borrow()
                .target()
                .is_some_and(|target| target.same_session(&self.target.borrow()))
    }

    fn refresh_visibility(&self, hwnd: HWND) {
        if let Err(error) = self.sync_visibility(hwnd) {
            eprintln!("Open TouchDeck: couldn't update the Virtual Device visibility: {error}");
        }
    }

    fn sync_visibility(&self, hwnd: HWND) -> Result<(), slint::PlatformError> {
        let Some(ui) = self.ui.upgrade().filter(|_| self.linked.get()) else {
            return Ok(());
        };
        let hidden = self.hidden();
        if hidden {
            self.cancel_press(hwnd);
            self.hint_timer.stop();
            ui.set_hint_visible(false);
            if ui.window().is_visible() {
                ui.hide()?;
            }
        }
        if show_if_visible(&ui, hidden)? && !self.floating && !self.hint_shown.replace(true) {
            ui.set_hint_visible(true);
            let weak = self.ui.clone();
            self.hint_timer
                .start(slint::TimerMode::SingleShot, HINT_TIMEOUT, move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.set_hint_visible(false);
                    }
                });
        }
        Ok(())
    }

    fn open_controls(self: &Rc<Self>, hwnd: HWND) {
        let Some(ui) = self
            .ui
            .upgrade()
            .filter(|ui| ui.window().is_visible() && !self.hidden())
        else {
            return;
        };
        // SAFETY: GetForegroundWindow has no input and returns a borrowed HWND or null.
        let foreground = unsafe { GetForegroundWindow() };
        if !self.controls.borrow_mut().open(foreground) {
            return;
        }
        update_ex_style(hwnd, true);
        ui.set_controls_open(true);
        // SAFETY: hwnd belongs to the live deck window on this UI thread.
        let _ = unsafe { SetForegroundWindow(hwnd) };
        let weak = Rc::downgrade(self);
        self.controls_timer
            .start(slint::TimerMode::SingleShot, CONTROLS_TIMEOUT, move || {
                if let Some(placement) = weak.upgrade() {
                    let expired = placement.controls.borrow_mut().expire();
                    if expired {
                        placement.close_controls(hwnd, true);
                    }
                }
            });
    }

    fn close_controls(&self, hwnd: HWND, restore: bool) {
        let Some(saved) = self.controls.borrow_mut().close() else {
            return;
        };
        self.controls_timer.stop();
        update_ex_style(hwnd, false);
        if let Some(ui) = self.ui.upgrade() {
            ui.set_controls_open(false);
        }
        if restore {
            release_foreground(hwnd, saved);
        }
    }

    fn cancel_press(&self, hwnd: HWND) {
        self.finish_interruption(hwnd, true);
    }

    fn touch(&self, hwnd: HWND, window: &slint::Window, touch: &Touch) {
        let point = touch
            .location
            .to_logical::<f32>(f64::from(window.scale_factor()));
        probe!(
            "native probe winit touch {:?} {} {:.0},{:.0}",
            touch.phase,
            touch.id,
            point.x,
            point.y
        );
        let phase = match touch.phase {
            WinitTouchPhase::Started if !self.linked.get() => return,
            WinitTouchPhase::Started => TouchPhase::Started,
            WinitTouchPhase::Moved => TouchPhase::Moved,
            WinitTouchPhase::Ended => TouchPhase::Ended,
            WinitTouchPhase::Cancelled => TouchPhase::Cancelled,
        };
        let step = self.touch.borrow_mut().touch(touch.id, phase);
        let (Some(step), Some(ui)) = (step, self.ui.upgrade()) else {
            return;
        };
        let position = LogicalPosition::new(point.x, point.y);
        if step == TouchStep::CancelAndPress {
            // End the lost contact the way a posted interruption does, controls included,
            // before the new contact presses. While the controls were open, the new press only
            // dismisses them: forwarding it would let it fall through to the Tile underneath.
            let controls_were_open = ui.get_controls_open();
            super::forward_touch(&ui, TouchStep::Cancel, position);
            self.close_controls(hwnd, true);
            if !controls_were_open {
                super::forward_touch(&ui, TouchStep::Press, position);
            }
        } else {
            super::forward_touch(&ui, step, position);
        }
    }

    fn post_interruption(self: &Rc<Self>, hwnd: HWND, kind: Interruption) {
        let pending = match kind {
            Interruption::All => self.touch.borrow_mut().interrupt(None),
            Interruption::Mouse => self.capture.borrow_mut().lost(),
            Interruption::Contact(id) => self.touch.borrow_mut().interrupt(Some(id)),
        };
        // SAFETY: The live deck HWND receives this registered message without any pointers.
        if pending
            && unsafe { PostMessageW(Some(hwnd), self.capture_message, WPARAM(0), LPARAM(0)) }
                .is_err()
        {
            let weak = Rc::downgrade(self);
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(placement) = weak.upgrade() {
                    placement.finish_interruption(hwnd, false);
                }
            });
        }
    }

    /// Runs behind the queued input, outside the message that reported the interruption.
    fn finish_interruption(&self, hwnd: HWND, cancel_all: bool) {
        let mouse = self.capture.borrow_mut().interrupted();
        // The deck's touch contact is Slint's left-button grab, so losing mouse capture ends
        // the contact too; otherwise its later moves and release would act on a dead press.
        let touch = self.touch.borrow_mut().finish(cancel_all || mouse);
        if !touch && !mouse {
            return;
        }
        if let Some(ui) = self.ui.upgrade() {
            super::cancel_press(&ui);
        }
        self.close_controls(hwnd, true);
    }

    fn scale(&self) -> f64 {
        self.ui
            .upgrade()
            .map_or(1.0, |ui| f64::from(ui.window().scale_factor()))
    }

    fn report_size(&self, hwnd: HWND, force: bool) {
        if self.reported_size.get().is_some()
            && let Ok(size) = client_size(hwnd)
            && size.0 > 0
            && size.1 > 0
            && (force || self.reported_size.get() != Some(size))
        {
            self.reported_size.set(Some(size));
            self.companion
                .virtual_devices()
                .report_floating_size(&self.target.borrow(), Some(size));
        }
    }

    fn finish_drag(&self, hwnd: HWND) {
        let Some(origin) = self.drag_origin.get() else {
            return;
        };
        let target = self.target.borrow().clone();
        if let Ok(current) = window_rect(hwnd)
            && current != origin
        {
            let bounds = work_areas(&target, self.scale())
                .map_or(current, |work| place_on_screen(Some(current), &work));
            if bounds != current {
                let _ = pin(hwnd, bounds, SET_WINDOW_POS_FLAGS::default());
            }
            if let Ok(bounds) = window_rect(hwnd) {
                let saved = FloatingBounds {
                    x: bounds.x,
                    y: bounds.y,
                    width: bounds.w,
                    height: bounds.h,
                };
                let _ = self.save.send((target, saved));
            }
        }
        self.drag_origin.set(None);
        self.report_size(hwnd, true);
    }
}

fn release_foreground(deck: HWND, saved: HWND) {
    // SAFETY: Win32 validates borrowed HWNDs. The deck belongs to this UI thread, and
    // null or stale candidates can be rejected without invalidating the deck.
    unsafe {
        let released = restore_focus(
            deck,
            (!saved.is_invalid()).then_some(saved),
            || GetForegroundWindow(),
            |candidate| {
                IsWindow(Some(candidate)).as_bool() && SetForegroundWindow(candidate).as_bool()
            },
            || next_foreground_window(deck),
            || GetShellWindow(),
        );
        if !released && GetForegroundWindow() == deck {
            let _ = SetActiveWindow(HWND::default());
        }
    }
}

fn next_foreground_window(deck: HWND) -> Option<HWND> {
    let mut current = deck;
    // SAFETY: GetWindow walks top-level z-order starting at the live deck.
    // DWM writes a u32 cloak mask to a buffer of the corresponding type and size.
    unsafe {
        while let Ok(candidate) = GetWindow(current, GW_HWNDNEXT) {
            current = candidate;
            let mut cloak = 0u32;
            let cloaked = DwmGetWindowAttribute(
                candidate,
                DWMWA_CLOAKED,
                (&raw mut cloak).cast(),
                std::mem::size_of::<u32>() as u32,
            )
            .is_ok()
                && cloak != 0;
            let ex_style = GetWindowLongW(candidate, GWL_EXSTYLE).cast_unsigned();
            if can_take_foreground(
                IsWindowVisible(candidate).as_bool() && !IsIconic(candidate).as_bool(),
                IsWindowEnabled(candidate).as_bool(),
                ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0,
                cloaked,
            ) {
                return Some(candidate);
            }
        }
    }
    None
}

fn update_ex_style(hwnd: HWND, controls_open: bool) {
    // SAFETY: hwnd is the live deck window owned by this UI thread.
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_EXSTYLE,
            deck_ex_style(style, controls_open) as i32,
        );
    }
}

fn keep_approval_above(pos: &mut WINDOWPOS, approval: Option<HWND>) {
    if !pos.flags.contains(SWP_NOZORDER)
        && let Some(approval) = approval
    {
        pos.hwndInsertAfter = approval;
    }
}

unsafe extern "system" fn deck_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    // SAFETY: The installed subclass owns one Rc reference to this UI-thread allocation.
    // Keep our own reference in case forwarding a message reenters WM_NCDESTROY.
    let placement = unsafe {
        let data = data as *const Placement;
        Rc::increment_strong_count(data);
        Rc::from_raw(data)
    };
    #[cfg(feature = "mock")]
    {
        if matches!(
            message,
            WM_POINTERDOWN | WM_POINTERUP | WM_POINTERCAPTURECHANGED | WM_CANCELMODE
        ) {
            probe!("native probe deck msg {message:#x} {:#x}", wparam.0);
        }
    }
    if let Some(kind) = interruption(message, wparam, lparam.0 != hwnd.0 as isize) {
        let is_contact = matches!(kind, Interruption::Contact(_));
        placement.post_interruption(hwnd, kind);
        if is_contact {
            return LRESULT(0);
        }
    }
    match message {
        WM_MOUSEACTIVATE if !placement.controls.borrow().is_open() => {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        WM_POINTERACTIVATE if !placement.controls.borrow().is_open() => {
            return LRESULT(PA_NOACTIVATE as isize);
        }
        WM_NCHITTEST if placement.floating && placement.controls.borrow().is_open() => {
            return LRESULT(HTCLIENT as isize);
        }
        WM_NCHITTEST if placement.floating => {
            if let Some(result) = hit_test(hwnd, &placement.ui, lparam) {
                return result;
            }
        }
        WM_NCRBUTTONUP | WM_CONTEXTMENU if placement.floating => {
            if let Some(ui) = placement.ui.upgrade() {
                ui.invoke_controls_requested();
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP | WM_XBUTTONUP | WM_POINTERUP => {
            let was_releasing = placement.capture.borrow_mut().begin_release();
            // SAFETY: forward the live message. winit synchronously releases capture before
            // delivering the button-up, so a nested WM_CAPTURECHANGED belongs to this release.
            let result = unsafe { DefSubclassProc(hwnd, message, wparam, lparam) };
            placement.capture.borrow_mut().end_release(was_releasing);
            return result;
        }
        message if message == placement.capture_message => {
            placement.finish_interruption(hwnd, false);
            return LRESULT(0);
        }
        // Keep all of the thick frame inside the client, including the resize strips.
        WM_NCCALCSIZE if placement.floating => return LRESULT(0),
        WM_NCLBUTTONDBLCLK if placement.floating && wparam.0 == HTCAPTION as usize => {
            return LRESULT(0);
        }
        WM_CLOSE if placement.floating => return LRESULT(0),
        WM_SYSCOMMAND
            if placement.floating
                && matches!(
                    (wparam.0 & 0xfff0) as u32,
                    SC_CLOSE | SC_MINIMIZE | SC_MAXIMIZE | SC_KEYMENU | SC_MOUSEMENU
                ) =>
        {
            return LRESULT(0);
        }
        WM_GETMINMAXINFO if placement.floating => {
            // SAFETY: `hwnd` is the live window receiving `WM_GETMINMAXINFO` on the UI thread.
            let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
            if let Ok(work) = work_area(monitor) {
                let (min_w, min_h) = minimum_size(placement.scale());
                // SAFETY: Windows guarantees that `lparam` points to a valid, writable
                // `MINMAXINFO` for the duration of `WM_GETMINMAXINFO`.
                let limits = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
                limits.ptMinTrackSize.x = work.w.min(min_w) as i32;
                limits.ptMinTrackSize.y = work.h.min(min_h) as i32;
                limits.ptMaxTrackSize.x = work.w as i32;
                limits.ptMaxTrackSize.y = work.h as i32;
                return LRESULT(0);
            }
        }
        WM_ENTERSIZEMOVE if placement.floating => {
            placement.drag_origin.set(window_rect(hwnd).ok());
            placement
                .companion
                .virtual_devices()
                .report_floating_size(&placement.target.borrow(), None);
            // Cancel behind the queued input rather than inside the move loop's entry.
            placement.post_interruption(hwnd, Interruption::All);
        }
        WM_EXITSIZEMOVE if placement.floating => placement.finish_drag(hwnd),
        WM_SIZE if placement.floating && placement.drag_origin.get().is_none() => {
            placement.report_size(hwnd, false);
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            placement
                .companion
                .virtual_devices()
                .notify_display_change();
            if message == WM_DPICHANGED && !placement.floating {
                // Let winit apply its DPI update first, then restore the physical monitor bounds.
                // SAFETY: `hwnd` is the live window receiving `WM_DPICHANGED` on the UI thread,
                // and `repin_message` is a registered window message with no pointer payloads.
                let _ = unsafe {
                    PostMessageW(Some(hwnd), placement.repin_message, WPARAM(0), LPARAM(0))
                };
            }
        }
        message if message == placement.repin_message => {
            let bounds = placement.bounds.get();
            let _ = pin(hwnd, bounds, SET_WINDOW_POS_FLAGS::default());
            placement.refresh_visibility(hwnd);
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            // SAFETY: Windows guarantees that `lparam` points to a live, writable `WINDOWPOS` for
            // the duration of `WM_WINDOWPOSCHANGING`.
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            if !placement.controls.borrow().is_open() {
                pos.flags |= SWP_NOACTIVATE;
            }
            if placement.hidden() {
                pos.flags &= !SWP_SHOWWINDOW;
            }
            keep_approval_above(
                pos,
                placement
                    .actions
                    .topmost_approval_window()
                    .map(|hwnd| HWND(hwnd as *mut _)),
            );
        }
        WM_STYLECHANGING if wparam.0 as i32 == GWL_EXSTYLE.0 => {
            // SAFETY: Windows guarantees that `lparam` points to a valid, writable `STYLESTRUCT`
            // for the duration of `WM_STYLECHANGING`.
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = deck_ex_style(style.styleNew, placement.controls.borrow().is_open());
        }
        WM_STYLECHANGING if wparam.0 as i32 == GWL_STYLE.0 => {
            // SAFETY: Windows guarantees that `lparam` points to a valid, writable `STYLESTRUCT`
            // for the duration of `WM_STYLECHANGING`.
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = deck_style(style.styleNew, placement.floating);
        }
        WM_NCDESTROY => {
            // SAFETY: hwnd is still live for WM_NCDESTROY and the property name is static.
            let _ = unsafe {
                RemovePropW(hwnd, windows::core::w!("MicrosoftTabletPenServiceProperty"))
            };
            // SAFETY: `hwnd`, `deck_proc`, and `id` identify the active subclass installed on this
            // UI thread by `subclass`.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(deck_proc), id) };
            // SAFETY: RemoveWindowSubclass just relinquished the installed reference stored
            // in data. The local Rc keeps the allocation live through DefSubclassProc below.
            drop(unsafe { Rc::from_raw(data as *const Placement) });
        }
        _ => {}
    }
    // SAFETY: `hwnd`, `message`, `wparam`, and `lparam` are the live parameters passed to
    // `deck_proc` by Windows on the UI thread.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_pointer_messages_identify_the_contact_and_regular_releases_do_not() {
        let id = WPARAM(27);
        let cancelled = WPARAM(id.0 | ((POINTER_MESSAGE_FLAG_CANCELED as usize) << 16));
        assert_eq!(
            interruption(WM_POINTERCAPTURECHANGED, id, true),
            Some(Interruption::Contact(27))
        );
        assert_eq!(
            interruption(WM_CANCELMODE, WPARAM(0), false),
            Some(Interruption::All)
        );
        assert_eq!(
            interruption(WM_CAPTURECHANGED, WPARAM(0), true),
            Some(Interruption::Mouse)
        );
        assert_eq!(interruption(WM_CAPTURECHANGED, WPARAM(0), false), None);
        for message in [WM_POINTERDOWN, WM_POINTERUPDATE, WM_POINTERUP] {
            assert_eq!(
                interruption(message, cancelled, false),
                Some(Interruption::Contact(27))
            );
            assert_eq!(interruption(message, id, false), None);
        }
    }

    #[test]
    fn a_failed_link_keeps_the_deck_window_hidden() {
        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        let result = finish_link(Err(VirtualDeviceError::Stopping), |_| {
            Ok(show_if_visible(&ui, false)?)
        });
        assert!(matches!(
            result.unwrap_err().downcast_ref(),
            Some(VirtualDeviceError::Stopping)
        ));
        assert!(!ui.window().is_visible());
    }

    #[test]
    fn a_deck_hidden_at_startup_stays_hidden_after_the_link_is_ready() {
        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        let deck = Deck::open(
            "020000000001".into(),
            "Desk".into(),
            td_core::live::ScreenSize { w: 800, h: 480 },
            None,
        )
        .unwrap()
        .0;
        let shown = finish_link(Ok(deck), |_| Ok(show_if_visible(&ui, true)?)).unwrap();
        assert!(!shown);
        assert!(!ui.window().is_visible());
        assert!(show_if_visible(&ui, false).unwrap());
        assert!(ui.window().is_visible());
    }

    #[test]
    fn repin_uses_a_registered_window_message() {
        let name = windows::core::w!("io.github.duresa7.touchdeck.VirtualDevice.Repin");
        let message = register_message(name).unwrap();
        assert!((0xc000..=0xffff).contains(&message));
        assert_eq!(register_message(name).unwrap(), message);
    }

    #[test]
    fn raising_the_deck_inserts_it_below_an_open_approval() {
        let approval = HWND(std::ptr::dangling_mut());
        let mut pos = WINDOWPOS {
            hwndInsertAfter: HWND_TOPMOST,
            ..Default::default()
        };
        keep_approval_above(&mut pos, Some(approval));
        assert_eq!(pos.hwndInsertAfter, approval);
        pos.hwndInsertAfter = HWND_TOPMOST;
        keep_approval_above(&mut pos, None);
        assert_eq!(pos.hwndInsertAfter, HWND_TOPMOST);
    }
}
