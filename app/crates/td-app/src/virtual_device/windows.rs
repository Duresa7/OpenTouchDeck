use super::{Handle, images::Images, render};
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
use std::{cell::Cell, error::Error, rc::Rc, sync::Arc};
use td_companion::{
    actions::Actions,
    devices::{VirtualDeviceError, VirtualDisplayState, VirtualMonitor},
};
use td_host::monitors::RectPx;
use td_virtual::Deck;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

/// How often the host relinks a deck whose view closed while its display stayed the same.
const VIEW_REOPENS: u32 = 3;

thread_local! {
    static CREATING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn creating() -> bool {
    CREATING.get()
}

pub(crate) fn inactive_attributes(attributes: WindowAttributes) -> WindowAttributes {
    attributes
        .with_active(false)
        .with_visible(false)
        .with_decorations(false)
        .with_resizable(false)
        .with_skip_taskbar(true)
        .with_window_level(WindowLevel::AlwaysOnTop)
}

pub(super) async fn run(
    companion: Handle,
    runtime: tokio::runtime::Handle,
) -> Result<(), Box<dyn Error>> {
    let mut displays = companion.virtual_devices().observe_display();
    let mut window: Option<MonitorWindow> = None;
    let mut reopens = 0;

    loop {
        let mut reopen = false;
        let display = displays.borrow_and_update().clone();
        if let VirtualDisplayState::OnMonitor(target) = display {
            let result = if let Some(current) = window
                .as_ref()
                .filter(|window| window.target.same_session(&target))
            {
                current.pin(target.bounds_px()).map_err(Into::into)
            } else {
                drop(window.take());
                MonitorWindow::open(&companion, &runtime, &displays, &target)
                    .await
                    .map(|opened| window = Some(opened))
            };
            if let Err(error) = result {
                window = None;
                if !matches!(
                    error.downcast_ref::<VirtualDeviceError>(),
                    Some(VirtualDeviceError::DisplayChanged | VirtualDeviceError::NotConfigured)
                ) {
                    eprintln!("Open TouchDeck: Virtual Device: {error}");
                    let handle = companion.clone();
                    let _ = runtime
                        .spawn_blocking(move || handle.virtual_devices().display_lost(&target))
                        .await?;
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
                    reopens = 0;
                    break;
                }
                updated = current.views.changed() => {
                    if updated.is_err() {
                        // The link ended without a display change. End its session and relink
                        // a few times before waiting for the next display change.
                        let target = current.target.clone();
                        window = None;
                        if reopens < VIEW_REOPENS {
                            reopens += 1;
                            reopen = true;
                            let handle = companion.clone();
                            let _ = runtime
                                .spawn_blocking(move || {
                                    handle.virtual_devices().display_lost(&target)
                                })
                                .await?;
                        }
                        break;
                    }
                    let view = current.views.borrow_and_update().clone();
                    render(&current.ui, &view);
                    current.images.update(&view);
                }
            }
        }
        if window.is_none() && !reopen {
            if displays.changed().await.is_err() {
                return Ok(());
            }
            reopens = 0;
        }
    }
}

struct MonitorWindow {
    ui: VirtualWindow,
    hwnd: HWND,
    placement: Rc<Placement>,
    target: VirtualMonitor,
    views: tokio::sync::watch::Receiver<Arc<td_virtual::View>>,
    images: Images,
    #[cfg(feature = "mock")]
    _snapshots: Option<slint::Timer>,
}

impl MonitorWindow {
    async fn open(
        companion: &Handle,
        runtime: &tokio::runtime::Handle,
        displays: &tokio::sync::watch::Receiver<VirtualDisplayState>,
        target: &VirtualMonitor,
    ) -> Result<Self, Box<dyn Error>> {
        let bounds = target.bounds_px();
        let ui = CREATING.with(|creating| {
            creating.set(true);
            let ui = VirtualWindow::new();
            creating.set(false);
            ui
        })?;
        ui.window().set_size(PhysicalSize::new(bounds.w, bounds.h));
        let window = ui.window().winit_window().await?;
        let RawWindowHandle::Win32(raw) = window.window_handle()?.as_raw() else {
            return Err("The Virtual Device needs a Win32 window.".into());
        };
        let hwnd = HWND(raw.hwnd.get() as *mut _);
        let placement = Rc::new(Placement {
            actions: companion.actions().clone(),
            companion: companion.clone(),
            bounds: Cell::new(bounds),
            repin_message: register_repin_message()?,
        });
        subclass(hwnd, &placement)?;
        pin(hwnd, bounds, SWP_FRAMECHANGED)?;
        let handle = companion.clone();
        let ready = target.clone();
        let link = runtime
            .spawn_blocking(move || handle.virtual_devices().display_ready(&ready))
            .await?;
        let bounds = match &*displays.borrow() {
            VirtualDisplayState::OnMonitor(current) if current.same_session(target) => {
                current.bounds_px()
            }
            _ => return Err(VirtualDeviceError::DisplayChanged.into()),
        };
        placement.bounds.set(bounds);
        let deck = show_linked(&ui, link, || pin(hwnd, bounds, SWP_SHOWWINDOW))?;
        let mut views = deck.subscribe_view();
        let images = Images::new(&ui, deck, runtime.clone())?;
        let first = views.borrow_and_update().clone();
        render(&ui, &first);
        images.update(&first);
        #[cfg(feature = "mock")]
        let snapshots = std::env::var_os("TOUCHDECK_SNAPSHOT_DIR")
            .map(|dir| crate::snapshot_timer(dir.into(), "virtual-device.request", ui.as_weak()));
        Ok(Self {
            ui,
            hwnd,
            placement,
            target: target.clone(),
            views,
            images,
            #[cfg(feature = "mock")]
            _snapshots: snapshots,
        })
    }

    fn pin(&self, bounds: RectPx) -> windows::core::Result<()> {
        self.placement.bounds.set(bounds);
        pin(self.hwnd, bounds, SET_WINDOW_POS_FLAGS::default())
    }
}

impl Drop for MonitorWindow {
    fn drop(&mut self) {
        let _ = self.ui.hide();
    }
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
    let pressed = deck.clone();
    ui.on_touch_down(move |x, y| {
        let (x, y) = position(x, y);
        pressed.pointer_down(x, y);
    });
    let released = deck.clone();
    ui.on_touch_up(move |x, y| {
        let (x, y) = position(x, y);
        released.pointer_up(x, y);
    });
    let cancelled = deck.clone();
    ui.on_touch_cancel(move || cancelled.pointer_cancel());
}

struct Placement {
    actions: Actions,
    companion: Handle,
    bounds: Cell<RectPx>,
    repin_message: u32,
}

fn register_repin_message() -> windows::core::Result<u32> {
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

fn deck_style(style: u32) -> u32 {
    style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0
}

fn subclass(hwnd: HWND, placement: &Rc<Placement>) -> windows::core::Result<()> {
    unsafe {
        // The window is still hidden and owned by this UI thread.
        SetWindowSubclass(hwnd, Some(deck_proc), 1, Rc::as_ptr(placement) as usize).ok()?;
        let _ = Rc::into_raw(placement.clone());
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, deck_ex_style(style) as i32);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, deck_style(style) as i32);
    }
    Ok(())
}

