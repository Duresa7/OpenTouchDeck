//! One Device's editor as a window drives it. The Worker owns the [`Session`] on one dedicated
//! thread, so its disk writes and Device reads never run on a caller's (UI) thread. Commands go
//! in through [`Worker::dispatch`], in order; every change comes out as an [`EditorView`] on a
//! `watch` channel. Dropping the last `Worker` clone ends the thread, and the Session's `Drop`
//! cancels its GIF work.
use super::{
    AddKind, AddTarget, Decision, EditorError, GifEdit, GifWork, NewLayout, Notice, PendingSend,
    Rejected, SaveState, SendReceipt, Session, SessionError,
};
use crate::{
    api::ErrorBody,
    companion::Handle,
    devices::{ControlLayout, DeviceId},
    features::assets::Fit,
    layouts::{LayoutError, PushProgress},
};
use std::{future::Future, pin::Pin, sync::Arc};
use td_core::{
    Orientation,
    editing::{Capabilities, Edit, EditError, Problem},
    layout::{Action, Modifier, Page, Tile},
};
use td_host::integrations::{DataStream, PresetTile};
use tokio::sync::{mpsc, watch};

/// One editor control's request. Each maps to one Session call.
pub enum Command {
    /// A filmstrip entry, a Tile, or Done (no Tile).
    Select {
        page: String,
        tile: Option<String>,
    },
    /// Shows the draft for `orientation`, then reads the Device's Layout for it.
    Orientation(Orientation),
    Edit(Edit),
    /// Changes one action field in the worker's current draft.
    EditAction {
        tile: String,
        field: ActionField,
    },
    /// Gives a Tile one of its looks (`tile_looks`) as one edit.
    SetLook {
        tile: String,
        look: String,
    },
    /// Drops the draft's refused Label and Action values.
    DiscardRejected,
    Add {
        kind: AddKind,
        target: AddTarget,
    },
    AddGif {
        file: String,
        bytes: Vec<u8>,
        target: AddTarget,
    },
    PlacePreset {
        preset: PresetTile,
        integration: String,
        streams: Vec<DataStream>,
        draws_graphs: bool,
        target: AddTarget,
    },
    Gif {
        tile: String,
        edit: GifEdit,
    },
    Resolve(Decision),
    /// Sends the draft with the Device's own capabilities. Its outcome lands with the receipt.
    Send,
    NewLayout(NewLayout),
    Import {
        file: String,
        bytes: Vec<u8>,
    },
    Export,
    Load,
}

/// A single field of a Tile's action, parsed by the caller.
pub enum ActionField {
    KeyUsage(u8),
    ConsumerUsage(u16),
    Modifiers(Vec<Modifier>),
    Modifier(Modifier),
    Page(String),
    Path(String),
    Program(String),
    Args(Vec<String>),
    Cwd(String),
    Shell(bool),
    Target(String),
    Source(String),
    Field(String),
    Account(String),
}

impl ActionField {
    fn apply(self, action: &mut Action) -> Result<(), EditorError> {
        match (self, action) {
            (Self::KeyUsage(value), Action::Key { usage, .. }) => *usage = value,
            (Self::ConsumerUsage(value), Action::Consumer { usage, .. }) => *usage = value,
            (Self::Modifiers(value), Action::Key { mods, .. }) => *mods = value,
            (Self::Modifier(value), Action::Mod { modifier }) => *modifier = value,
            (Self::Page(value), Action::Page { page }) => *page = value,
            (Self::Path(value), Action::Launch { path, .. }) => *path = value,
            (Self::Program(value), Action::Command { program, .. }) => *program = value,
            (Self::Args(value), Action::Launch { args, .. } | Action::Command { args, .. }) => {
                *args = value
            }
            (Self::Cwd(value), Action::Launch { cwd, .. } | Action::Command { cwd, .. }) => {
                *cwd = value
            }
            (Self::Shell(value), Action::Command { shell, .. }) => *shell = value,
            (Self::Target(value), Action::Open { target }) => *target = value,
            (Self::Source(value), Action::Widget { source, .. }) => *source = value,
            (Self::Field(value), Action::Widget { field, .. }) => *field = value,
            (Self::Account(value), Action::Widget { account, .. }) => *account = value,
            _ => {
                return Err(EditError::Invalid(vec![Problem {
                    rule: "action.type".into(),
                    path: "/action".into(),
                    message: "This field doesn't apply to the selected Tile.".into(),
                }])
                .into());
            }
        }
        Ok(())
    }
}

