use super::{
    menu::{
        Actions, Activation, Choice, HOTKEY_ID, Menu, Popup, Registration, VirtualDeviceMenu,
        activation, hide_balloon, hotkey_choice,
    },
    *,
};
use crate::{
    companion::Handle,
    devices::{ShortcutRequest, ShortcutStatus, VirtualDevices, VirtualDisplayState},
};
use std::{
    cell::RefCell,
    ptr::{null, null_mut},
    sync::{OnceLock, mpsc},
    thread::JoinHandle,
    time::{Duration, Instant},
};
use td_core::settings::{Shortcut, VirtualDisplay};
use windows_sys::{
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            Controls::{LIM_SMALL, LoadIconMetric},
            Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::GUID,
};

static NOTICES: OnceLock<mpsc::SyncSender<String>> = OnceLock::new();
// The nested menu loop can deliver events reentrantly. Queue them without blocking or
// discarding a user command while the tray thread is inside Win32.
static EVENTS: OnceLock<mpsc::Sender<Event>> = OnceLock::new();
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
const CALLBACK: u32 = WM_APP + 1;
const STOP: u32 = WM_APP + 2;
const SHORTCUT_CHANGED: u32 = WM_APP + 3;

thread_local! {
    // Only the tray thread and its nested Win32 callbacks access its open popup.
    static POPUP: RefCell<Option<OpenPopup>> = const { RefCell::new(None) };
}

struct OpenPopup {
    handle: Handle,
    registered: Option<Shortcut>,
    selection: Popup,
}

impl OpenPopup {
    fn interrupt(&mut self, msg: u32, w: WPARAM, l: LPARAM) -> bool {
        let requested = self.handle.virtual_devices().observe_shortcut_request();
        let active = self
            .registered
            .filter(|shortcut| Some(*shortcut) == requested.borrow().requested());
        (msg == SHORTCUT_CHANGED || hotkey_choice(active, w, l).is_some())
            && self.selection.interrupt()
    }
}

#[derive(Default)]
struct State {
    // Store the HWND as an integer so the shared state can cross threads.
    hwnd: isize,
    stopping: bool,
}

impl State {
    fn post(&self, message: u32) {
        if self.hwnd != 0 {
            // SAFETY: The caller holds the shared state lock. The tray clears the HWND under
            // that lock before destroying the window.
            unsafe { PostMessageW(self.hwnd as HWND, message, 0, 0) };
        }
    }
}

/// The running tray icon. Dropping it removes the icon and joins its thread within 2 s.
pub struct Tray {
    thread: Option<JoinHandle<()>>,
    state: Arc<Mutex<State>>,
}