fn pin(hwnd: HWND, bounds: RectPx, flags: SET_WINDOW_POS_FLAGS) -> windows::core::Result<()> {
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
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_POINTERACTIVATE => return LRESULT(PA_NOACTIVATE as isize),
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            let placement = unsafe { &*(data as *const Placement) };
            placement
                .companion
                .virtual_devices()
                .notify_display_change();
            if message == WM_DPICHANGED {
                // Let winit apply its DPI update first, then restore the physical monitor bounds.
                let _ = unsafe {
                    PostMessageW(Some(hwnd), placement.repin_message, WPARAM(0), LPARAM(0))
                };
            }
        }
        message if message == unsafe { &*(data as *const Placement) }.repin_message => {
            let bounds = unsafe { &*(data as *const Placement) }.bounds.get();
            let _ = pin(hwnd, bounds, SET_WINDOW_POS_FLAGS::default());
            return LRESULT(0);
        }
        WM_WINDOWPOSCHANGING => {
            // The message carries a live, writable WINDOWPOS for the duration of this call.
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            pos.flags |= SWP_NOACTIVATE;
            let placement = unsafe { &*(data as *const Placement) };
            keep_approval_above(
                pos,
                placement
                    .actions
                    .topmost_approval_window()
                    .map(|hwnd| HWND(hwnd as *mut _)),
            );
        }
        WM_STYLECHANGING if wparam.0 as i32 == GWL_EXSTYLE.0 => {
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = deck_ex_style(style.styleNew);
        }
        WM_STYLECHANGING if wparam.0 as i32 == GWL_STYLE.0 => {
            let style = unsafe { &mut *(lparam.0 as *mut STYLESTRUCT) };
            style.styleNew = deck_style(style.styleNew);
        }
        WM_NCDESTROY => {
            let _ = unsafe { RemoveWindowSubclass(hwnd, Some(deck_proc), id) };
            drop(unsafe { Rc::from_raw(data as *const Placement) });
        }
        _ => {}
    }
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
