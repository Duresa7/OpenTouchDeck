use super::{Handle, render};
use crate::VirtualWindow;
use slint::{
    ComponentHandle, PhysicalSize, Timer, TimerMode,
    winit_030::{
        WinitWindowAccessor,
        winit::{
            platform::windows::WindowAttributesExtWindows,
            raw_window_handle::{HasWindowHandle, RawWindowHandle},
            window::{WindowAttributes, WindowLevel},
        },
    },
};
use std::{cell::Cell, error::Error, sync::Arc, time::Duration};
use td_companion::{
    companion::{Change, RecvError},
    devices::VirtualDeviceError,
};
use td_core::settings::VirtualDisplay;
use td_virtual::Deck;
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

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
    let mut changes = companion.observe();
    let Some(config) = companion.virtual_devices().get() else {
        return Ok(());
    };
    let bounds = monitor(config.display)?;
    let width = u32::try_from(bounds.right - bounds.left)?;
    let height = u32::try_from(bounds.bottom - bounds.top)?;
    let ui = CREATING.with(|creating| {
        creating.set(true);
        let ui = VirtualWindow::new();
        creating.set(false);
        ui
    })?;
    ui.window().set_size(PhysicalSize::new(width, height));
    let window = ui.window().winit_window().await?;
    let RawWindowHandle::Win32(raw) = window.window_handle()?.as_raw() else {
        return Err("The Virtual Device needs a Win32 window.".into());
    };
    let hwnd = HWND(raw.hwnd.get() as *mut _);
    let device = config.id.clone();
    let handle = companion.clone();
    let link = runtime
        .spawn_blocking(move || {
            handle
                .virtual_devices()
                .display_ready(&device, width, height)
        })
        .await?;
    let (deck, first) = show_linked(&ui, link, || place(hwnd, bounds))?;
    let timer = Timer::default();
    let weak = ui.as_weak();
    timer.start(TimerMode::Repeated, Duration::from_millis(50), {
        let mut shown = first;
        move || {
            let current = deck.view();
            if !Arc::ptr_eq(&shown, &current)
                && let Some(ui) = weak.upgrade()
            {
                render(&ui, &current);
                shown = current;
            }
        }
    });

    loop {
        match changes.recv().await {
            Ok(Change::DeviceRemoved(event)) if event.id.as_str() == config.id => break,
            Err(RecvError::Closed) => break,
            Err(RecvError::Lagged(_)) => {
                changes = companion.observe();
                if companion
                    .virtual_devices()
                    .get()
                    .is_none_or(|current| current.id != config.id)
                {
                    break;
                }
            }
            _ => {}
        }
    }
    ui.hide()?;
    Ok(())
}

fn show_linked(
    ui: &VirtualWindow,
    link: Result<Deck, VirtualDeviceError>,
    place: impl FnOnce() -> windows::core::Result<()>,
) -> Result<(Deck, Arc<td_virtual::View>), Box<dyn Error>> {
    let deck = link?;
    bind_input(ui, &deck);
    let first = deck.view();
    render(ui, &first);
    place()?;
    ui.show()?;
    Ok((deck, first))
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

fn monitor(display: VirtualDisplay) -> windows::core::Result<RECT> {
    let monitor = match display {
        VirtualDisplay::Primary => unsafe {
            MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY)
        },
    };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        GetMonitorInfoW(monitor, &mut info).ok()?;
    }
    Ok(info.rcMonitor)
}

fn deck_ex_style(style: u32) -> u32 {
    (style | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0) & !WS_EX_APPWINDOW.0
}

fn deck_style(style: u32) -> u32 {
    style & !(WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX).0
}

fn place(hwnd: HWND, bounds: RECT) -> windows::core::Result<()> {
    unsafe {
        // The window is still hidden and owned by this UI thread.
        SetWindowSubclass(hwnd, Some(deck_proc), 1, 0).ok()?;
        let style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        SetWindowLongW(hwnd, GWL_EXSTYLE, deck_ex_style(style) as i32);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, deck_style(style) as i32);
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            bounds.left,
            bounds.top,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            SWP_NOACTIVATE | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        )
    }
}

unsafe extern "system" fn deck_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    match message {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_POINTERACTIVATE => return LRESULT(PA_NOACTIVATE as isize),
        WM_WINDOWPOSCHANGING => {
            // The message carries a live, writable WINDOWPOS for the duration of this call.
            let pos = unsafe { &mut *(lparam.0 as *mut WINDOWPOS) };
            pos.flags |= SWP_NOACTIVATE;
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
        }
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let error = result.err().expect("the link error must reach the host");
        assert!(matches!(
            error.downcast_ref::<VirtualDeviceError>(),
            Some(VirtualDeviceError::Stopping)
        ));
    }
}
