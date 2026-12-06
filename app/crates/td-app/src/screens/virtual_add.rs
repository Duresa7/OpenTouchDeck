//! The Add Virtual Device form and its background work.
use super::{Screens, connected, shown_name, wake};
use crate::{AppWindow, Choice, DevicePage, VirtualAdd, VirtualForm, nav::Place};
use slint::{ModelRc, SharedString, VecModel};
use std::{collections::BTreeMap, rc::Rc, time::Duration};
use td_companion::{
    companion::{Change, Handle, RecvError},
    devices::{Carrier, DeviceId, DeviceSummary, LayoutSource, VirtualDeviceError, name_problem},
    editor::NewLayout,
    jobs::JobState,
};
use td_core::{
    Layout, Orientation,
    settings::{VirtualDeviceSettings, VirtualDisplay},
};
use td_host::monitors::{MonitorError, MonitorSnapshot};
use tokio::sync::oneshot::{self, Receiver, error::TryRecvError};

const FLOATING: &str = "floating";
const MONITOR_PREFIX: &str = "monitor:";
const STARTER: &str = "starter";
const BLANK: &str = "blank";
const MONITORS_PROBLEM: &str =
    "Couldn't read this PC's monitors. You can still use a floating window.";
const MONITOR_GONE: &str = "That monitor isn't connected anymore. Choose another.";
const ADD_ERROR: &str = "Couldn't add the Virtual Device. Retry, or restart Open TouchDeck.";
const LAYOUT_WAIT: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct State {
    supported: Option<bool>,
    support_read: Option<Receiver<Monitors>>,
    open: Option<OpenForm>,
    notice: Option<Added>,
}

enum Monitors {
    Available(MonitorSnapshot),
    Failed,
    Unsupported,
}

impl Monitors {
    fn read(handle: &Handle) -> Self {
        match handle.virtual_devices().list_monitors() {
            Ok(snapshot) => Self::Available(snapshot),
            Err(MonitorError::NotSupported) => Self::Unsupported,
            Err(_) => Self::Failed,
        }
    }

    fn show(&self, ui: &AppWindow, form: &mut VirtualForm) {
        let empty = MonitorSnapshot::default();
        let snapshot = match self {
            Self::Available(snapshot) => snapshot,
            _ => &empty,
        };
        let preferred = (snapshot.0.len() > 1)
            .then(|| snapshot.0.iter().position(|m| !m.primary))
            .flatten();
        form.display = preferred.map_or_else(|| FLOATING.into(), monitor_value);
        form.monitors_problem = match self {
            Self::Failed => MONITORS_PROBLEM.into(),
            _ => SharedString::new(),
        };
        ui.set_add_displays(ModelRc::new(VecModel::from(display_choices(
            snapshot, None,
        ))));
    }

    fn resolve(&self, value: &str) -> Option<(VirtualDisplay, Orientation)> {
        if value == FLOATING {
            return Some((VirtualDisplay::Floating, td_virtual::orientation(800, 480)));
        }
        let Self::Available(snapshot) = self else {
            return None;
        };
        let index: usize = value.strip_prefix(MONITOR_PREFIX)?.parse().ok()?;
        let monitor = snapshot.0.get(index)?;
        let bounds = monitor.bounds_px;
        Some((
            VirtualDisplay::Monitor(monitor.id.clone()),
            td_virtual::orientation(bounds.w, bounds.h),
        ))
    }
}

fn monitor_value(index: usize) -> SharedString {
    format!("{MONITOR_PREFIX}{index}").into()
}

/// Shared with the Device page, which can also supply the saved choice for a disconnected monitor.
pub(super) fn display_choices(snapshot: &MonitorSnapshot, selected: Option<Choice>) -> Vec<Choice> {
    let mut names = BTreeMap::new();
    let mut choices: Vec<_> = snapshot
        .0
        .iter()
        .enumerate()
        .map(|(index, monitor)| {
            let count = names.entry(monitor.friendly_name.as_str()).or_insert(0);
            *count += 1;
            let label = if *count == 1 {
                monitor.friendly_name.as_str().into()
            } else {
                format!("{} ({count})", monitor.friendly_name).into()
            };
            let bounds = monitor.bounds_px;
            let mut hint = format!("{} × {}", bounds.w, bounds.h);
            if monitor.primary {
                hint.push_str(" · Your main display. The Virtual Device covers all of it.");
            }
            Choice {
                value: monitor_value(index),
                label,
                hint: hint.into(),
            }
        })
        .collect();
    choices.extend(selected);
    choices.push(choice(
        FLOATING,
        "Floating window",
        "A window you can move and resize, for a PC with no spare monitor.",
    ));
    choices
}

