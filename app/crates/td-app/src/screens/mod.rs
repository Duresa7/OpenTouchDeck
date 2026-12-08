//! Setup, Settings, Integrations and the Layout editor, fed from the Companion. Every rule they
//! follow lives in td-companion (`setup`, the Device settings and Pairings sessions, Firmware
//! tasks, the Integrations session, the editor `Worker`) or td-core (the update setting); this
//! module only turns those views into the window's properties and sends the window's callbacks back
//! as typed operations.
//!
//! The Companion's work runs on Tokio. Each session publishes its view on a `watch` channel; a
//! small task per channel wakes the UI thread, which then rebuilds the window's properties from
//! the current views in [`Screens::refresh`]. The headless tests call `refresh` themselves.
use crate::{
    AppWindow, BoardCard, DeliveryProblem, DeviceEntry, IntegrationField, IntegrationRow,
    IntegrationSecret, KeyboardHost, PairedApp, SetupLater, UsageAccount, about, home,
    nav::{self, Moved, Place, Sub, Tab},
    window,
};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet},
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use td_companion::{
    companion::{Change, Handle, RecvError},
    devices::{DeviceId, DeviceSummary, LinkState, NewBoard},
    features::firmware::{FirmwareBuild, FirmwareTask, Target, offered},
    integrations::session::IntegrationsSession,
    setup::SetupSession,
};
use td_core::{app_dirs::Dirs, settings::AppSettings};

macro_rules! on {
    ($owner:expr, $ui:ident, $setter:ident, |$screens:ident $(, $arg:ident : $ty:ty)*| $body:expr) => {{
        let weak = Rc::downgrade($owner);
        $ui.$setter(move |$($arg: $ty),*| {
            if let Some($screens) = weak.upgrade() {
                $body;
            }
        });
    }};
}

mod bluetooth;
mod brandfetch;
mod editor;
mod icon_packs;
mod integrations;
mod settings;
mod setup;
pub(crate) mod spotify;
mod virtual_add;
pub(crate) mod virtual_page;

#[cfg(test)]
pub(crate) use bluetooth::keyboard_view;
pub(crate) use editor::CLOSE_LIMIT;
#[cfg(test)]
pub(crate) use editor::approval_text;
#[cfg(test)]
pub(crate) use editor::gif_support;
#[cfg(test)]
pub(crate) use editor::{MAX_PAGES, drop_target, failure_text, map, problem_text};

pub(crate) use settings::{FolderPicker, apply_flavor, scheme};
use settings::{StartAtSignIn, UpdateChecks};

thread_local! {
    static SCREENS: RefCell<Weak<Screens>> = const { RefCell::new(Weak::new()) };
}
static WAKING: AtomicBool = AtomicBool::new(false);

/// Asks the UI thread to refresh once, however many changes arrive before it does.
fn wake() {
    if WAKING.swap(true, Ordering::AcqRel) {
        return;
    }
    let posted = slint::invoke_from_event_loop(|| {
        WAKING.store(false, Ordering::Release);
        if let Some(screens) = SCREENS.with(|s| s.borrow().upgrade()) {
            screens.refresh();
        }
    });
    if posted.is_err() {
        WAKING.store(false, Ordering::Release);
    }
}

/// "Desk" → "Desk"; "the Device" → "The Device".
fn opening(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

fn called(device: &DeviceSummary) -> String {
    device.name.clone().unwrap_or_else(|| "the Device".into())
}

fn shown_name(device: &DeviceSummary) -> String {
    home::row(device).name.into()
}

fn connected(device: &DeviceSummary) -> bool {
    matches!(device.link, LinkState::Connected { .. })
}

fn needs_firmware_text(name: &str) -> String {
    format!("{name}'s Firmware can't change this yet.")
}

/// Mirrors a list into a model in place, so rows that didn't change keep their elements, and
/// with them keyboard focus.
fn sync<T: Clone + PartialEq + 'static>(model: &VecModel<T>, rows: Vec<T>) {
    for (index, row) in rows.iter().enumerate() {
        if index < model.row_count() {
            if model.row_data(index).as_ref() != Some(row) {
                model.set_row_data(index, row.clone());
            }
        } else {
            model.push(row.clone());
        }
    }
    while model.row_count() > rows.len() {
        model.remove(model.row_count() - 1);
    }
}

