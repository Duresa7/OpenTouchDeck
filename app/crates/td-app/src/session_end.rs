//! Quits when Windows ends the session or Restart Manager closes the app, as an uninstall or an
//! update does. Windows asks with WM_QUERYENDSESSION and then sends WM_ENDSESSION; a close that
//! follows must not show the close notice or hide to the tray, or the app keeps running and the
//! installer waits for it.

use std::cell::{Cell, RefCell};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{WM_ENDSESSION, WM_NCDESTROY, WM_QUERYENDSESSION},
    },
};

const ID: usize = 0x7464_7365; // "tdse"

thread_local! {
    static QUIT: RefCell<Option<Box<dyn Fn()>>> = RefCell::new(None);
    static ENDING: Cell<bool> = const { Cell::new(false) };
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// Agree that the session can end. Windows doesn't wait for anything else.
    Agree,
    /// The session ends: quit now.
    Quit,
    /// Another user cancelled the end: carry on.
    Cancelled,
    Other,
}

fn reply(message: u32, wparam: usize) -> Reply {
    match message {
        WM_QUERYENDSESSION => Reply::Agree,
        WM_ENDSESSION if wparam != 0 => Reply::Quit,
        WM_ENDSESSION => Reply::Cancelled,
        _ => Reply::Other,
    }
}

/// Whether the session is ending, so a close request quits instead of hiding to the tray.
pub(crate) fn ending() -> bool {
    ENDING.with(Cell::get)
}

/// Quits through `quit` when Windows ends the session or Restart Manager closes the app.
/// Call on the UI thread once the window exists.
pub(crate) fn watch(window: &slint::Window, quit: impl Fn() + 'static) {
    use slint::winit_030::{
        WinitWindowAccessor,
        winit::raw_window_handle::{HasWindowHandle, RawWindowHandle},
    };
    let Some(hwnd) = window
        .with_winit_window(|window| match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut _)),
            _ => None,
        })
        .flatten()
    else {
        return;
    };
    QUIT.with(|slot| *slot.borrow_mut() = Some(Box::new(quit)));
    // SAFETY: hwnd is this UI thread's live window; the procedure keeps no data of its own.
    if !unsafe { SetWindowSubclass(hwnd, Some(procedure), ID, 0) }.as_bool() {
        QUIT.with(|slot| slot.borrow_mut().take());
    }
}

unsafe extern "system" fn procedure(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    match reply(message, wparam.0) {
        Reply::Agree => {
            ENDING.with(|ending| ending.set(true));
            return LRESULT(1);
        }
        Reply::Quit => {
            ENDING.with(|ending| ending.set(true));
            // Take the hook out first: quitting can run code that reenters this procedure.
            if let Some(quit) = QUIT.with(|slot| slot.borrow_mut().take()) {
                quit();
            }
            return LRESULT(0);
        }
        Reply::Cancelled => {
            ENDING.with(|ending| ending.set(false));
            return LRESULT(0);
        }
        Reply::Other => {}
    }
    if message == WM_NCDESTROY {
        // SAFETY: removes the subclass this module installed on the same window.
        let _ = unsafe { RemoveWindowSubclass(hwnd, Some(procedure), ID) };
    }
    // SAFETY: forwards the message unchanged to the next procedure in the chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_session_end_messages_agree_then_quit() {
        assert_eq!(reply(WM_QUERYENDSESSION, 0), Reply::Agree);
        assert_eq!(reply(WM_ENDSESSION, 1), Reply::Quit);
        assert_eq!(reply(WM_ENDSESSION, 0), Reply::Cancelled);
        assert_eq!(reply(WM_NCDESTROY, 0), Reply::Other);
    }
}
