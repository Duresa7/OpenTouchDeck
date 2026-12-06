use super::{Screens, connected, shown_name, sync, virtual_add::display_choices, wake};
use crate::{AppWindow, Choice, DevicePage, home};
use parking_lot::Mutex;
use slint::{ModelRc, SharedString, VecModel};
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
    sync::Arc,
};
use td_companion::{
    companion::Handle,
    devices::{
        Carrier, DeviceId, DeviceSummary, Notice, NoticeKind, VirtualDeviceError,
        VirtualDisplayState, VirtualDisplayUnavailable, duration_label, name_problem,
        start_after_choices,
    },
};
use td_core::settings::{Shortcut, ShortcutError, VirtualDeviceSettings, VirtualDisplay};
use td_host::monitors::MonitorSnapshot;
use tokio::sync::{mpsc, watch};

pub(crate) mod clock;
mod shortcut;

const BRIGHTNESS: [u8; 10] = [100, 90, 80, 70, 60, 50, 40, 30, 20, 10];
const SLEEP: [u32; 6] = [0, 300, 900, 1800, 3600, 7200];
const MISSING: &str = "missing";

/// View state for the Virtual Device page's global shortcut row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShortcutView {
    pub(crate) text: String,
    pub(crate) error: String,
    pub(crate) recording: bool,
}

/// Actions raised by the Virtual Device page's global shortcut row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShortcutAction {
    Change,
    Recorded(Result<Shortcut, ShortcutError>),
    Cancel,
    Reset,
}

type ShowVirtualHandler = Rc<dyn Fn()>;
type ShortcutHandler = Rc<dyn Fn(ShortcutAction)>;

#[derive(Default)]
pub(super) struct State {
    wired: Cell<bool>,
    display: RefCell<Option<watch::Receiver<VirtualDisplayState>>>,
    monitors: RefCell<Option<watch::Receiver<u64>>>,
    hidden: RefCell<Option<watch::Receiver<bool>>>,
    hidden_watcher: RefCell<Option<tokio::task::JoinHandle<()>>>,
    show_virtual: RefCell<Option<ShowVirtualHandler>>,
    shortcut: RefCell<Option<watch::Receiver<ShortcutView>>>,
    shortcut_watcher: RefCell<Option<tokio::task::JoinHandle<()>>>,
    on_shortcut: RefCell<Option<ShortcutHandler>>,
    shortcut_abandoned: Cell<bool>,
    work: OnceCell<mpsc::UnboundedSender<Request>>,
    data: Arc<Mutex<Data>>,
    open: RefCell<Option<DeviceId>>,
    shown_monitors: RefCell<MonitorSnapshot>,
    displays: Rc<VecModel<Choice>>,
    brightness: Rc<VecModel<SharedString>>,
    sleeps: Rc<VecModel<SharedString>>,
    brightness_values: RefCell<Vec<u8>>,
    after_values: RefCell<Vec<u32>>,
    sleep_values: RefCell<Vec<u32>>,
}

impl Drop for State {
    fn drop(&mut self) {
        if let Some(watcher) = self.hidden_watcher.get_mut().take() {
            watcher.abort();
        }
        if let Some(watcher) = self.shortcut_watcher.get_mut().take() {
            watcher.abort();
        }
    }
}

#[derive(Default)]
struct Data {
    monitors: MonitorSnapshot,
    saved: Option<VirtualDeviceSettings>,
    removing: Option<DeviceId>,
    notice: Option<(DeviceId, Notice)>,
    /// Why the typed name can't be the Virtual Device's.
    name_problem: Option<(DeviceId, String)>,
    /// Counts the names saved, so a screen can confirm each one.
    name_saved: u64,
    /// Counts the changes saved, so a screen can confirm each one beside its row.
    saves: u64,
}

enum Request {
    Read,
    Show,
    /// Shows a clock on the Virtual Device without saving it.
    PreviewClock {
        id: DeviceId,
        clock: td_core::settings::ClockSettings,
    },
    Change {
        id: DeviceId,
        name: String,
        change: Change,
    },
}