fn choice(value: &str, label: &str, hint: &str) -> Choice {
    Choice {
        value: value.into(),
        label: label.into(),
        hint: hint.into(),
    }
}

struct OpenForm {
    /// Where the window was when the form opened; moving away closes it.
    from: Place,
    monitors: Option<Monitors>,
    monitor_read: Option<Receiver<Monitors>>,
    copy_sources: Vec<CopySource>,
    copies: Vec<CopyLayout>,
    copy_read: Option<Receiver<Vec<(CopySource, Layout)>>>,
    adding: Option<Receiver<AddResult>>,
}

/// The part of a Device summary that can change whether a Layout is available to copy.
#[derive(Clone, PartialEq, Eq)]
struct CopySource {
    id: DeviceId,
    orientation: Orientation,
    kind: LayoutSource,
}

struct CopyLayout {
    source: CopySource,
    choice: Choice,
    layout: Layout,
}

enum StartingLayout {
    Template(NewLayout),
    Copy(Layout),
}

enum AddResult {
    Added(Added),
    AlreadyConfigured,
    MonitorGone(Monitors),
    Failed(String),
}

struct Added {
    id: String,
    notice: String,
    kind: &'static str,
}

enum SendResult {
    Sent,
    BluetoothRefused,
    NotSent,
}

impl Screens {
    #[cfg(test)]
    pub(crate) fn virtual_add_support(&self) -> Option<bool> {
        self.virtual_add.borrow().supported
    }

    #[cfg(test)]
    pub(crate) async fn await_virtual_add_for_test(&self) {
        let result = self
            .virtual_add
            .borrow_mut()
            .open
            .as_mut()
            .unwrap()
            .adding
            .take()
            .unwrap();
        let result = result.await.unwrap();
        let (send, recv) = oneshot::channel();
        assert!(send.send(result).is_ok());
        self.virtual_add.borrow_mut().open.as_mut().unwrap().adding = Some(recv);
    }

    #[cfg(test)]
    pub(crate) fn virtual_add_copy_for_test(&self, id: &DeviceId) -> Option<Layout> {
        self.virtual_add
            .borrow()
            .open
            .as_ref()?
            .copies
            .iter()
            .find(|copy| &copy.source.id == id)
            .map(|copy| copy.layout.clone())
    }

    #[cfg(test)]
    pub(crate) fn virtual_add_copy_read_pending_for_test(&self) -> bool {
        self.virtual_add
            .borrow()
            .open
            .as_ref()
            .unwrap()
            .copy_read
            .is_some()
    }

    pub(super) fn wire_virtual_add(self: &Rc<Self>, ui: &AppWindow) {
        let support_read = self.read_virtual_add_monitors();
        self.virtual_add.borrow_mut().support_read = Some(support_read);

        on!(self, ui, on_add_virtual, |s| s.open_virtual_add());
        on!(self, ui, on_add_name_edited, |s, name: SharedString| s
            .edit_virtual_add(|form| {
                form.name_problem = name_problem(&name)
                    .map(|problem| problem.setup_text())
                    .unwrap_or_default()
                    .into();
                form.name = name;
            }));
        on!(self, ui, on_add_display, |s, value: SharedString| s
            .edit_virtual_add(|form| {
                form.display = value;
            }));
        on!(self, ui, on_add_layout, |s, value: SharedString| s
            .edit_virtual_add(|form| {
                form.layout = value;
            }));
        on!(self, ui, on_add_confirm, |s| s.confirm_virtual_add());
        on!(self, ui, on_add_cancel, |s| {
            if let Some(ui) = s.ui.upgrade()
                && !ui.get_virtual_form().busy
            {
                s.close_virtual_add(&ui);
            }
        });
    }

    fn read_virtual_add_monitors(&self) -> Receiver<Monitors> {
        let (send, recv) = oneshot::channel();
        let handle = self.handle.clone();
        self.runtime.spawn_blocking(move || {
            let _ = send.send(Monitors::read(&handle));
            wake();
        });
        recv
    }

    fn open_virtual_add(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut state = self.virtual_add.borrow_mut();
        if !ui.get_virtual_add().enabled || state.open.is_some() {
            return;
        }
        ui.set_add_displays(ModelRc::default());
        show_layout_choices(&ui, &[]);
        ui.set_virtual_form(VirtualForm {
            name: "Virtual Device".into(),
            layout: STARTER.into(),
            ..Default::default()
        });
        state.open = Some(OpenForm {
            from: self.here(),
            monitors: None,
            monitor_read: Some(self.read_virtual_add_monitors()),
            copy_sources: vec![],
            copies: vec![],
            copy_read: None,
            adding: None,
        });
        state.notice = None;
        drop(state);
        ui.set_adding_virtual(true);
    }