#[derive(Default)]
struct Models {
    boards: Rc<VecModel<BoardCard>>,
    ignored: Rc<VecModel<SharedString>>,
    later: Rc<VecModel<SetupLater>>,
    devices: Rc<VecModel<DeviceEntry>>,
    paired: Rc<VecModel<PairedApp>>,
    hosts: Rc<VecModel<KeyboardHost>>,
    after: Rc<VecModel<SharedString>>,
    integrations: Rc<VecModel<IntegrationRow>>,
    fields: Rc<VecModel<IntegrationField>>,
    secrets: Rc<VecModel<IntegrationSecret>>,
    deliveries: Rc<VecModel<DeliveryProblem>>,
    accounts: Rc<VecModel<UsageAccount>>,
}

pub(crate) struct Screens {
    ui: slint::Weak<AppWindow>,
    handle: Handle,
    runtime: tokio::runtime::Handle,
    window: Rc<window::State>,
    config: Dirs,
    picker: RefCell<FolderPicker>,
    builds: RefCell<Option<Option<FirmwareBuild>>>,
    setup: RefCell<Option<SetupSession>>,
    ignored: RefCell<BTreeSet<DeviceId>>,
    started: RefCell<BTreeMap<DeviceId, NewBoard>>,
    tasks: RefCell<BTreeMap<String, FirmwareTask>>,
    attached: RefCell<BTreeSet<String>>,
    watched: RefCell<BTreeSet<String>>,
    workers: RefCell<Vec<tokio::task::JoinHandle<()>>>,
    settings_loads: RefCell<BTreeMap<DeviceId, settings::SettingsLoad>>,
    #[cfg(test)]
    refresh_device_fixture: RefCell<Option<Vec<DeviceSummary>>>,
    /// The open Device page's Bluetooth keyboard.
    keyboard: RefCell<Option<bluetooth::Keyboard>>,
    virtual_page: virtual_page::State,
    start: Arc<std::sync::Mutex<StartAtSignIn>>,
    updates: RefCell<UpdateChecks>,
    integrations: IntegrationsSession,
    icon_packs: icon_packs::State,
    brandfetch: brandfetch::Page,
    spotify: spotify::State,
    /// Secrets whose Replace was chosen, so their field shows instead of "Saved".
    replacing: RefCell<BTreeSet<String>>,
    models: Models,
    editor: editor::Editor,
    virtual_add: RefCell<virtual_add::State>,
    refreshing: Cell<bool>,
}

impl Drop for Screens {
    fn drop(&mut self) {
        for worker in self.workers.borrow_mut().drain(..) {
            worker.abort();
        }
    }
}