enum Change {
    Name(String),
    Display(VirtualDisplay),
    Sleep(u32),
    Clock(td_core::settings::ClockSettings),
    Remove,
}

impl State {
    fn send(&self, request: Request) {
        if let Some(work) = self.work.get() {
            let _ = work.send(request);
        }
    }
}

impl Screens {
    pub(super) fn wire_virtual_page(self: &Rc<Self>, ui: &AppWindow) {
        let state = &self.virtual_page;
        let display = self.handle.virtual_devices().observe_display();
        self.watch("virtual-page-display".into(), display.clone());
        *state.display.borrow_mut() = Some(display);
        let monitors = self.handle.virtual_devices().observe_monitors();
        self.watch("virtual-page-monitors".into(), monitors.clone());
        *state.monitors.borrow_mut() = Some(monitors);

        // Keep disk writes and monitor queries off the UI thread and in the order selected.
        // Each click queues at most one request, and reads follow display or monitor changes.
        let (send, mut requests) = mpsc::unbounded_channel();
        let _ = state.work.set(send);
        let handle = self.handle.clone();
        let data = state.data.clone();
        let worker = self.runtime.spawn(async move {
            while let Some(request) = requests.recv().await {
                let (handle, data) = (handle.clone(), data.clone());
                if tokio::task::spawn_blocking(move || perform(&handle, &data, request))
                    .await
                    .is_err()
                {
                    break;
                }
                wake();
            }
        });
        self.workers.borrow_mut().push(worker);
        state.send(Request::Read);

        let hidden = self.handle.virtual_devices().observe_hidden();
        let show = state.work.get().cloned();
        self.bind_virtual_hidden(hidden, move || {
            if let Some(show) = &show {
                let _ = show.send(Request::Show);
            }
        });
        let (actions, requests) = mpsc::channel(8);
        let (cancels, cancelled) = watch::channel(0);
        let (view, updates) = watch::channel(ShortcutView {
            text: self.handle.virtual_devices().shortcut().to_string(),
            ..Default::default()
        });
        let handle = self.handle.clone();
        let worker = self
            .runtime
            .spawn(shortcut::run(handle, view, requests, cancelled));
        self.workers.borrow_mut().push(worker);
        self.bind_virtual_shortcut(updates, move |action| {
            if action == ShortcutAction::Cancel {
                cancels.send_modify(|generation| *generation = generation.wrapping_add(1));
            } else if let Err(error) = actions.try_send((*cancels.borrow(), action)) {
                eprintln!("Open TouchDeck: couldn't queue the shortcut action: {error}");
            }
        });
        state.wired.set(true);

        ui.set_device_displays(ModelRc::from(state.displays.clone()));
        ui.set_brightness_choices(ModelRc::from(state.brightness.clone()));
        ui.set_sleep_choices(ModelRc::from(state.sleeps.clone()));
        on!(self, ui, on_show_virtual_device, |s| {
            let show = s.virtual_page.show_virtual.borrow().clone();
            if let Some(show) = show {
                show();
            }
        });
        on!(self, ui, on_shortcut_change, |s| {
            s.virtual_page.shortcut_abandoned.set(false);
            s.dispatch_shortcut(ShortcutAction::Change);
        });
        on!(
            self,
            ui,
            on_shortcut_recorded,
            |s, key: SharedString, ctrl: bool, alt: bool, shift: bool, meta: bool| {
                s.dispatch_shortcut(ShortcutAction::Recorded(shortcut::record_key(
                    &key, ctrl, alt, shift, meta,
                )));
            }
        );
        on!(self, ui, on_shortcut_cancel, |s| {
            s.dispatch_shortcut(ShortcutAction::Cancel);
        });
        on!(self, ui, on_shortcut_reset, |s| {
            s.dispatch_shortcut(ShortcutAction::Reset);
        });
        on!(self, ui, on_set_display, |s, value: SharedString| {
            let display = if value == "floating" {
                Some(VirtualDisplay::Floating)
            } else {
                let monitors = s.virtual_page.shown_monitors.borrow();
                value
                    .strip_prefix("monitor:")
                    .and_then(|i| i.parse::<usize>().ok())
                    .and_then(|i| monitors.0.get(i))
                    .map(|m| VirtualDisplay::Monitor(m.id.clone()))
            };
            if let (Some(device), Some(display)) = (s.selected_virtual(), display) {
                s.change_virtual(&device, Change::Display(display));
            }
        });
        on!(self, ui, on_set_brightness, |s, index: i32| {
            let values = s.virtual_page.brightness_values.borrow();
            if let (Some(device), Some(value)) = (s.selected_virtual(), at(&values, index)) {
                s.clear_virtual_notice(&device);
                let settings = s.settings(&device.id);
                s.spawn(async move {
                    settings.set_brightness(value).await;
                });
            }
        });
        on!(self, ui, on_set_sleep, |s, index: i32| {
            let values = s.virtual_page.sleep_values.borrow();
            if let (Some(device), Some(value)) = (s.selected_virtual(), at(&values, index)) {
                s.change_virtual(&device, Change::Sleep(value));
            }
        });
        on!(
            self,
            ui,
            on_set_virtual_clock,
            |s, value: crate::ClockSettings| {
                s.set_virtual_clock(&value);
            }
        );
        on!(self, ui, on_remove_virtual, |s| {
            if let Some(device) = s.selected_virtual() {
                {
                    let mut data = s.virtual_page.data.lock();
                    if data.removing.is_some() {
                        return;
                    }
                    data.removing = Some(device.id.clone());
                }
                s.change_virtual(&device, Change::Remove);
                s.refresh();
            }
        });
    }