fn edit_action(
    session: &mut Session,
    tile: String,
    field: ActionField,
) -> Result<Done, EditorError> {
    let draft = session.draft().ok_or(EditorError::NoDraft)?;
    let mut action = draft
        .effective_tile(&tile)
        .ok_or_else(|| EditError::MissingTile(tile.clone()))?
        .action;
    field.apply(&mut action)?;
    session.edit(Edit::Action { tile, action })?;
    Ok(Done::Changed)
}
/// Which command an [`Outcome`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    Select,
    Orientation,
    Edit,
    DiscardRejected,
    Add,
    AddGif,
    PlacePreset,
    Gif,
    Resolve,
    Send,
    NewLayout,
    Import,
    Export,
    Load,
}
impl Command {
    pub fn kind(&self) -> CommandKind {
        match self {
            Self::Select { .. } => CommandKind::Select,
            Self::Orientation(_) => CommandKind::Orientation,
            Self::Edit(_) | Self::EditAction { .. } | Self::SetLook { .. } => CommandKind::Edit,
            Self::DiscardRejected => CommandKind::DiscardRejected,
            Self::Add { .. } => CommandKind::Add,
            Self::AddGif { .. } => CommandKind::AddGif,
            Self::PlacePreset { .. } => CommandKind::PlacePreset,
            Self::Gif { .. } => CommandKind::Gif,
            Self::Resolve(_) => CommandKind::Resolve,
            Self::Send => CommandKind::Send,
            Self::NewLayout(_) => CommandKind::NewLayout,
            Self::Import { .. } => CommandKind::Import,
            Self::Export => CommandKind::Export,
            Self::Load => CommandKind::Load,
        }
    }
}