impl Screens {
    pub(crate) fn attach(
        ui: &AppWindow,
        handle: Handle,
        runtime: tokio::runtime::Handle,
        window: Rc<window::State>,
        config: Dirs,
    ) -> Rc<Self> {
        let updates = match AppSettings::load(&config) {
            Ok(settings) => UpdateChecks::Ready {
                on: settings.automatic_update_checks,
                problem: None,
            },
            Err(error) => UpdateChecks::Unreadable(format!(
                "Couldn't read {}, so Open TouchDeck doesn't check for updates. Fix or remove the file, then reopen Open TouchDeck. ({error})",
                config.app_settings().display()
            )),
        };
        let integrations = Self::integrations_session(&handle, &runtime);
        let icon_packs = icon_packs::State::new(&handle);
        let brandfetch = brandfetch::Page::new(&handle, &config);
        let screens = Rc::new(Self {
            ui: ui.as_weak(),
            handle,
            runtime,
            window,
            config,
            picker: RefCell::new(Arc::new(td_companion::photos::folder::pick)),
            builds: RefCell::new(None),
            setup: RefCell::new(None),
            ignored: RefCell::default(),
            started: RefCell::default(),
            tasks: RefCell::default(),
            attached: RefCell::default(),
            watched: RefCell::default(),
            workers: RefCell::default(),
            settings_loads: RefCell::default(),
            #[cfg(test)]
            refresh_device_fixture: RefCell::default(),
            keyboard: RefCell::default(),
            virtual_page: virtual_page::State::default(),
            start: Arc::new(std::sync::Mutex::new(StartAtSignIn::Reading)),
            updates: RefCell::new(updates),
            integrations,
            icon_packs,
            brandfetch,
            spotify: spotify::State::default(),
            replacing: RefCell::default(),
            models: Models::default(),
            editor: editor::Editor::default(),
            virtual_add: RefCell::default(),
            refreshing: Cell::new(false),
        });
        SCREENS.with(|s| *s.borrow_mut() = Rc::downgrade(&screens));
        ui.set_boards(ModelRc::from(screens.models.boards.clone()));
        ui.set_ignored_boards(ModelRc::from(screens.models.ignored.clone()));
        ui.set_setup_later(ModelRc::from(screens.models.later.clone()));
        ui.set_settings_devices(ModelRc::from(screens.models.devices.clone()));
        ui.set_paired_apps(ModelRc::from(screens.models.paired.clone()));
        ui.set_after_choices(ModelRc::from(screens.models.after.clone()));
        ui.set_appearance(scheme(screens.window.appearance()));
        screens.wire_setup(ui);
        screens.wire_settings(ui);
        screens.wire_virtual_add(ui);
        screens.wire_virtual_page(ui);
        screens.wire_editor(ui);
        screens.wire_integrations(ui);
        screens.wire_icon_packs(ui);
        screens.wire_brandfetch(ui);
        screens.wire_spotify(ui);
        screens.attach_companion_spotify();
        screens.wire_nav(ui);
        let weak = Rc::downgrade(&screens);
        screens.window.on_unavailable(move || {
            if let Some(screens) = weak.upgrade() {
                screens.abandon_virtual_shortcut();
                screens.pause_gif_previews();
                #[cfg(windows)]
                screens.handle.virtual_devices().clear_main_window_cover();
            }
        });
        let weak = Rc::downgrade(&screens);
        // Back on screen: a refresh resumes the canvas GIFs and decodes their frames again.
        screens.window.on_available(move || {
            if let Some(screens) = weak.upgrade() {
                screens.refresh();
            }
        });
        // Keys pressed in another window can't reach the recorder, so recording stops rather
        // than waiting with a prompt nobody can answer.
        let weak = Rc::downgrade(&screens);
        screens.window.on_focus_lost(move || {
            if let Some(screens) = weak.upgrade() {
                screens.abandon_virtual_shortcut();
            }
        });
        #[cfg(windows)]
        on!(&screens, ui, on_install_update, |screens| {
            let handle = screens.handle.clone();
            screens.runtime.spawn_blocking(move || {
                let _ = handle.updates().install_now(&handle);
            });
        });
        // The Windows host runs the poll loop that answers Check now.
        #[cfg(windows)]
        on!(&screens, ui, on_check_updates, |screens| {
            screens.handle.updates().request_check();
        });
        // Elsewhere the installer doesn't run: Check now only asks for the newest release, and
        // About offers its page.
        #[cfg(not(windows))]
        on!(&screens, ui, on_check_updates, |screens| {
            let handle = screens.handle.clone();
            if !handle.updates().start_check() {
                return;
            }
            screens.runtime.spawn_blocking(move || {
                let mut updater = td_updater::Updater::new(
                    td_updater::GitHubClient::default(),
                    td_updater::SystemClock::default(),
                    semver::Version::parse(crate::about::VERSION).expect("package version"),
                );
                handle
                    .updates()
                    .check_release(&mut updater, &|| handle.shutdown_requested());
            });
        });
        screens.watch("integrations".into(), screens.integrations.subscribe());
        screens.watch("app-updates".into(), screens.handle.updates().subscribe());
        screens.follow();
        screens.read_start();
        screens.refresh();
        screens
    }