    /// Connects the Virtual Device page's hidden banner and Show button to a `watch` channel and
    /// callback.
    pub(crate) fn bind_virtual_hidden(
        &self,
        hidden: watch::Receiver<bool>,
        on_show: impl Fn() + 'static,
    ) {
        let watcher = self.watch_view(hidden.clone());
        if let Some(previous) = self
            .virtual_page
            .hidden_watcher
            .borrow_mut()
            .replace(watcher)
        {
            previous.abort();
        }
        *self.virtual_page.hidden.borrow_mut() = Some(hidden);
        *self.virtual_page.show_virtual.borrow_mut() = Some(Rc::new(on_show));
        if self.virtual_page.wired.get() {
            self.refresh();
        }
    }

    /// Connects the Virtual Device page's shortcut row to a `watch` channel and action callback.
    pub(crate) fn bind_virtual_shortcut(
        &self,
        view: watch::Receiver<ShortcutView>,
        on_action: impl Fn(ShortcutAction) + 'static,
    ) {
        self.abandon_virtual_shortcut();
        let watcher = self.watch_view(view.clone());
        if let Some(previous) = self
            .virtual_page
            .shortcut_watcher
            .borrow_mut()
            .replace(watcher)
        {
            previous.abort();
        }
        *self.virtual_page.shortcut.borrow_mut() = Some(view);
        *self.virtual_page.on_shortcut.borrow_mut() = Some(Rc::new(on_action));
        if self.virtual_page.wired.get() {
            self.refresh();
        }
    }

    pub(super) fn abandon_virtual_shortcut(&self) {
        if self.virtual_page.open.borrow().is_some()
            && !self.virtual_page.shortcut_abandoned.replace(true)
        {
            self.dispatch_shortcut(ShortcutAction::Cancel);
            if let Some(ui) = self.ui.upgrade() {
                ui.set_shortcut_recording(false);
            }
        }
    }

    fn dispatch_shortcut(&self, action: ShortcutAction) {
        let callback = self.virtual_page.on_shortcut.borrow().clone();
        if let Some(callback) = callback {
            callback(action);
        }
    }

    fn selected_virtual(&self) -> Option<DeviceSummary> {
        self.selected()
            .filter(|d| d.carrier == Some(Carrier::Virtual))
    }

    fn change_virtual(&self, device: &DeviceSummary, change: Change) {
        self.virtual_page.send(Request::Change {
            id: device.id.clone(),
            name: shown_name(device),
            change,
        });
    }