    fn edit_virtual_add(&self, edit: impl FnOnce(&mut VirtualForm)) {
        if let Some(ui) = self.ui.upgrade()
            && ui.get_adding_virtual()
        {
            let mut form = ui.get_virtual_form();
            if !form.busy {
                edit(&mut form);
                ui.set_virtual_form(form);
            }
        }
    }

    fn confirm_virtual_add(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let mut form = ui.get_virtual_form();
        if form.busy || !ui.get_adding_virtual() {
            return;
        }
        if let Some(problem) = name_problem(&form.name) {
            form.name_problem = problem.setup_text().into();
            ui.set_virtual_form(form);
            return;
        }
        let mut state = self.virtual_add.borrow_mut();
        let Some(open) = state.open.as_mut() else {
            return;
        };
        let Some((display, orientation)) = open
            .monitors
            .as_ref()
            .and_then(|m| m.resolve(&form.display))
        else {
            return;
        };
        let layout = match form.layout.as_str() {
            STARTER => StartingLayout::Template(NewLayout::Starter),
            BLANK => StartingLayout::Template(NewLayout::Blank),
            value => {
                let Some(copy) = open.copies.iter().find(|copy| copy.choice.value == value) else {
                    return;
                };
                StartingLayout::Copy(copy.layout.clone())
            }
        };
        let name = form.name.to_string();
        form.busy = true;
        form.error = SharedString::new();
        form.error_detail = SharedString::new();
        ui.set_virtual_form(form);
        let (send, recv) = oneshot::channel();
        open.adding = Some(recv);
        let handle = self.handle.clone();
        self.spawn(async move {
            let result = add(handle, name, display, orientation, layout).await;
            let _ = send.send(result);
            wake();
        });
    }

    /// Closes the form once the window moves somewhere else, unless it is adding.
    pub(super) fn leave_virtual_add(&self, ui: &AppWindow) {
        if !self.virtual_add_moved_away() || ui.get_virtual_form().busy {
            return;
        }
        self.close_virtual_add(ui);
    }

    fn virtual_add_moved_away(&self) -> bool {
        let here = self.here();
        self.virtual_add
            .borrow()
            .open
            .as_ref()
            .is_some_and(|open| open.from != here)
    }

    pub(super) fn close_virtual_add(&self, ui: &AppWindow) {
        if self.virtual_add.borrow_mut().open.take().is_some() {
            ui.set_adding_virtual(false);
        }
    }

    /// Returns whether Add navigated using a Device that may have changed since this snapshot.
    pub(super) fn refresh_virtual_add(&self, ui: &AppWindow, devices: &[DeviceSummary]) -> bool {
        let exists = devices
            .iter()
            .any(|device| device.carrier == Some(Carrier::Virtual));
        let mut state = self.virtual_add.borrow_mut();
        if let Some(monitors) = receive(&mut state.support_read) {
            state.supported = Some(!matches!(monitors, Ok(Monitors::Unsupported)));
        }
        let supported = state.supported.unwrap_or(false);
        let entry = VirtualAdd {
            shown: supported,
            enabled: supported && !exists,
            note: if exists {
                "This PC already has one. One per PC."
            } else {
                // Add Virtual Device's ⓘ.
                "A Device this PC draws on a touchscreen monitor. One per PC."
            }
            .into(),
        };
        if ui.get_virtual_add() != entry {
            ui.set_virtual_add(entry);
        }
        if state
            .notice
            .as_ref()
            .is_some_and(|added| ui.get_settings_device() != added.id.as_str())
        {
            state.notice = None;
        }
        let Some(open) = state.open.as_mut() else {
            return false;
        };
        if let Some(monitors) = receive(&mut open.monitor_read) {
            let monitors = monitors.unwrap_or(Monitors::Failed);
            let mut form = ui.get_virtual_form();
            monitors.show(ui, &mut form);
            ui.set_virtual_form(form);
            open.monitors = Some(monitors);
        }
        self.refresh_copy_choices(ui, open, devices);
        let result = receive(&mut open.adding);
        let external_add = exists && open.adding.is_none() && result.is_none();
        drop(state);
        if external_add {
            self.close_virtual_add(ui);
        }
        if let Some(result) = result {
            return self.finish_virtual_add(
                ui,
                result.unwrap_or_else(|error| AddResult::Failed(error.to_string())),
            );
        }
        false
    }