    #[cfg(test)]
    pub(crate) fn set_picker(&self, picker: FolderPicker) {
        *self.picker.borrow_mut() = picker;
    }

    /// Wakes the UI on every Device, New board and Job change.
    fn follow(&self) {
        let handle = self.handle.clone();
        let worker = self.runtime.spawn(async move {
            let mut changes = handle.observe();
            wake();
            loop {
                match changes.recv().await {
                    Ok(
                        Change::DeviceAdded(_)
                        | Change::DeviceUpdated(_)
                        | Change::DeviceRemoved(_)
                        | Change::NewBoardAdded(_)
                        | Change::NewBoardRemoved(_)
                        | Change::JobUpdated(_)
                        | Change::ApprovalRequested(_)
                        | Change::ApprovalResolved(_),
                    ) => wake(),
                    Ok(Change::Stopping) | Err(RecvError::Closed) => return,
                    Ok(_) => {}
                    Err(RecvError::Lagged(_)) => {
                        changes = handle.observe();
                        wake();
                    }
                }
            }
        });
        self.workers.borrow_mut().push(worker);
    }

    /// Wakes the UI whenever this view changes. Each view is watched once.
    fn watch<T: Send + Sync + 'static>(
        &self,
        key: String,
        changes: tokio::sync::watch::Receiver<T>,
    ) {
        if !self.watched.borrow_mut().insert(key) {
            return;
        }
        let worker = self.watch_view(changes);
        self.workers.borrow_mut().push(worker);
    }

    fn watch_view<T: Send + Sync + 'static>(
        &self,
        mut changes: tokio::sync::watch::Receiver<T>,
    ) -> tokio::task::JoinHandle<()> {
        self.runtime.spawn(async move {
            while changes.changed().await.is_ok() {
                wake();
            }
        })
    }

    fn spawn(&self, work: impl Future<Output = ()> + Send + 'static) {
        self.runtime.spawn(work);
    }

    fn task(&self, target: Target) -> FirmwareTask {
        let key = match &target {
            Target::Device(id) => format!("device:{id}"),
            Target::NewBoard(id) => format!("board:{id}"),
        };
        let task = self
            .tasks
            .borrow_mut()
            .entry(key.clone())
            .or_insert_with(|| FirmwareTask::new(self.handle.clone(), target))
            .clone();
        self.watch(key, task.subscribe());
        task
    }

    fn builds(&self) -> Option<FirmwareBuild> {
        let mut builds = self.builds.borrow_mut();
        builds
            .get_or_insert_with(|| self.handle.firmware().builds().ok())
            .clone()
    }

    fn offered(&self, device: &DeviceSummary) -> Option<String> {
        offered(device, self.builds().as_ref())
    }

    fn device(&self, id: &str) -> Option<DeviceSummary> {
        DeviceId::parse(id).and_then(|id| self.handle.devices().get(&id))
    }

    /// Follows a Firmware Job that started elsewhere, such as before this window opened.
    fn attach_job(&self, device: &DeviceSummary) {
        let LinkState::Updating { job } = &device.link else {
            return;
        };
        if !self.attached.borrow_mut().insert(job.clone()) {
            return;
        }
        if let Some(job) = self.handle.jobs().get(job) {
            let task = self.task(Target::Device(device.id.clone()));
            self.spawn(async move { task.attach(job).await });
        }
    }

    /// Rebuilds Setup, Settings and Integrations from the Companion and the sessions.
    pub(crate) fn refresh(&self) {
        let Some(ui) = self.ui.upgrade() else {
            return;
        };
        // A refresh never nests: a model change can't call back into it.
        if self.refreshing.replace(true) {
            return;
        }
        let mut devices = self.handle.devices().summaries();
        #[cfg(test)]
        if let Some(fixture) = self.refresh_device_fixture.borrow().as_ref() {
            devices.clone_from(fixture);
        }
        devices.sort_by(|a, b| a.id.cmp(&b.id));
        let boards = self.handle.devices().new_boards();
        for device in &devices {
            self.attach_job(device);
        }
        self.refresh_setup(&ui, &devices, &boards);
        if self.refresh_virtual_add(&ui, &devices) {
            // Add can finish after the first snapshot, including the new Device's link.
            devices = self.handle.devices().summaries();
            devices.sort_by(|a, b| a.id.cmp(&b.id));
        }
        self.refresh_settings(&ui, &devices);
        self.refresh_editor(&ui, &devices);
        self.refresh_integrations(&ui);
        self.refresh_icon_packs(&ui);
        self.refresh_brandfetch(&ui);
        self.refresh_spotify(&ui, &devices);
        about::show_update(&ui, &self.handle.updates().snapshot());
        self.refreshing.set(false);
    }

    #[cfg(test)]
    pub(crate) fn set_refresh_device_fixture(&self, devices: Option<Vec<DeviceSummary>>) {
        *self.refresh_device_fixture.borrow_mut() = devices;
    }
}