    /// Checks a new name for the Virtual Device and saves it in its settings on this PC.
    pub(super) fn rename_virtual(&self, device: &DeviceSummary, text: &str) {
        let problem = name_problem(text).map(|p| p.settings_text().to_owned());
        let current = self
            .virtual_page
            .data
            .lock()
            .saved
            .as_ref()
            .filter(|saved| saved.id == device.id.as_str())
            .map_or_else(|| shown_name(device), |saved| saved.name.clone());
        {
            let mut data = self.virtual_page.data.lock();
            data.name_problem = problem.clone().map(|text| (device.id.clone(), text));
            if problem.is_none() && text != current {
                data.notice = None;
            }
        }
        if problem.is_none() && text != current {
            self.change_virtual(device, Change::Name(text.to_owned()));
        }
        self.refresh();
    }

    pub(super) fn clear_virtual_notice(&self, device: &DeviceSummary) {
        if device.carrier == Some(Carrier::Virtual) {
            self.virtual_page.data.lock().notice = None;
        }
    }

    pub(super) fn set_virtual_after(&self, device: &DeviceSummary, index: i32) {
        if let Some(seconds) = at(&self.virtual_page.after_values.borrow(), index) {
            self.clear_virtual_notice(device);
            let settings = self.settings(&device.id);
            self.spawn(async move {
                settings.set_idle_timeout(seconds).await;
            });
        }
    }

