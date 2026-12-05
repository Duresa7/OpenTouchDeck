use super::{Screens, connected, shown_name, sync, wake};
use crate::{AppWindow, Choice, DevicePage, home};
use slint::{ModelRc, SharedString, VecModel};
use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::{Arc, Mutex},
};
use td_companion::{
    companion::Handle,
    devices::{
        Carrier, DeviceId, DeviceSummary, Notice, NoticeKind, VirtualDeviceError,
        VirtualDisplayState, VirtualDisplayUnavailable, duration_label, start_after_choices,
    },
};
use td_core::settings::{VirtualDeviceSettings, VirtualDisplay};
use td_host::monitors::MonitorSnapshot;
use tokio::sync::{mpsc, watch};

const BRIGHTNESS: [u8; 10] = [100, 90, 80, 70, 60, 50, 40, 30, 20, 10];
const SLEEP: [u32; 6] = [0, 300, 900, 1800, 3600, 7200];

#[derive(Default)]
pub(super) struct State {
    display: RefCell<Option<watch::Receiver<VirtualDisplayState>>>,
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

#[derive(Default)]
struct Data {
    monitors: MonitorSnapshot,
    saved: Option<VirtualDeviceSettings>,
    removing: Option<DeviceId>,
    notice: Option<(DeviceId, Notice)>,
}

enum Request {
    Read,
    Change {
        id: DeviceId,
        name: String,
        change: Change,
    },
}

enum Change {
    Display(VirtualDisplay),
    Sleep(u32),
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

        // Keep disk writes and monitor queries off the UI thread and in the order selected.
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

        ui.set_device_displays(ModelRc::from(state.displays.clone()));
        ui.set_brightness_choices(ModelRc::from(state.brightness.clone()));
        ui.set_sleep_choices(ModelRc::from(state.sleeps.clone()));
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
        on!(self, ui, on_remove_virtual, |s| {
            if let Some(device) = s.selected_virtual() {
                {
                    let mut data = s.virtual_page.data.lock().unwrap();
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

    pub(super) fn clear_virtual_notice(&self, device: &DeviceSummary) {
        if device.carrier == Some(Carrier::Virtual) {
            self.virtual_page.data.lock().unwrap().notice = None;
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
            *state.open.borrow_mut() = id;
            ui.set_confirming_remove(false);
        }

        let device = device?;
        let display = {
            let mut receiver = state.display.borrow_mut();
            let receiver = receiver.as_mut()?;
            if opened || receiver.has_changed().unwrap_or(false) {
                let display = receiver.borrow_and_update().clone();
                state.send(Request::Read);
                display
            } else {
                receiver.borrow().clone()
            }
        };

        let (monitors, saved, removing, notice) = {
            let data = state.data.lock().unwrap();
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
        let choices = page_display_choices(&monitors, selected);
        *state.shown_monitors.borrow_mut() = monitors;
        sync(&state.displays, choices);

        let settings = self.settings(&device.id).view();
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
            status: home::status(&device.link, device.carrier).0.into(),
            offline: match display {
                VirtualDisplayState::Unavailable(VirtualDisplayUnavailable::MonitorDisconnected) =>
                    "Its monitor isn't connected. Plug it in again, or choose another under Shows on.",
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
    let Request::Change { id, name, change } = request else {
        let monitors = devices.list_monitors().unwrap_or_default();
        let saved = devices.get();
        let mut data = data.lock().unwrap();
        data.monitors = monitors;
        data.saved = saved;
        return;
    };
    let removing = matches!(change, Change::Remove);
    let (result, refresh) = match change {
        Change::Display(display) => {
            let result = devices.set_display(id.as_str(), display).map(|_| ());
            let refresh = result.is_err();
            (result, refresh)
        }
        Change::Sleep(seconds) => (devices.set_sleep_after(id.as_str(), seconds), false),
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
    let mut data = data.lock().unwrap();
    if let Some(monitors) = monitors {
        data.monitors = monitors;
    }
    data.saved = saved;
    if removing {
        data.removing = None;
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
        // Use the next index for the checked row whose monitor is missing. It has no target.
        _ => format!(
            "monitor:{}",
            monitor_index(snapshot, &saved.display).unwrap_or(snapshot.0.len())
        ),
    }
}

fn page_display_choices(
    snapshot: &MonitorSnapshot,
    selected: Option<&VirtualDeviceSettings>,
) -> Vec<Choice> {
    let mut names = BTreeMap::<&str, usize>::new();
    let mut choices: Vec<_> = snapshot
        .0
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            let name = monitor.friendly_name.as_str();
            let count = names.entry(name).or_default();
            *count += 1;
            let label = if *count == 1 {
                name.to_owned()
            } else {
                format!("{name} ({count})")
            };
            let bounds = monitor.bounds_px;
            let mut hint = format!("{} × {}", bounds.w, bounds.h);
            if monitor.primary {
                hint.push_str(" · Your main display. The Virtual Device covers all of it.");
            }
            Choice {
                value: format!("monitor:{index}").into(),
                label: label.into(),
                hint: hint.into(),
            }
        })
        .collect();
    if let Some(saved) = selected
        && saved.display != VirtualDisplay::Floating
        && monitor_index(snapshot, &saved.display).is_none()
    {
        choices.push(Choice {
            value: display_value(snapshot, saved).into(),
            label: saved.monitor_name.as_deref().unwrap_or("Monitor").into(),
            hint: "Not connected".into(),
        });
    }
    choices.push(Choice {
        value: "floating".into(),
        label: "Floating window".into(),
        hint: "A window you can move and resize, for a PC with no spare monitor.".into(),
    });
    choices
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