/// The window's tab for a place, and back.
pub(crate) fn page_of(tab: Tab) -> crate::Page {
    match tab {
        Tab::Devices => crate::Page::Devices,
        Tab::Layout => crate::Page::Layout,
        Tab::Plugins => crate::Page::Plugins,
        Tab::Settings => crate::Page::Settings,
    }
}

pub(crate) fn tab_of(page: crate::Page) -> Tab {
    match page {
        crate::Page::Devices => Tab::Devices,
        crate::Page::Layout => Tab::Layout,
        crate::Page::Plugins => Tab::Plugins,
        crate::Page::Settings => Tab::Settings,
    }
}

/// Shows the trail's place: the tab, the sub-page and the back arrow's words.
pub(crate) fn show_place(
    ui: &AppWindow,
    trail: &nav::Trail,
    name: impl Fn(&Sub<'_>) -> Option<String>,
) {
    let here = trail.here();
    let page = page_of(here.tab);
    if ui.get_page() != page {
        ui.set_page(page);
    }
    if ui.get_sub() != here.sub.as_str() {
        ui.set_sub(here.sub.as_str().into());
    }
    let label = trail.back_label(name);
    if ui.get_back_label() != label.as_str() {
        ui.set_back_label(label.into());
    }
}

impl Screens {
    /// `navigate(Page, sub)` and `go-back()`, then the place asked for before the window was
    /// wired, such as a mock screenshot's `--page`.
    fn wire_nav(self: &Rc<Self>, ui: &AppWindow) {
        on!(
            self,
            ui,
            on_navigate,
            |s, page: crate::Page, sub: SharedString| s.navigate(tab_of(page), &sub)
        );
        on!(self, ui, on_go_back, |s| {
            s.go_back();
        });
        self.reload_place();
    }

    /// Loads what the current place shows, as if arriving from its tab: the place may have
    /// been set before the window was wired, such as a mock screenshot's `--page`.
    pub(crate) fn reload_place(&self) {
        let here = self.here();
        if let Some(ui) = self.ui.upgrade() {
            self.arrive(
                &ui,
                &Moved {
                    from: Place::new(here.tab, ""),
                    to: here,
                    edit: None,
                },
            );
        }
    }

    /// Goes to `sub` in `tab`: "" is a tab click and clears the trail; see `crate::nav`.
    pub(crate) fn navigate(&self, tab: Tab, sub: &str) {
        let moved = self.window.trail.borrow_mut().navigate(tab, sub);
        self.moved(moved);
    }

    /// Back: closes an open dialog first, then returns along the trail. Returns whether
    /// anything changed.
    pub(crate) fn go_back(&self) -> bool {
        let Some(ui) = self.ui.upgrade() else {
            return false;
        };
        if ui.get_adding_virtual() {
            if !ui.get_virtual_form().busy {
                self.close_virtual_add(&ui);
            }
            return true;
        }
        if ui.get_wizard_open() {
            self.close_setup();
            return true;
        }
        let moved = self.window.trail.borrow_mut().go_back();
        let changed = moved.is_some();
        self.moved(moved);
        changed
    }

    /// The current place.
    pub(crate) fn here(&self) -> Place {
        self.window.trail.borrow().here().clone()
    }

    fn moved(&self, moved: Option<Moved>) {
        if let (Some(moved), Some(ui)) = (moved, self.ui.upgrade()) {
            self.arrive(&ui, &moved);
        }
    }

    /// Leaves the screens `moved.from` showed and loads the ones `moved.to` shows.
    fn arrive(&self, ui: &AppWindow, moved: &Moved) {
        let (from, to) = (moved.from.sub(), moved.to.sub());
        match from {
            Sub::Device(_) if !matches!(to, Sub::Device(_)) => {
                ui.set_settings_device(SharedString::new());
                ui.set_confirming_forget_all(false);
                ui.set_confirming_remove(false);
            }
            Sub::Plugin(_) | Sub::Pack(_) if !matches!(to, Sub::Plugin(_) | Sub::Pack(_)) => {
                self.close_integration();
            }
            _ => {}
        }
        match to {
            Sub::Device(id) => {
                if ui.get_settings_device() != id {
                    // Another Device's page opens on its first tab.
                    ui.set_device_tab("general".into());
                    ui.set_settings_device(id.into());
                    ui.set_confirming_forget_all(false);
                    ui.set_confirming_remove(false);
                }
                self.open_device(id);
            }
            Sub::Plugin(id) => self.open_integration(nav::integration_id(id)),
            Sub::Pack(id) => self.open_pack(ui, id),
            _ => {}
        }
        if let Some(device) = &moved.edit {
            ui.invoke_editor_choose_device(device.as_str().into());
        }
        if !matches!(to, Sub::Device(_)) {
            self.abandon_virtual_shortcut();
        }
        self.leave_virtual_add(ui);
        let device = self.device(&ui.get_settings_device());
        self.refresh_bluetooth(ui, device.as_ref());
        self.show_place(ui);
        // GIF previews run only while the Layout tab shows them.
        self.sync_gif_previews(ui);
        self.refresh();
    }

    /// Sets the window's page, sub-page and back arrow from the trail, naming Devices.
    pub(crate) fn show_place(&self, ui: &AppWindow) {
        let trail = self.window.trail.borrow();
        show_place(ui, &trail, |sub| self.place_name(sub));
    }

    fn place_name(&self, sub: &Sub<'_>) -> Option<String> {
        match sub {
            Sub::Device(id) => self.device(id).map(|d| shown_name(&d)),
            Sub::Pack(id) => self.pack_name(id),
            _ => None,
        }
    }

    /// Leaves a removed Device's page, wherever it sits on the trail.
    fn leave_device(&self, ui: &AppWindow, id: &str) {
        let moved = self
            .window
            .trail
            .borrow_mut()
            .leave(|p| p.sub() == Sub::Device(id));
        match moved {
            Some(moved) => {
                if let Sub::Device(next) = moved.to.sub() {
                    ui.set_settings_device(next.into());
                } else {
                    ui.set_settings_device(SharedString::new());
                }
                ui.set_confirming_forget_all(false);
                self.show_place(ui);
            }
            None => self.show_place(ui),
        }
    }
}