/// The result of the last finished command. `number` grows with every outcome, so two equal
/// failures in a row are still two outcomes.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub number: u64,
    pub command: CommandKind,
    pub result: Result<Done, Failure>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Changed,
    /// The Tile an edit or Add Tile created.
    Tile(String),
    /// The draft's Layout JSON, for the window to save.
    Export(String),
}
/// A refused command: the copy to show and the typed error behind it.
#[derive(Debug, Clone)]
pub struct Failure {
    pub notice: Notice,
    pub error: Arc<SessionError>,
}
/// Two failures are the same only when they are the same report, never because the text matches.
impl PartialEq for Failure {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.error, &other.error)
    }
}
impl Failure {
    fn new(error: SessionError, notice: Notice) -> Self {
        Self {
            notice,
            error: Arc::new(error),
        }
    }
    fn plain(error: SessionError) -> Self {
        let notice = Notice {
            text: error.to_string(),
            detail: String::new(),
        };
        Self::new(error, notice)
    }
    /// The machine-readable refusal, when there is one.
    pub fn refusal(&self) -> Option<ErrorBody> {
        self.error.refusal()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum OpenState {
    Opening,
    Ready,
    /// The saved drafts couldn't be read; nothing was overwritten.
    Failed(Failure),
}
/// Everything the editor screens show, as plain data.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorView {
    pub open: OpenState,
    pub device: String,
    pub device_name: String,
    pub orientation: Orientation,
    pub save_state: SaveState,
    /// The draft for `orientation`; `None` before one is started, imported or read.
    pub layout: Option<LayoutView>,
    pub page: Option<String>,
    pub tile: Option<String>,
    pub conflict: Option<ConflictView>,
    pub add_target: Option<AddTarget>,
    pub push_progress: Option<PushProgress>,
    pub offers_gif: bool,
    pub control_layout: ControlLayout,
    pub outcome: Option<Outcome>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct LayoutView {
    pub name: String,
    pub full_screen: bool,
    pub pages: Vec<PageView>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct PageView {
    pub id: String,
    pub title: String,
    /// A Usage Page (a dashboard); it has no grid or Tiles.
    pub usage: bool,
    pub rows: u8,
    pub cols: u8,
    pub tiles: Vec<TileView>,
}
#[derive(Debug, Clone, PartialEq)]
pub struct TileView {
    /// The effective Tile, including refused Label and Action values.
    pub tile: Tile,
    /// Its refused fields; `Rejected::action_field` names the Action field at fault.
    pub problems: Vec<Rejected>,
    pub gif: Option<GifWork>,
    pub gif_fit: Fit,
}
/// The Device holds a different Layout than the draft; the person decides which stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConflictView {
    /// The Layout name on the Device.
    pub name: String,
}
impl EditorView {
    fn opening(device: &str) -> Self {
        Self {
            open: OpenState::Opening,
            device: device.into(),
            device_name: String::new(),
            orientation: Orientation::Landscape,
            save_state: SaveState::None,
            layout: None,
            page: None,
            tile: None,
            conflict: None,
            add_target: None,
            push_progress: None,
            offers_gif: false,
            control_layout: ControlLayout::default(),
            outcome: None,
        }
    }
}

struct Inner {
    commands: mpsc::UnboundedSender<Command>,
    view: watch::Receiver<EditorView>,
    close: watch::Sender<bool>,
    thread: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
}
/// A window's handle to one Device's editor. Clone it freely; the last clone's drop ends it.
#[derive(Clone)]
pub struct Worker {
    inner: Arc<Inner>,
}
impl Worker {
    /// Starts the thread; the Session opens on it. Needs a Tokio runtime context.
    pub(crate) fn open(handle: Handle, device: &str) -> Result<Self, EditorError> {
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| EditorError::RuntimeUnavailable)?;
        let (commands, queue) = mpsc::unbounded_channel();
        let (publish, view) = watch::channel(EditorView::opening(device));
        let (close, closing) = watch::channel(false);
        let device = device.to_owned();
        let thread = std::thread::Builder::new()
            .name("editor-worker".into())
            .spawn(move || runtime.block_on(run(handle, device, queue, closing, publish)))?;
        Ok(Self {
            inner: Arc::new(Inner {
                commands,
                view,
                close,
                thread: parking_lot::Mutex::new(Some(thread)),
            }),
        })
    }
    /// Stops the worker for every clone and waits until its Session has dropped. Queued edits
    /// that only change the draft are applied and saved first; a queued `Send` or `Load` is
    /// skipped with `EditorError::Stopped`, and GIF work is cancelled. The window calls this
    /// before the Companion shuts down, so the process can't exit ahead of that last save.
    pub async fn close(&self) {
        self.inner.close.send_replace(true);
        let thread = self.inner.thread.lock().take();
        match thread {
            Some(thread) => {
                let _ = tokio::task::spawn_blocking(move || thread.join()).await;
            }
            // Another clone is joining it; the view closes once the Session has dropped.
            None => {
                let mut view = self.inner.view.clone();
                while view.changed().await.is_ok() {}
            }
        }
    }
    /// Queues a command. Commands run in the order they were dispatched; never blocks.
    pub fn dispatch(&self, command: Command) {
        // A closed queue means the worker stopped (shutdown or a failed open); the view says so.
        let _ = self.inner.commands.send(command);
    }
    pub fn subscribe(&self) -> watch::Receiver<EditorView> {
        self.inner.view.clone()
    }
    pub fn view(&self) -> EditorView {
        self.inner.view.borrow().clone()
    }
}

type Sending = Pin<Box<dyn Future<Output = SendReceipt>>>;
struct Loop {
    handle: Handle,
    device: String,
    publish: watch::Sender<EditorView>,
    outcomes: u64,
    outcome: Option<Outcome>,
    sending: Option<Sending>,
}
async fn run(
    handle: Handle,
    device: String,
    mut queue: mpsc::UnboundedReceiver<Command>,
    mut closing: watch::Receiver<bool>,
    publish: watch::Sender<EditorView>,
) {
    let mut session = match handle.open_editor(&device) {
        Ok(session) => session,
        Err(error) => {
            publish.send_modify(|view| view.open = OpenState::Failed(Failure::plain(error.into())));
            return;
        }
    };
    let mut state = Loop {
        handle: handle.clone(),
        device,
        publish,
        outcomes: 0,
        outcome: None,
        sending: None,
    };
    // The Companion's shutdown request, or `Worker::close`.
    let close_requested = closing.clone();
    let stopping = async {
        tokio::select! {
            () = handle.stopping() => {}
            closed = closing.wait_for(|close| *close) => {
                // Every handle dropped: the queue closes too, and its end stops the loop.
                if closed.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        }
    };
    tokio::pin!(stopping);
    let mut listening = true;
    loop {
        state.show(&session);
        tokio::select! {
            biased;
            () = &mut stopping => {
                // Edits queued behind a slow command still reach the drafts file.
                state.drain(&mut session, &mut queue, None).await;
                break;
            }
            command = queue.recv() => match command {
                // A stop can be requested before its notification is ready to poll.
                Some(command) if handle.shutdown_requested() || *close_requested.borrow() => {
                    state.drain(&mut session, &mut queue, Some(command)).await;
                    break;
                }
                Some(command) => state.apply(&mut session, command).await,
                None => break,
            },
            receipt = async { state.sending.as_mut().expect("guarded").await },
                if state.sending.is_some() =>
            {
                state.sending = None;
                // A failed transfer gets the Device-facing copy; refusals before it don't.
                let result = session.finish_send(receipt).map(|()| Done::Changed).map_err(|error| {
                    let notice = session.send_problem(&error);
                    Failure::new(error, notice)
                });
                state.record(CommandKind::Send, result);
            }
            change = session.changed(), if listening => {
                // The change stream closed; commands still run until a stop or the handles go.
                if let Err(SessionError::Send(_)) = change {
                    listening = false;
                }
            }
        }
    }
    // The Session's `Drop` cancels GIF work. Drop it before the view's sender, so a closed
    // view means that cleanup already happened.
    drop(session);
    drop(state);
}
impl Loop {
    /// Applies the queued commands that only change the draft. Those that need the Device are
    /// skipped and say so; an orientation still switches, so later edits land where meant.
    async fn drain(
        &mut self,
        session: &mut Session,
        queue: &mut mpsc::UnboundedReceiver<Command>,
        first: Option<Command>,
    ) {
        for command in first
            .into_iter()
            .chain(std::iter::from_fn(|| queue.try_recv().ok()))
        {
            let kind = command.kind();
            match command {
                Command::Send | Command::Load => {}
                Command::Orientation(orientation) => session.select_orientation(orientation),
                command => {
                    self.apply(session, command).await;
                    continue;
                }
            }
            self.record(kind, Err(Failure::plain(EditorError::Stopped.into())));
        }
        self.show(session);
    }
    async fn apply(&mut self, session: &mut Session, command: Command) {
        let kind = command.kind();
        let result: Result<Done, SessionError> = match command {
            Command::Select { page, tile } => {
                session.select(&page, tile.as_deref());
                Ok(Done::Changed)
            }
            Command::Orientation(orientation) => {
                session.select_orientation(orientation);
                match session.load().await {
                    // An orientation the Device has no Layout for keeps its draft, if any.
                    Ok(()) | Err(SessionError::Layout(LayoutError::NotFound)) => Ok(Done::Changed),
                    Err(error) => Err(error),
                }
            }
            Command::Edit(edit) => session
                .edit(edit)
                .map(|tile| tile.map_or(Done::Changed, Done::Tile))
                .map_err(Into::into),
            Command::EditAction { tile, field } => {
                edit_action(session, tile, field).map_err(Into::into)
            }
            Command::SetLook { tile, look } => session
                .set_look(&tile, &look)
                .map(|()| Done::Changed)
                .map_err(Into::into),
            Command::DiscardRejected => session
                .discard_rejected()
                .map(|()| Done::Changed)
                .map_err(Into::into),
            Command::Add { kind, target } => session
                .add(kind, target)
                .map(Done::Tile)
                .map_err(Into::into),
            Command::AddGif {
                file,
                bytes,
                target,
            } => session
                .add_gif(file, bytes, target)
                .map(Done::Tile)
                .map_err(Into::into),
            Command::PlacePreset {
                preset,
                integration,
                streams,
                draws_graphs,
                target,
            } => session
                .place_preset(&preset, &integration, &streams, draws_graphs, target)
                .map(Done::Tile)
                .map_err(Into::into),
            Command::Gif { tile, edit } => session
                .gif(&tile, edit)
                .map(|()| Done::Changed)
                .map_err(Into::into),
            Command::Resolve(decision) => session
                .resolve(decision)
                .map(|()| Done::Changed)
                .map_err(Into::into),
            Command::Send => match self.begin_send(session) {
                // The outcome lands with the receipt; edits stay live meanwhile.
                Ok(pending) => {
                    self.sending = Some(Box::pin(pending.wait()));
                    return;
                }
                Err(error) => Err(error.into()),
            },
            Command::NewLayout(kind) => session
                .new_layout(kind)
                .map(|()| Done::Changed)
                .map_err(Into::into),
            Command::Import { file, bytes } => {
                session.import(&file, &bytes).map(|()| Done::Changed)
            }
            Command::Export => session.export().map(Done::Export).map_err(Into::into),
            Command::Load => session.load().await.map(|()| Done::Changed),
        };
        self.record(kind, result.map_err(Failure::plain));
    }
    /// The worker, not the screen, reads what the Device supports.
    fn begin_send(&self, session: &mut Session) -> Result<PendingSend, EditorError> {
        let sinks = DeviceId::parse(&self.device)
            .and_then(|id| self.handle.devices().get(&id))
            .and_then(|device| device.diagnostics)
            .map(|diagnostics| diagnostics.sinks);
        session.begin_send(Capabilities {
            sinks: sinks.as_deref(),
        })
    }
    fn record(&mut self, command: CommandKind, result: Result<Done, Failure>) {
        self.outcomes += 1;
        self.outcome = Some(Outcome {
            number: self.outcomes,
            command,
            result,
        });
    }
    fn show(&self, session: &Session) {
        let next = self.view(session);
        self.publish.send_if_modified(|view| {
            let changed = *view != next;
            if changed {
                *view = next;
            }
            changed
        });
    }
    fn view(&self, session: &Session) -> EditorView {
        let device = DeviceId::parse(&self.device).and_then(|id| self.handle.devices().get(&id));
        let draft = session.draft();
        let layout = draft.map(|draft| LayoutView {
            name: draft.layout().name.clone(),
            full_screen: draft.layout().full_screen,
            pages: draft
                .layout()
                .pages
                .iter()
                .map(|page| match page {
                    Page::Grid {
                        id,
                        title,
                        rows,
                        cols,
                        tiles,
                    } => PageView {
                        id: id.clone(),
                        title: title.clone(),
                        usage: false,
                        rows: *rows,
                        cols: *cols,
                        tiles: tiles
                            .iter()
                            .filter_map(|tile| {
                                Some(TileView {
                                    tile: draft.effective_tile(&tile.id)?,
                                    problems: draft
                                        .rejected()
                                        .iter()
                                        .filter(|r| refused_tile(r) == Some(tile.id.as_str()))
                                        .cloned()
                                        .collect(),
                                    gif: session.gif_work(&tile.id).cloned(),
                                    gif_fit: session.gif_fit(&tile.id),
                                })
                            })
                            .collect(),
                    },
                    Page::Dashboard { id, title, .. } => PageView {
                        id: id.clone(),
                        title: title.clone(),
                        usage: true,
                        rows: 0,
                        cols: 0,
                        tiles: Vec::new(),
                    },
                })
                .collect(),
        });
        let (page, tile) = session.selection();
        EditorView {
            open: OpenState::Ready,
            device: self.device.clone(),
            device_name: session.device_name(),
            orientation: session.orientation(),
            save_state: session.save_state(),
            layout,
            page: page.map(str::to_owned),
            tile: tile.map(str::to_owned),
            conflict: draft.and_then(|d| d.conflict()).map(|copy| ConflictView {
                name: copy.layout().name.clone(),
            }),
            add_target: session.add_target().ok(),
            push_progress: session.push_progress(),
            offers_gif: session.offers_gif(),
            control_layout: device.map(|d| d.control_layout).unwrap_or_default(),
            outcome: self.outcome.clone(),
        }
    }
}
fn refused_tile(rejected: &Rejected) -> Option<&str> {
    match &rejected.edit {
        Edit::Label { tile, .. } | Edit::Action { tile, .. } => Some(tile),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCompanion;
    use std::collections::BTreeMap;
    use std::time::Duration;
    use td_core::layout::{Action, StreamType, TileRender};

    #[tokio::test(flavor = "multi_thread")]
    async fn place_preset_places_a_preset_tile_at_the_target_cell() {
        let td = TestCompanion::start().await;
        let device = td.plug_device("mock0001").await;
        let worker = td.handle().open_editor_worker(&device).unwrap();
        let mut view = worker.subscribe();

        worker.dispatch(Command::NewLayout(NewLayout::Blank));
        let preset = PresetTile {
            id: "cpu-graph".into(),
            name: "CPU Load".into(),
            action: serde_json::json!({
                "type": "widget",
                "source": "this_pc",
                "field": "cpu_load",
                "account": ""
            }),
            render: Some(TileRender::Graph),
            streams: Some(BTreeMap::from([("value".into(), StreamType::Number)])),
            warn: None,
            style: None,
            input: false,
        };
        let streams = vec![DataStream {
            id: "cpu_load".into(),
            kind: "numeric".into(),
            unit: Some("%".into()),
            settable: false,
        }];
        worker.dispatch(Command::PlacePreset {
            preset,
            integration: "this_pc".into(),
            streams,
            draws_graphs: true,
            target: AddTarget::Cell { row: 1, col: 2 },
        });

        let shown = tokio::time::timeout(
            Duration::from_secs(10),
            view.wait_for(|v| v.outcome.as_ref().is_some_and(|o| o.number >= 2)),
        )
        .await
        .expect("timed out waiting for PlacePreset")
        .expect("worker stopped")
        .clone();
        let outcome = shown.outcome.as_ref().unwrap();
        assert_eq!(outcome.command, CommandKind::PlacePreset);
        let tile_id = match outcome.result.as_ref().unwrap() {
            Done::Tile(id) => id.clone(),
            other => panic!("expected Done::Tile, got {other:?}"),
        };
        assert_eq!(shown.tile.as_deref(), Some(tile_id.as_str()));
        let tile = &shown.layout.as_ref().unwrap().pages[0].tiles[0].tile;
        assert_eq!(tile.id, tile_id);
        assert_eq!(tile.label, "CPU Load");
        assert_eq!(tile.row, 1);
        assert_eq!(tile.col, 2);
        assert_eq!(tile.render, Some(TileRender::Graph));
        assert_eq!(
            tile.action,
            Action::Widget {
                source: "this_pc".into(),
                field: "cpu_load".into(),
                account: String::new(),
            }
        );
    }
}
