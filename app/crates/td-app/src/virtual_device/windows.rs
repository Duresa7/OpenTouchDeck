use super::{
    Handle,
    floating::{Hit, floating_hit, minimum_size, place_on_screen},
    images::Images,
    render,
};
use crate::VirtualWindow;
use slint::{
    ComponentHandle, PhysicalSize,
    winit_030::{
        WinitWindowAccessor,
        winit::{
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
};
use td_companion::{
    actions::Actions,
    devices::{VirtualDeviceError, VirtualDisplayState, VirtualMonitor},
};
use td_core::settings::FloatingBounds;
use td_host::monitors::RectPx;
use td_virtual::Deck;
use tokio::sync::{mpsc, watch};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::{
        Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
            MONITORINFO, MonitorFromPoint, MonitorFromWindow, ScreenToClient,
        },
    },
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

thread_local! {
    static CREATING: Cell<Option<bool>> = const { Cell::new(None) };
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
) -> Result<(), Box<dyn Error>> {
    let mut displays = companion.virtual_devices().observe_display();
    let mut window: Option<MonitorWindow> = None;

    loop {
        let display = displays.borrow_and_update().clone();
        if let Some(target) = display.target() {
            let result = match window.as_mut() {
                Some(current) if current.target.same_floating_window(target) => {
                    current.update_floating(&runtime, target).await
                }
                Some(current) if current.target.same_session(target) => current
                    .pin(window_bounds(target.bounds_px()))
                    .map_err(Into::into),
                _ => {
                    drop(window.take());
                    MonitorWindow::open(&companion, &runtime, &displays, target)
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
                Some((target, bounds)) = current.saves.recv() => {
                    let handle = companion.clone();
                    match runtime
                        .spawn_blocking(move || {
                            handle
                                .virtual_devices()
                                .save_floating_bounds(&target, bounds)
                        })
                        .await
                    {
                        Ok(Ok(_)) | Ok(Err(VirtualDeviceError::NotConfigured)) => {}
                        Ok(Err(error)) => {
                            eprintln!(
                                "Open TouchDeck: couldn't save the floating window bounds: {error}"
                            );
                        }
                        Err(error) => {
                            eprintln!(
                                "Open TouchDeck: couldn't save the floating window bounds: {error}"
                            );
                        }
                    }
                }
                changed = displays.changed() => {
                    if changed.is_err() {
                        return Ok(());
                    }
                    break;
                }
                updated = current.views.changed() => {
                    if updated.is_err() {
                        window = None;
                        break;
                    }
                    let view = current.views.borrow_and_update().clone();
                    render(&current.ui, &view);
                    current.images.update(&view);
                }
            }
        }
        if window.is_none() && displays.changed().await.is_err() {
            return Ok(());
        }
    }
}

struct MonitorWindow {
    ui: VirtualWindow,
    hwnd: HWND,
    placement: Rc<Placement>,
    target: VirtualMonitor,
    views: watch::Receiver<Arc<td_virtual::View>>,
    saves: mpsc::UnboundedReceiver<(VirtualMonitor, FloatingBounds)>,
    images: Images,
    #[cfg(feature = "mock")]
    _snapshots: Option<[slint::Timer; 2]>,
}

impl MonitorWindow {
    async fn open(
        companion: &Handle,
        runtime: &tokio::runtime::Handle,
        displays: &watch::Receiver<VirtualDisplayState>,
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
            repin_message: register_repin_message()?,
            floating,
            target: RefCell::new(target.clone()),
            ui: ui.as_weak(),
            drag_origin: Cell::new(None),
            reported_size: Cell::new(None),
            save,
        });
        subclass(hwnd, &placement)?;
        pin(hwnd, bounds, SWP_FRAMECHANGED)?;
        let size = if floating {
            let (w, h) = client_size(hwnd)?;
            Some((w, h))
        } else {
            None
        };
        let link = link_window(companion, runtime, target, size).await?;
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
        let deck = show_linked(&ui, link, || pin(hwnd, bounds, SWP_SHOWWINDOW))?;
        if floating {
            placement.report_size(hwnd, false);
        }
        let mut views = deck.subscribe_view();
        let images = Images::new(&ui, deck, runtime.clone())?;
        let first = views.borrow_and_update().clone();
        render(&ui, &first);
        images.update(&first);
        #[cfg(feature = "mock")]
        let snapshots = super::snapshot::watch(&ui);
        Ok(Self {
            ui,
            hwnd,
            placement,
            target: target.clone(),
            views,
            saves,
            images,
            #[cfg(feature = "mock")]
            _snapshots: snapshots,
        })
    }

    fn pin(&self, bounds: RectPx) -> windows::core::Result<()> {
        self.placement.bounds.set(bounds);
        pin(self.hwnd, bounds, SET_WINDOW_POS_FLAGS::default())
    }

    async fn update_floating(
        &mut self,
        runtime: &tokio::runtime::Handle,
        target: &VirtualMonitor,
    ) -> Result<(), Box<dyn Error>> {
        self.placement.target.replace(target.clone());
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
            let bounds = target.bounds_px();
            let deck = link_window(
                &self.placement.companion,
                runtime,
                target,
                Some((bounds.w, bounds.h)),
            )
            .await??;
            bind_input(&self.ui, &deck);
            self.views = deck.subscribe_view();
            self.images = Images::new(&self.ui, deck, runtime.clone())?;
            let view = self.views.borrow_and_update().clone();
            render(&self.ui, &view);
            self.images.update(&view);
        }
        self.target = target.clone();
        Ok(())
    }
}