    pub(super) fn refresh_virtual_page(
        &self,
        ui: &AppWindow,
        device: Option<&DeviceSummary>,
    ) -> Option<DevicePage> {
        let state = &self.virtual_page;
        let id = device.map(|device| device.id.clone());
        let opened = *state.open.borrow() != id;
        if opened {
            self.abandon_virtual_shortcut();
            *state.open.borrow_mut() = id;
            ui.set_confirming_remove(false);
        }

        let hidden = state
            .hidden
            .borrow_mut()
            .as_mut()
            .is_some_and(|receiver| *receiver.borrow_and_update());
        ui.set_virtual_hidden(device.is_some() && hidden);
        // The Devices card says "Hidden" whichever page is open.
        ui.set_virtual_device_hidden(hidden);

        let shortcut = state
            .shortcut
            .borrow_mut()
            .as_mut()
            .map(|receiver| receiver.borrow_and_update().clone())
            .unwrap_or_default();
        if device.is_some() {
            ui.set_shortcut_text(shortcut.text.into());
            ui.set_shortcut_error(shortcut.error.into());
            ui.set_shortcut_recording(
                shortcut.recording
                    && ui.get_sub().starts_with("device:")
                    && !state.shortcut_abandoned.get(),
            );
        } else {
            ui.set_shortcut_text(SharedString::new());
            ui.set_shortcut_error(SharedString::new());
            ui.set_shortcut_recording(false);
        }

        let device = device?;
        let monitors_changed = state
            .monitors
            .borrow_mut()
            .as_mut()
            .is_some_and(|receiver| {
                let changed = receiver.has_changed().unwrap_or(false);
                if changed {
                    let _ = *receiver.borrow_and_update();
                }
                changed
            });
        let display = {
            let mut receiver = state.display.borrow_mut();
            let receiver = receiver.as_mut()?;
            if opened || monitors_changed || receiver.has_changed().unwrap_or(false) {
                let display = receiver.borrow_and_update().clone();
                state.send(Request::Read);
                display
            } else {
                receiver.borrow().clone()
            }
        };

        let (name_problem, name_saved, saves) = {
            let data = state.data.lock();
            (
                data.name_problem
                    .as_ref()
                    .filter(|(id, _)| id == &device.id)
                    .map(|(_, text)| text.clone()),
                data.name_saved,
                data.saves,
            )
        };
        let (monitors, saved, removing, notice) = {
            let data = state.data.lock();
            (
                data.monitors.clone(),
                data.saved
                    .as_ref()
                    .filter(|saved| saved.id == device.id.as_str())
                    .cloned(),
                data.removing.as_ref() == Some(&device.id),
                data.notice
                    .as_ref()
                    .filter(|(id, _)| id == &device.id)
                    .map(|(_, notice)| notice.clone()),
            )
        };
        let selected = saved.as_ref();
        let choice = selected.map_or_else(String::new, |s| display_value(&monitors, s));
        let missing = selected.filter(|_| choice == MISSING).map(|saved| Choice {
            value: MISSING.into(),
            label: saved.monitor_name.as_deref().unwrap_or("Monitor").into(),
            hint: "Not connected".into(),
        });
        let choices = display_choices(&monitors, missing);
        *state.shown_monitors.borrow_mut() = monitors;
        sync(&state.displays, choices);

        let settings = self.settings(&device.id).view();
        clock::show(
            ui,
            &saved.as_ref().map(|s| s.clock).unwrap_or_default(),
            td_virtual::system_clock_locale(),
        );
        let saved_idle = saved.map(|s| s.idle).unwrap_or_default();
        let shown = settings.shown.as_ref();
        let frame = shown.and_then(|s| s.photo_frame.as_ref());
        let photo_on = frame.map_or(saved_idle.photo_frame_enabled, |f| f.enabled);
        let after = if photo_on {
            frame.map_or(saved_idle.photo_timeout_s, |f| f.timeout_s)
        } else {
            shown.map_or(saved_idle.idle_timeout_s, |s| s.idle_timeout_s)
        };
        let brightness = shown
            .and_then(|s| s.brightness)
            .unwrap_or(saved_idle.brightness);
        let sleep = saved_idle.sleep_after_s;
        let mut brightness_values = including(&BRIGHTNESS, brightness);
        brightness_values.reverse();
        let sleep_values = including(&SLEEP, sleep);
        let after_values = start_after_choices(after);
        let brightness_index = select_index(&brightness_values, brightness);
        let after_index = select_index(&after_values, after);
        let sleep_index = select_index(&sleep_values, sleep);
        sync(
            &state.brightness,
            brightness_values
                .iter()
                .map(|value| format!("{value}%").into())
                .collect(),
        );
        sync(
            &self.models.after,
            after_values
                .iter()
                .map(|&value| duration_label(value).into())
                .collect(),
        );
        sync(
            &state.sleeps,
            sleep_values
                .iter()
                .map(|&value| {
                    if value == 0 {
                        "Never".into()
                    } else {
                        duration_label(value).into()
                    }
                })
                .collect(),
        );
        *state.brightness_values.borrow_mut() = brightness_values;
        *state.after_values.borrow_mut() = after_values;
        *state.sleep_values.borrow_mut() = sleep_values;

        let name = shown_name(device);
        let editable = connected(device) && settings.editable();
        let notice = notice.or(settings.notice);
        Some(DevicePage {
            virtual_device: true,
            id: device.id.as_str().into(),
            name: name.as_str().into(),
            // A rename reaches the Devices list at once, so the shown name is the saved one.
            name_value: name.as_str().into(),
            name_hint: name_problem.clone().unwrap_or_default().into(),
            name_invalid: name_problem.is_some(),
            name_disabled: removing,
            name_saved: name_saved as i32,
            saves: saves as i32,
            status: home::status(&device.link, device.carrier).0.into(),
            offline: match display {
                VirtualDisplayState::Unavailable(VirtualDisplayUnavailable::MonitorDisconnected) =>
                    "Its monitor isn't connected. Plug it in again, or choose another under Monitor.",
                VirtualDisplayState::Unavailable(VirtualDisplayUnavailable::DiscoveryFailed) =>
                    "Couldn't read this PC's monitors. Restart Open TouchDeck, then retry.",
                _ => "",
            }.into(),
            editable,
            display: choice.into(),
            brightness_index,
            sleep_index,
            removing,
            photo_on,
            photo_enabled: editable && frame.is_some(),
            photo_hint: format!("Pictures from a folder on this PC when {name} sits idle. When it's off, {name} shows a clock.").into(),
            after_index,
            folder: frame.and_then(|f| f.folder.as_deref()).unwrap_or("No folder chosen").into(),
            folder_hint: "Pictures stay on this PC.".into(),
            folder_problem: settings.folder_problem.unwrap_or_default().into(),
            can_pick: true,
            notice: notice.as_ref().map_or("", |n| n.text.as_str()).into(),
            notice_kind: match notice.as_ref().map(|n| n.kind) {
                Some(NoticeKind::Ok) => "ok",
                Some(NoticeKind::Error) => "error",
                _ => "info",
            }.into(),
            notice_detail: notice.and_then(|n| n.detail).unwrap_or_default().into(),
            ..Default::default()
        })
    }
}