impl Drop for Tray {
    fn drop(&mut self) {
        {
            let mut state = self.state.lock();
            state.stopping = true;
            state.post(STOP);
        }
        let Some(thread) = self.thread.take() else {
            return;
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while !thread.is_finished() {
            if Instant::now() >= deadline {
                eprintln!("Tray cleanup timed out; continuing shutdown.");
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if thread.join().is_err() {
            eprintln!("The tray thread panicked during shutdown.");
        }
    }
}
enum Event {
    Callback(WPARAM, LPARAM),
    Hotkey(WPARAM, LPARAM),
    ShortcutChanged,
    Recreate,
    ReloadIcon,
}
// Permanent identity: never change this GUID between versions or rebuilds.
const TRAY_GUID: GUID = GUID::from_u128(0xb48d722e_6be7_4f73_a636_cff1b93761c7);
/// The icon resource ID of `app/icons/app/tray.ico` in the host executable. Its `.rc` file must
/// use the same number.
pub const TRAY_ICON_RESOURCE: u16 = 2;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(super) fn set_app_identity() -> std::io::Result<()> {
    // One fixed, version-independent identity for the process, its windows, the tray and the
    // installer's shortcut. Set it before creating any UI (including the hidden tray HWND).
    let result = unsafe {
        SetCurrentProcessExplicitAppUserModelID(wide(td_core::app_dirs::APP_ID).as_ptr())
    };
    if result < 0 {
        Err(std::io::Error::other(format!(
            "Could not set the Companion AppUserModelID ({result:#x})."
        )))
    } else {
        Ok(())
    }
}

pub(super) fn open(url: &str) -> Result<(), CommonError> {
    let url = wide(url);
    let result = unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            url.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize <= 32 {
        Err(CommonError::Internal)
    } else {
        Ok(())
    }
}

pub(super) fn notify(message: &str) {
    if let Some(tx) = NOTICES.get() {
        let _ = tx.try_send(message.into());
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == STOP {
        // TrackPopupMenu runs a nested loop: close it too, so shutdown cannot
        // leave the tray thread waiting for the user to dismiss the menu.
        // SAFETY: The window proc runs on the tray thread, which owns the menu and queue.
        unsafe {
            EndMenu();
            PostQuitMessage(0);
        }
        return 0;
    }
    // Explorer may send messages directly to the window procedure, bypassing
    // GetMessage. Queue work so tray state stays thread-local and callbacks
    // cannot reenter it. A channel also preserves events during TrackPopupMenu's
    // nested message loop, which could consume private posted window messages.
    let forward = if msg == CALLBACK {
        #[cfg(feature = "test-hooks")]
        if native_probe() {
            eprintln!("native probe tray callback {w:#x} {l:#x}");
        }
        Some(Event::Callback(w, l))
    } else if msg == WM_HOTKEY && w == usize::from(HOTKEY_ID) {
        Some(Event::Hotkey(w, l))
    } else if msg == SHORTCUT_CHANGED {
        Some(Event::ShortcutChanged)
    } else if TASKBAR_CREATED.get().copied() == Some(msg) {
        Some(Event::Recreate)
    } else if matches!(msg, WM_DPICHANGED | WM_SETTINGCHANGE | WM_DISPLAYCHANGE) {
        Some(Event::ReloadIcon)
    } else {
        None
    };
    if let Some(event) = forward {
        if let Some(tx) = EVENTS.get()
            && tx.send(event).is_ok()
        {
            if matches!(msg, WM_HOTKEY | SHORTCUT_CHANGED)
                && POPUP.with_borrow_mut(|current| {
                    current
                        .as_mut()
                        .is_some_and(|popup| popup.interrupt(msg, w, l))
                })
            {
                // SAFETY: This callback runs inside TrackPopupMenu on the owning thread.
                unsafe { EndMenu() };
            }
            // SAFETY: This is the live HWND passed to its window procedure.
            unsafe { PostMessageW(hwnd, WM_NULL, 0, 0) };
        }
        return 0;
    }
    // SAFETY: Forward the parameters of this live window's callback unchanged.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn copy_wide<const N: usize>(out: &mut [u16; N], value: &str) {
    for (dest, src) in out.iter_mut().take(N - 1).zip(value.encode_utf16()) {
        *dest = src;
    }
}

/// The tray icon at the notification area's size for the current DPI: `LIM_SMALL` is
/// `SM_CXSMICON`, so 16, 20, 24 or 32 px, each drawn for its size in `tray.ico`. Called again
/// when the DPI or display changes.
unsafe fn load_icon() -> HICON {
    let mut icon = null_mut();
    let name = std::ptr::without_provenance(TRAY_ICON_RESOURCE.into());
    let result = unsafe { LoadIconMetric(GetModuleHandleW(null()), name, LIM_SMALL, &mut icon) };
    if result < 0 {
        eprintln!("Could not load the embedded tray icon ({result:#x}).");
    }
    icon
}

/// Traces tray callbacks for the native Windows checks when `TOUCHDECK_NATIVE_PROBE` is set.
#[cfg(feature = "test-hooks")]
fn native_probe() -> bool {
    static PROBING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *PROBING.get_or_init(|| std::env::var_os("TOUCHDECK_NATIVE_PROBE").is_some())
}

/// `NIF_GUID` while the icon is still identified by the app's GUID.
fn identity_flags(icon: &NOTIFYICONDATAW) -> u32 {
    let (id, app) = (&icon.guidItem, &TRAY_GUID);
    let same =
        (id.data1, id.data2, id.data3, id.data4) == (app.data1, app.data2, app.data3, app.data4);
    if same { NIF_GUID } else { 0 }
}

/// True when no other live instance of the app holds the tray, so an icon already registered
/// under the GUID was left by one that crashed. The first call, made before the first
/// `NIM_ADD`, claims a named mutex that the owning process holds until it exits; Windows
/// releases it if the process crashes. A process that finds it taken closes its handle, so the
/// mutex goes away with the owner.
fn sole_tray_owner() -> bool {
    static SOLE: OnceLock<bool> = OnceLock::new();
    *SOLE.get_or_init(|| {
        let name = wide(r"Local\OpenTouchDeck.TrayIcon");
        // SAFETY: `name` is a live nul-terminated string. The owner deliberately keeps its
        // handle open for the life of the process, which is what marks this instance as live.
        // A non-owner closes the handle it was given.
        unsafe {
            let mutex = CreateMutexW(null(), 0, name.as_ptr());
            if mutex.is_null() {
                return false;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                return false;
            }
            // The handle is leaked on purpose: holding it until exit is what marks this
            // instance as the live tray owner. Don't close it.
            true
        }
    })
}

fn add_icon(icon: &mut NOTIFYICONDATAW) {
    // Claim tray ownership before the first add, so a later instance can never mistake this
    // live icon for one a crashed instance left behind.
    let sole = sole_tray_owner();
    icon.uFlags = identity_flags(icon) | NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
    // SAFETY: The tray thread owns the window and icon and passes initialized icon data.
    let mut added = unsafe { Shell_NotifyIconW(NIM_ADD, icon) } != 0;
    if !added && icon.uFlags & NIF_GUID != 0 {
        // Explorer may not have been ready a moment ago, and a crashed instance can leave its
        // icon registered under the GUID. Try the GUID once more, clearing that stale icon
        // first unless another live instance owns it.
        // SAFETY: The same live notification data identifies the icon by its GUID.
        unsafe {
            if sole {
                Shell_NotifyIconW(NIM_DELETE, icon);
            }
            added = Shell_NotifyIconW(NIM_ADD, icon) != 0;
        }
        if added {
            eprintln!("Registered the tray icon by GUID on the second try.");
        }
    }
    if !added && icon.uFlags & NIF_GUID != 0 {
        // Explorer associates the GUID with the original executable path. A build
        // launched from a different path can still use its own HWND and icon ID.
        icon.guidItem = GUID::default();
        icon.uFlags &= !NIF_GUID;
        // SAFETY: The same live notification data now identifies the icon by HWND and ID.
        added = unsafe { Shell_NotifyIconW(NIM_ADD, icon) } != 0;
        if added {
            eprintln!(
                "Explorer refused the tray GUID. Registered the tray icon with the window ID."
            );
        }
    }
    if !added {
        eprintln!("Could not add the tray icon.");
        return;
    }
    icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    // SAFETY: The tray thread just added the icon and owns the initialized data.
    if unsafe { Shell_NotifyIconW(NIM_SETVERSION, icon) } == 0 {
        eprintln!("Could not set tray callback version 4.");
    }
}

/// Shows the menu and returns its choice unless it was dismissed or interrupted.
fn show_menu(
    icon: &NOTIFYICONDATAW,
    model: &Menu,
    handle: &Handle,
    mut x: i32,
    mut y: i32,
) -> Option<Choice> {
    // SAFETY: The tray thread owns icon.hWnd and the popup created here. Pointers passed to
    // Win32 refer to live values through each call, including the nul-terminated menu labels.
    unsafe {
        // Keyboard context activation can supply (-1, -1). Anchor to the icon,
        // including when it lives in the overflow area, rather than the mouse.
        if (x, y) == (-1, -1) {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: icon.hWnd,
                uID: icon.uID,
                guidItem: icon.guidItem,
            };
            let mut rect = std::mem::zeroed();
            if Shell_NotifyIconGetRect(&id, &mut rect) >= 0 {
                x = rect.left;
                y = rect.bottom;
            } else {
                let mut pos: POINT = std::mem::zeroed();
                GetCursorPos(&mut pos);
                x = pos.x;
                y = pos.y;
            }
        }
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        for item in model.items() {
            let mut flags = MF_STRING;
            if item.checked == Some(true) {
                flags |= MF_CHECKED;
            }
            if !item.enabled {
                flags |= MF_GRAYED;
            }
            AppendMenuW(
                menu,
                flags,
                usize::from(item.id),
                wide(&item.label).as_ptr(),
            );
            if item.default {
                SetMenuDefaultItem(menu, u32::from(item.id), 0);
            }
        }
        SetForegroundWindow(icon.hWnd);
        POPUP.with_borrow_mut(|current| {
            *current = Some(OpenPopup {
                handle: handle.clone(),
                registered: model.registered_shortcut,
                selection: Popup::default(),
            });
        });
        let action = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY,
            x,
            y,
            0,
            icon.hWnd,
            null(),
        );
        let popup = POPUP.with_borrow_mut(Option::take);
        DestroyMenu(menu);
        // Complete the Shell menu protocol even when Escape/outside-click
        // cancels it, so keyboard focus returns to the notification area.
        PostMessageW(icon.hWnd, WM_NULL, 0, 0);
        Shell_NotifyIconW(NIM_SETFOCUS, icon);
        popup.and_then(|popup| {
            let choice = u16::try_from(action).ok().and_then(|id| model.choose(id));
            popup.selection.finish(choice)
        })
    }
}

fn read_menu(actions: &Actions, registered_shortcut: Option<Shortcut>) -> Menu {
    let mut menu = Menu::read(&*actions.handle.desktop.startup);
    let devices = actions.handle.virtual_devices();
    menu.registered_shortcut = registered_shortcut;
    menu.virtual_device = devices.get().map(|settings| {
        let can_full_screen = matches!(
            &*devices.observe_display().borrow(),
            VirtualDisplayState::Floating(target)
                if target.device_id.as_str() == settings.id && target.can_full_screen()
        );
        VirtualDeviceMenu {
            id: settings.id,
            hidden: *devices.observe_hidden().borrow(),
            floating: settings.display == VirtualDisplay::Floating,
            can_full_screen,
        }
    });
    menu
}

#[derive(Default)]
struct TrayShortcut {
    applied: Option<ShortcutRequest>,
    registration: Registration,
}

impl TrayShortcut {
    fn active(&self, requested: ShortcutRequest) -> Option<Shortcut> {
        self.registration
            .active()
            .filter(|_| self.applied == Some(requested))
    }

    fn sync(&mut self, hwnd: HWND, devices: &VirtualDevices, request: ShortcutRequest) {
        if self.applied == Some(request) {
            return;
        }
        self.applied = Some(request);
        let status = self.registration.update(
            request.requested(),
            || unregister_shortcut(hwnd),
            |shortcut| {
                let (key, modifiers) = shortcut.win32_parts();
                // SAFETY: The tray thread owns this live window and uses an application hotkey ID.
                let registered =
                    unsafe { RegisterHotKey(hwnd, i32::from(HOTKEY_ID), modifiers, key) != 0 };
                if !registered {
                    eprintln!(
                        "Could not register the Virtual Device shortcut: {}",
                        std::io::Error::last_os_error()
                    );
                }
                registered
            },
        );
        devices.finish_shortcut_request(request, status);
    }
}

fn unregister_shortcut(hwnd: HWND) {
    // SAFETY: Called on the tray thread before destroying its window.
    unsafe { UnregisterHotKey(hwnd, i32::from(HOTKEY_ID)) };
}

fn balloon(icon: &mut NOTIFYICONDATAW, message: &str) {
    icon.uFlags = identity_flags(icon) | NIF_INFO;
    icon.szInfo.fill(0);
    copy_wide(&mut icon.szInfo, message);
    copy_wide(&mut icon.szInfoTitle, "Open TouchDeck");
    icon.dwInfoFlags = NIIF_INFO;
    // SAFETY: The tray thread owns the registered icon and its data stays live for the call.
    unsafe { Shell_NotifyIconW(NIM_MODIFY, icon) };
    icon.szInfo.fill(0);
}

pub(super) fn start(actions: Actions, runtime: tokio::runtime::Handle) -> Tray {
    let (tx, rx) = mpsc::sync_channel(16);
    let _ = NOTICES.set(tx);
    let (tx, events) = mpsc::channel();
    let _ = EVENTS.set(tx);
    let state = Arc::new(Mutex::new(State::default()));
    let thread_state = state.clone();
    // SAFETY: This thread creates, operates and destroys its own tray window and icon. Win32
    // receives initialized structures and pointers that stay live for the duration of the call.
    let thread = std::thread::spawn(move || unsafe {
        let taskbar_created = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
        if taskbar_created == 0 {
            eprintln!("Could not register the taskbar restart message.");
            return;
        }
        let _ = TASKBAR_CREATED.set(taskbar_created);
        let class = wide("OpenTouchDeckTray");
        let instance = GetModuleHandleW(null());
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..std::mem::zeroed()
        };
        if RegisterClassW(&wc) == 0 {
            return;
        }
        // A hidden top-level HWND, not HWND_MESSAGE: it must receive Explorer's
        // TaskbarCreated broadcast even while the app window is closed.
        let hwnd = CreateWindowExW(
            0,
            class.as_ptr(),
            class.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        {
            let mut state = thread_state.lock();
            // Shutdown can arrive before the thread has created its window.
            if state.stopping {
                DestroyWindow(hwnd);
                return;
            }
            state.hwnd = hwnd as isize;
        }
        let mut icon: NOTIFYICONDATAW = std::mem::zeroed();
        icon.cbSize = std::mem::size_of_val(&icon) as u32;
        icon.hWnd = hwnd;
        icon.guidItem = TRAY_GUID;
        icon.uCallbackMessage = CALLBACK;
        icon.hIcon = load_icon();
        if icon.hIcon.is_null() {
            thread_state.lock().hwnd = 0;
            DestroyWindow(hwnd);
            return;
        }
        copy_wide(&mut icon.szTip, "Open TouchDeck");
        add_icon(&mut icon);
        let devices = actions.handle.virtual_devices();
        let requests = devices.observe_shortcut_request();
        let mut pending = requests.clone();
        let event_window = thread_state.clone();
        let shortcut_waker = runtime.spawn(async move {
            while pending.changed().await.is_ok() {
                let state = event_window.lock();
                if state.stopping || state.hwnd == 0 {
                    break;
                }
                state.post(SHORTCUT_CHANGED);
            }
        });
        let mut shortcut = TrayShortcut::default();
        let request = *requests.borrow();
        shortcut.sync(hwnd, devices, request);
        let (device_tx, mut device_rx) = tokio::sync::mpsc::channel(16);
        let device_actions = actions.clone();
        let device_worker = runtime.spawn(async move {
            while let Some(choice) = device_rx.recv().await {
                if device_actions.handle.shutdown_requested() {
                    break;
                }
                let actions = device_actions.clone();
                if let Err(error) = tokio::task::spawn_blocking(move || actions.run(choice)).await {
                    eprintln!("Could not update the Virtual Device: {error}");
                }
            }
        });
        let run = |choice| {
            if matches!(choice, Choice::SetFloating { .. } | Choice::ToggleHidden) {
                if device_tx.try_send(choice).is_err() {
                    eprintln!("Could not update the Virtual Device from the tray.");
                }
            } else {
                actions.run(choice);
            }
        };
        let mut announced_hide = false;
        SetTimer(hwnd, 1, 100, None);
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if actions.handle.shutdown_requested() || thread_state.lock().stopping {
                break;
            }
            if let Ok(message) = rx.try_recv() {
                balloon(&mut icon, &message);
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            while let Ok(event) = events.try_recv() {
                match event {
                    Event::Recreate | Event::ReloadIcon => {
                        let next = load_icon();
                        if !next.is_null() {
                            let old = std::mem::replace(&mut icon.hIcon, next);
                            DestroyIcon(old);
                        }
                        if matches!(event, Event::Recreate) {
                            add_icon(&mut icon);
                        } else {
                            icon.uFlags = identity_flags(&icon) | NIF_ICON;
                            Shell_NotifyIconW(NIM_MODIFY, &icon);
                        }
                    }
                    Event::Hotkey(id, packed) => {
                        let active = shortcut.active(*requests.borrow());
                        if let Some(choice) = hotkey_choice(active, id, packed) {
                            run(choice);
                        }
                    }
                    Event::ShortcutChanged => {
                        let request = *requests.borrow();
                        shortcut.sync(hwnd, devices, request);
                    }
                    Event::Callback(w, l) => match activation(w, l) {
                        Some(Activation::Run(choice)) => run(choice),
                        Some(Activation::Menu { x, y }) => {
                            // Read Start at sign-in each time, so a change made in Windows'
                            // Startup apps list shows.
                            let model = read_menu(&actions, shortcut.active(*requests.borrow()));
                            if let Some(choice) = show_menu(&icon, &model, &actions.handle, x, y) {
                                run(choice);
                            }
                        }
                        None => {}
                    },
                }
            }
            if !announced_hide && devices.has_hidden_this_run() {
                announced_hide = true;
                balloon(
                    &mut icon,
                    &hide_balloon(shortcut.active(*requests.borrow())),
                );
            }
        }
        shortcut_waker.abort();
        device_worker.abort();
        if shortcut.registration.active().is_some() {
            unregister_shortcut(hwnd);
        }
        let request = *requests.borrow();
        devices.finish_shortcut_request(request, ShortcutStatus::Suspended);
        Shell_NotifyIconW(NIM_DELETE, &icon);
        DestroyIcon(icon.hIcon);
        KillTimer(hwnd, 1);
        // Serialize with the owner posting STOP; never post to a destroyed HWND.
        thread_state.lock().hwnd = 0;
        DestroyWindow(hwnd);
    });
    Tray {
        thread: Some(thread),
        state,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dropping_tray_wakes_and_joins_an_idle_window_thread() {
        let state = Arc::new(Mutex::new(State::default()));
        let thread_state = state.clone();
        let (ready, window) = mpsc::channel();
        let (finished, cleanup) = mpsc::channel();
        let thread = std::thread::spawn(move || unsafe {
            let class = wide("OpenTouchDeckTrayShutdownTest");
            let instance = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: class.as_ptr(),
                ..std::mem::zeroed()
            };
            assert_ne!(RegisterClassW(&wc), 0);
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            );
            assert!(!hwnd.is_null());
            thread_state.lock().hwnd = hwnd as isize;
            ready.send(()).unwrap();
            // No timer: only the owner's posted shutdown message can wake this loop.
            let mut msg = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                DispatchMessageW(&msg);
            }
            thread_state.lock().hwnd = 0;
            assert_ne!(DestroyWindow(hwnd), 0);
            UnregisterClassW(class.as_ptr(), instance);
            finished.send(()).unwrap();
        });
        let tray = Tray {
            thread: Some(thread),
            state,
        };
        window.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(tray);
        assert_eq!(cleanup.try_recv(), Ok(()), "cleanup finished before return");
    }

    #[test]
    fn a_stuck_tray_thread_cannot_block_exit() {
        let (release, stuck) = mpsc::channel();
        let (finished, cleanup) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            // Even a regression to an unbounded join must finish this test.
            let _ = stuck.recv_timeout(Duration::from_secs(5));
            finished.send(()).unwrap();
        });
        let state = Arc::new(Mutex::new(State::default()));
        let tray = Tray {
            thread: Some(thread),
            state: state.clone(),
        };
        drop(tray);
        assert!(
            state.lock().stopping,
            "shutdown also covers window creation"
        );
        assert_eq!(cleanup.try_recv(), Err(mpsc::TryRecvError::Empty));
        release.send(()).unwrap();
        cleanup.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