    fn refresh_copy_choices(&self, ui: &AppWindow, open: &mut OpenForm, devices: &[DeviceSummary]) {
        let selected = ui.get_virtual_form().layout;
        let needed: Vec<_> = devices
            .iter()
            .filter(|device| device.carrier != Some(Carrier::Virtual))
            .filter_map(|device| {
                let layout = device.layout.as_ref()?;
                Some(CopySource {
                    id: device.id.clone(),
                    orientation: layout.orientation,
                    kind: layout.source,
                })
            })
            .filter(|source| {
                !open.copies.iter().any(|copy| {
                    copy.source.id == source.id
                        && (copy.source == *source || copy.choice.value == selected)
                })
            })
            .collect();
        if needed != open.copy_sources {
            // A selected copy keeps the Layout the user saw, even if a read was pending.
            open.copy_sources.clone_from(&needed);
            open.copy_read = None;
            if !needed.is_empty() {
                let (send, recv) = oneshot::channel();
                open.copy_read = Some(recv);
                let handle = self.handle.clone();
                self.spawn(async move {
                    let _ = send.send(copy_layouts(&handle, needed).await);
                    wake();
                });
            }
        }
        let mut changed = false;
        if let Some(Ok(copies)) = receive(&mut open.copy_read) {
            for (source, layout) in copies {
                if let Some(copy) = open
                    .copies
                    .iter_mut()
                    .find(|copy| copy.source.id == source.id)
                {
                    copy.source = source;
                    copy.layout = layout;
                } else if let Some(device) = devices.iter().find(|device| device.id == source.id) {
                    open.copies.push(CopyLayout {
                        choice: choice(
                            &format!("copy:{}", source.id),
                            &format!("Copy of {}", shown_name(device)),
                            "Its Pages and Tiles, fitted to this screen.",
                        ),
                        source,
                        layout,
                    });
                    changed = true;
                }
            }
        }
        for copy in &mut open.copies {
            if let Some(device) = devices.iter().find(|device| device.id == copy.source.id) {
                let label = format!("Copy of {}", shown_name(device));
                if copy.choice.label != label.as_str() {
                    copy.choice.label = label.into();
                    changed = true;
                }
            }
        }
        if changed {
            show_layout_choices(ui, &open.copies);
        }
    }

    fn finish_virtual_add(&self, ui: &AppWindow, result: AddResult) -> bool {
        let mut form = ui.get_virtual_form();
        form.busy = false;
        if self.virtual_add_moved_away() {
            self.close_virtual_add(ui);
            ui.set_virtual_form(form);
            return false;
        }
        let navigated = match result {
            AddResult::Added(added) => {
                // The new Device's page opens on this tab; back returns here.
                self.close_virtual_add(ui);
                let sub = format!("device:{}", added.id);
                self.virtual_add.borrow_mut().notice = Some(added);
                let tab = self.here().tab;
                self.navigate(tab, &sub);
                true
            }
            AddResult::AlreadyConfigured => {
                self.close_virtual_add(ui);
                false
            }
            AddResult::MonitorGone(monitors) => {
                monitors.show(ui, &mut form);
                form.error = MONITOR_GONE.into();
                if let Some(open) = self.virtual_add.borrow_mut().open.as_mut() {
                    open.monitors = Some(monitors);
                }
                false
            }
            AddResult::Failed(detail) => {
                form.error = ADD_ERROR.into();
                form.error_detail = detail.into();
                false
            }
        };
        ui.set_virtual_form(form);
        navigated
    }

    pub(super) fn apply_virtual_add_notice(&self, page: &mut DevicePage) {
        if let Some(added) = &self.virtual_add.borrow().notice
            && page.id == added.id.as_str()
            && page.notice.is_empty()
        {
            page.notice = added.notice.as_str().into();
            page.notice_kind = added.kind.into();
        }
    }
}

fn receive<T>(pending: &mut Option<Receiver<T>>) -> Option<Result<T, TryRecvError>> {
    match pending.as_mut()?.try_recv() {
        Err(TryRecvError::Empty) => None,
        result => {
            *pending = None;
            Some(result)
        }
    }
}

fn show_layout_choices(ui: &AppWindow, copies: &[CopyLayout]) {
    let choices = [
        choice(STARTER, "Starter", "Media keys and common shortcuts."),
        choice(BLANK, "Blank", "One empty Page."),
    ]
    .into_iter()
    .chain(copies.iter().map(|copy| copy.choice.clone()))
    .collect::<Vec<_>>();
    ui.set_add_layouts(ModelRc::new(VecModel::from(choices)));
}