impl Drop for MonitorWindow {
    fn drop(&mut self) {
        let _ = self.ui.hide();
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

fn show_linked(
    ui: &VirtualWindow,
    link: Result<Deck, VirtualDeviceError>,
    place: impl FnOnce() -> windows::core::Result<()>,
) -> Result<Deck, Box<dyn Error>> {
    let deck = link?;
    bind_input(ui, &deck);
    place()?;
    ui.show()?;
    Ok(deck)
}

fn bind_input(ui: &VirtualWindow, deck: &Deck) {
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
    ui.on_touch_cancel(move || {
        if active.replace(false) {
            cancelled.pointer_cancel();
        }
    });
}

struct Placement {
    actions: Actions,
    companion: Handle,
    bounds: Cell<RectPx>,
    repin_message: u32,
    floating: bool,
    target: RefCell<VirtualMonitor>,
    ui: slint::Weak<VirtualWindow>,
    drag_origin: Cell<Option<RectPx>>,
    reported_size: Cell<Option<(u32, u32)>>,
    save: mpsc::UnboundedSender<(VirtualMonitor, FloatingBounds)>,
}

fn register_repin_message() -> windows::core::Result<u32> {
    // SAFETY: `windows::core::w!` produces a valid static NUL-terminated UTF-16 string.
    let message = unsafe {
        RegisterWindowMessageW(windows::core::w!(
            "io.github.duresa7.touchdeck.VirtualDevice.Repin"
        ))
    };
    if message == 0 {
        return Err(windows::core::Error::from_thread());
    }
    Ok(message)
}

fn deck_ex_style(style: u32) -> u32 {
    (style | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0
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
    // SAFETY: `hwnd` is a live window owned by this UI thread (still hidden). On success,
    // `Rc::into_raw` leaks one `Rc<Placement>` reference for the subclass data; `deck_proc`
    // borrows it while the subclass is installed and frees it with `Rc::from_raw` in
    // `WM_NCDESTROY`. `&corners` is a valid, aligned `DWM_WINDOW_CORNER_PREFERENCE` with its
    // exact byte size for `DwmSetWindowAttribute`.
    unsafe {
        SetWindowSubclass(hwnd, Some(deck_proc), 1, Rc::as_ptr(placement) as usize).ok()?;
        let _ = Rc::into_raw(placement.clone());
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, deck_ex_style(style) as i32);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            deck_style(style, placement.floating) as i32,
        );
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
    // SAFETY: `subclass` leaked one `Rc<Placement>` with `Rc::into_raw` as `data` for this
    // subclass on the UI thread; it remains valid until `WM_NCDESTROY` removes the subclass and
    // reclaims it with `Rc::from_raw`.
    let placement = unsafe { &*(data as *const Placement) };
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_POINTERACTIVATE => return LRESULT(PA_NOACTIVATE as isize),
        WM_NCHITTEST if placement.floating => {
            if let Some(result) = hit_test(hwnd, &placement.ui, lparam) {
                return result;
            }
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
            if let Some(ui) = placement.ui.upgrade() {
                ui.invoke_touch_cancel();
            }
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
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            // SAFETY: Windows guarantees that `lparam` points to a live, writable `WINDOWPOS` for
            // the duration of `WM_WINDOWPOSCHANGING`.
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            pos.flags |= SWP_NOACTIVATE;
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
            style.styleNew = deck_ex_style(style.styleNew);
        }
        WM_STYLECHANGING if wparam.0 as i32 == GWL_STYLE.0 => {
            // SAFETY: Windows guarantees that `lparam` points to a valid, writable `STYLESTRUCT`
            // for the duration of `WM_STYLECHANGING`.
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = deck_style(style.styleNew, placement.floating);
        }
        WM_NCDESTROY => {
            // SAFETY: `hwnd`, `deck_proc`, and `id` identify the active subclass installed on this
            // UI thread by `subclass`.
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(deck_proc), id) };
            // SAFETY: `data` is the `Rc<Placement>` leaked via `Rc::into_raw` in `subclass`.
            // `WM_NCDESTROY` is the final message for `hwnd`, the subclass was just removed, and
            // `placement` is not used again, so this frees the leaked reference once.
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
    fn repin_uses_a_registered_window_message() {
        let message = register_repin_message().unwrap();
        assert!((0xc000..=0xffff).contains(&message));
        assert_eq!(register_repin_message().unwrap(), message);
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

    #[test]
    fn a_failed_link_keeps_the_deck_window_hidden() {
        crate::ui_tests::init();
        let ui = VirtualWindow::new().unwrap();
        let placed = Cell::new(false);
        let result = show_linked(&ui, Err(VirtualDeviceError::Stopping), || {
            placed.set(true);
            ui.show().unwrap();
            Ok(())
        });
        assert!(!placed.get());
        assert!(!ui.window().is_visible());
        let Err(error) = result else {
            panic!("the link error must reach the host");
        };
        assert!(matches!(
            error.downcast_ref::<VirtualDeviceError>(),
            Some(VirtualDeviceError::Stopping)
        ));
    }
}