fn perform(handle: &Handle, data: &Mutex<Data>, request: Request) {
    let devices = handle.virtual_devices();
    if matches!(request, Request::Show) {
        if let Err(error) = devices.set_hidden(false) {
            eprintln!("Open TouchDeck: couldn't show the Virtual Device: {error}");
        }
        return;
    }
    if let Request::PreviewClock { id, clock } = request {
        // A preview of a device that just went away has nothing to show.
        let _ = devices.preview_clock(id.as_str(), clock);
        return;
    }
    let Request::Change { id, name, change } = request else {
        let monitors = devices.list_monitors().unwrap_or_default();
        let saved = devices.get();
        let mut data = data.lock();
        data.monitors = monitors;
        data.saved = saved;
        return;
    };
    let removing = matches!(change, Change::Remove);
    let renaming = matches!(change, Change::Name(_));
    let (result, refresh) = match change {
        Change::Name(next) => (devices.set_name(id.as_str(), &next), false),
        Change::Display(display) => {
            let result = devices.set_display(id.as_str(), display).map(|_| ());
            let refresh = result.is_err();
            (result, refresh)
        }
        Change::Sleep(seconds) => (devices.set_sleep_after(id.as_str(), seconds), false),
        Change::Clock(clock) => (devices.set_clock(id.as_str(), clock), false),
        Change::Remove => {
            let result = match devices.remove(id.as_str()) {
                Err(error @ VirtualDeviceError::LayoutCleanup(_)) => {
                    eprintln!("Companion: {error}");
                    Ok(())
                }
                result => result,
            };
            (result, false)
        }
    };
    let monitors = refresh.then(|| devices.list_monitors().unwrap_or_default());
    let saved = devices.get();
    let mut data = data.lock();
    if let Some(monitors) = monitors {
        data.monitors = monitors;
    }
    data.saved = saved;
    if removing {
        data.removing = None;
    }
    if renaming && result.is_ok() {
        data.name_saved += 1;
    }
    if result.is_ok() && !removing {
        data.saves += 1;
    }
    data.notice = match result {
        Ok(()) if removing => None,
        Ok(()) => Some((
            id,
            Notice {
                kind: NoticeKind::Ok,
                text: "Saved".into(),
                detail: None,
                event: "saved",
            },
        )),
        Err(error) => Some((
            id,
            Notice {
                kind: NoticeKind::Error,
                text: if removing {
                    format!("Couldn't remove {name}. Retry, or restart Open TouchDeck.")
                } else {
                    format!("Couldn't save to {name}. Check that it's plugged in, then retry.")
                },
                detail: Some(error.to_string()),
                event: "save-failed",
            },
        )),
    };
}

fn monitor_index(snapshot: &MonitorSnapshot, display: &VirtualDisplay) -> Option<usize> {
    snapshot.0.iter().position(|monitor| match display {
        VirtualDisplay::Monitor(id) => &monitor.id == id,
        VirtualDisplay::Primary => monitor.primary,
        VirtualDisplay::Floating => false,
    })
}

fn display_value(snapshot: &MonitorSnapshot, saved: &VirtualDeviceSettings) -> String {
    match saved.display {
        VirtualDisplay::Floating => "floating".into(),
        _ => monitor_index(snapshot, &saved.display)
            .map_or_else(|| MISSING.into(), |index| format!("monitor:{index}")),
    }
}

fn including<T: Copy + Ord>(steps: &[T], value: T) -> Vec<T> {
    let mut values = steps.to_vec();
    if !values.contains(&value) {
        values.push(value);
    }
    values.sort_unstable();
    values
}

fn select_index<T: PartialEq>(values: &[T], value: T) -> i32 {
    values
        .iter()
        .position(|v| *v == value)
        .map_or(-1, |i| i as i32)
}

fn at<T: Copy>(values: &[T], index: i32) -> Option<T> {
    values.get(usize::try_from(index).ok()?).copied()
}