async fn copy_layouts(handle: &Handle, sources: Vec<CopySource>) -> Vec<(CopySource, Layout)> {
    let layouts = handle.layout_operations();
    let mut copies = Vec::new();
    for source in sources {
        if let Ok(copy) = layouts
            .last_seen(source.id.to_string(), source.orientation)
            .await
        {
            copies.push((source, copy.layout));
        }
    }
    copies
}

async fn add(
    handle: Handle,
    name: String,
    display: VirtualDisplay,
    orientation: Orientation,
    layout: StartingLayout,
) -> AddResult {
    let added = tokio::task::spawn_blocking({
        let handle = handle.clone();
        move || match handle.virtual_devices().add(&name, display) {
            Ok(settings) => Ok(settings),
            Err(VirtualDeviceError::AlreadyConfigured) => Err(AddResult::AlreadyConfigured),
            Err(VirtualDeviceError::MonitorUnavailable) => {
                Err(AddResult::MonitorGone(Monitors::read(&handle)))
            }
            Err(error) => Err(AddResult::Failed(error.to_string())),
        }
    })
    .await;
    let settings = match added {
        Ok(Ok(settings)) => settings,
        Ok(Err(result)) => return result,
        Err(error) => return AddResult::Failed(error.to_string()),
    };
    let name = &settings.name;
    let (notice, kind) = match send_layout(&handle, &settings, orientation, layout).await {
        SendResult::Sent => (
            format!("{name} is ready. Change its Tiles in Layout."),
            "ok",
        ),
        SendResult::BluetoothRefused => (
            format!(
                "{name} is added, but its copied Layout wasn't sent. Some Tiles send keys to a Bluetooth keyboard, which a Virtual Device doesn't have. Change them in Layout, then use Send to Device."
            ),
            "info",
        ),
        SendResult::NotSent => (
            format!(
                "{name} is added, but its Layout wasn't sent. Open Layout and use Send to Device."
            ),
            "info",
        ),
    };
    AddResult::Added(Added {
        id: settings.id,
        notice,
        kind,
    })
}

async fn send_layout(
    handle: &Handle,
    settings: &VirtualDeviceSettings,
    orientation: Orientation,
    starting: StartingLayout,
) -> SendResult {
    let copy = matches!(starting, StartingLayout::Copy(_));
    let id = &settings.id;
    let data = tokio::task::spawn_blocking({
        let (handle, id) = (handle.clone(), id.clone());
        move || {
            let mut editor = handle.open_editor(&id).ok()?;
            editor.select_orientation(orientation);
            match starting {
                StartingLayout::Template(kind) => editor.new_layout(kind).ok()?,
                StartingLayout::Copy(mut layout) => {
                    layout.orientation = orientation;
                    editor.start(layout).ok()?;
                }
            }
            Some(editor.draft()?.layout().to_canonical_json())
        }
    })
    .await;
    let Ok(Some(data)) = data else {
        return SendResult::NotSent;
    };
    let Some(device_id) = DeviceId::parse(id) else {
        return SendResult::NotSent;
    };
    let connection = wait_for(handle, || {
        handle.devices().get(&device_id).filter(connected)
    });
    if !matches!(
        tokio::time::timeout(LAYOUT_WAIT, connection).await,
        Ok(Some(_))
    ) {
        return SendResult::NotSent;
    }
    let Ok(job) = handle
        .layout_operations()
        .push(id.clone(), orientation, data, None)
        .await
    else {
        return SendResult::NotSent;
    };
    let finished = wait_for(handle, || {
        handle
            .jobs()
            .get(&job.id)
            .filter(|job| job.state.finished())
    });
    let Ok(Some(job)) = tokio::time::timeout(LAYOUT_WAIT, finished).await else {
        return SendResult::NotSent;
    };
    if job.state == JobState::Succeeded {
        return SendResult::Sent;
    }
    if copy
        && job.error.is_some_and(|error| {
            error.code == "layout.invalid"
                && error
                    .details
                    .as_ref()
                    .and_then(|details| details["issues"].as_array())
                    .is_some_and(|issues| issues.iter().any(|issue| issue["rule"] == "action.sink"))
        })
    {
        return SendResult::BluetoothRefused;
    }
    SendResult::NotSent
}

async fn wait_for<T>(handle: &Handle, mut read: impl FnMut() -> Option<T>) -> Option<T> {
    let mut changes = handle.observe();
    loop {
        if let Some(value) = read() {
            return Some(value);
        }
        if matches!(
            changes.recv().await,
            Ok(Change::Stopping) | Err(RecvError::Closed)
        ) {
            return None;
        }
    }
}
