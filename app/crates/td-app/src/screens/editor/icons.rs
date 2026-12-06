//! Wires the Layout editor's icon picker to the Companion and draws stored file icons.

use super::{AppWindow, Command, Edit, Page, PageView, Screens, sync};
use crate::screens::wake;
use crate::{EditorTools, IconHit, IconPicker};
use slint::{
    ComponentHandle, Image, ModelRc, Rgba8Pixel, SharedPixelBuffer, SharedString, VecModel,
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    future::{Future, pending},
    pin::Pin,
    rc::Rc,
};
use td_companion::icon_picker::{IconPickerSession, IconPickerView, Problem, Source, Unavailable};
use td_core::{Orientation, editing::Appearance};
use tokio::sync::{mpsc, oneshot};

#[derive(Default)]
pub(super) struct Icons {
    connection: OnceCell<Connection>,
    open: Cell<bool>,
    shown: RefCell<Option<IconPickerView>>,
    hits: Rc<VecModel<IconHit>>,
    pick: RefCell<Option<Pick>>,
    images: RefCell<HashMap<String, Option<Image>>>,
    loading: RefCell<HashMap<String, PendingLoad>>,
}

struct Connection {
    session: IconPickerSession,
    requests: mpsc::UnboundedSender<Request>,
    runtime: tokio::runtime::Handle,
}

struct DecodedIcon {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

struct PendingLoad {
    result: oneshot::Receiver<Option<DecodedIcon>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for PendingLoad {
    fn drop(&mut self) {
        self.task.abort();
    }
}

enum Request {
    Open(Source),
    Search(String, bool),
    Pick(String, oneshot::Sender<Option<String>>),
    Close,
}

struct Pick {
    editor: u64,
    orientation: Orientation,
    tile: String,
    result: oneshot::Receiver<Option<String>>,
}

impl Icons {
    fn send(&self, request: Request) {
        if let Some(connection) = self.connection.get() {
            let _ = connection.requests.send(request);
        }
    }

    fn close(&self) {
        self.pick.borrow_mut().take();
        if self.open.replace(false) {
            self.send(Request::Close);
        }
    }

    fn forget_image(&self, id: &str) {
        self.images.borrow_mut().remove(id);
        self.loading.borrow_mut().remove(id);
    }

    /// Moves completed background icon decodes into the UI-thread image cache.
    pub(super) fn drain_loaded(&self) {
        let mut loading = self.loading.borrow_mut();
        if loading.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        loading.retain(|id, pending| match pending.result.try_recv() {
            Ok(decoded) => {
                finished.push((id.clone(), decoded));
                false
            }
            Err(oneshot::error::TryRecvError::Empty) => true,
            Err(oneshot::error::TryRecvError::Closed) => {
                finished.push((id.clone(), None));
                false
            }
        });
        drop(loading);
        if finished.is_empty() {
            return;
        }
        let mut images = self.images.borrow_mut();
        for (id, decoded) in finished {
            let image = decoded.map(|icon| rgba_image(&icon.rgba, icon.width, icon.height));
            images.insert(id, image);
        }
    }

    /// Let an icon be looked up again once it has left the Page.
    pub(super) fn forget_missing_images(&self, page: Option<&PageView>) {
        self.images.borrow_mut().retain(|id, image| {
            image.is_some()
                || page.is_some_and(|page| {
                    page.tiles.iter().any(|tile| {
                        tile.tile
                            .icon
                            .as_deref()
                            .and_then(|icon| icon.strip_prefix("file:"))
                            == Some(id.as_str())
                    })
                })
        });
    }

    pub(super) fn file_image(&self, icon: &str) -> Option<Image> {
        let id = icon.strip_prefix("file:")?;
        if let Some(image) = self.images.borrow().get(id) {
            return image.clone();
        }
        let mut loading = self.loading.borrow_mut();
        if loading.contains_key(id) {
            return None;
        }
        let connection = self.connection.get()?;
        let (reply, result) = oneshot::channel();
        let session = connection.session.clone();
        let icon = icon.to_owned();
        let task = connection.runtime.spawn_blocking(move || {
            let decoded = session
                .icon_file(&icon)
                .and_then(|file| td_host::deck_assets::decode_tdi1(&file).ok())
                .map(|rgba| {
                    let width = rgba.width();
                    let height = rgba.height();
                    DecodedIcon {
                        rgba: rgba.into_raw(),
                        width,
                        height,
                    }
                });
            let _ = reply.send(decoded);
            wake();
        });
        loading.insert(id.to_owned(), PendingLoad { result, task });
        None
    }
}

// Start requests in input order. Replacing the future lets a new query or Close
// drop a pending debounce while the Companion guards the generation of its results.
async fn run(session: IconPickerSession, mut requests: mpsc::UnboundedReceiver<Request>) {
    let mut work: Pin<Box<dyn Future<Output = ()> + Send>> = Box::pin(pending());
    loop {
        let request = tokio::select! {
            biased;
            () = &mut work => {
                work = Box::pin(pending());
                continue;
            }
            request = requests.recv() => request,
        };
        let Some(request) = request else {
            session.close();
            return;
        };
        let session = session.clone();
        work = Box::pin(async move {
            match request {
                Request::Open(source) => session.open(source).await,
                Request::Search(query, now) => session.search(query, now).await,
                Request::Pick(key, result) => {
                    let _ = result.send(session.pick(&key).await.ok());
                    wake();
                }
                Request::Close => session.close(),
            }
        });
    }
}

impl Screens {
    pub(super) fn wire_icon_picker(self: &Rc<Self>, ui: &AppWindow) {
        let icons = &self.editor.icons;
        let session = self.handle.icon_picker().with_settings(self.config.clone());
        let (sender, requests) = mpsc::unbounded_channel();
        self.watch("icon-picker".into(), session.subscribe());
        self.spawn(run(session.clone(), requests));
        let _ = icons.connection.set(Connection {
            session,
            requests: sender,
            runtime: self.runtime.clone(),
        });

        let picker = ui.global::<IconPicker>();
        picker.set_hits(ModelRc::from(icons.hits.clone()));
        on!(self, picker, on_choose_source, |s, source: SharedString| {
            if let Some(ui) = s.ui.upgrade() {
                s.open_icon_source(&ui, &source);
            }
        });
        on!(
            self,
            picker,
            on_search,
            |s, query: SharedString, now: bool| {
                let icons = &s.editor.icons;
                if icons.open.get()
                    && icons.pick.borrow().is_none()
                    && let Some(ui) = s.ui.upgrade()
                {
                    let picker = ui.global::<IconPicker>();
                    picker.set_query(query.clone());
                    reset_search(icons, &picker);
                    icons.send(Request::Search(query.into(), now));
                }
            }
        );
        on!(self, picker, on_pick, |s, key: SharedString| {
            if let Some(ui) = s.ui.upgrade() {
                s.pick_icon(&ui, key.into());
            }
        });
        on!(self, picker, on_open_link, |s, page: SharedString| {
            if matches!(page.as_str(), "icon-packs" | "brandfetch")
                && let Some(ui) = s.ui.upgrade()
            {
                s.editor.icons.close();
                ui.global::<EditorTools>().set_popup("look".into());
                // Icon packs live under Plugins' Icons; Brandfetch has its own page.
                let sub = if page == "brandfetch" {
                    "plugin:brandfetch"
                } else {
                    ""
                };
                s.navigate(crate::nav::Tab::Plugins, sub);
            }
        });
        on!(self, picker, on_closed, |s| s.editor.icons.close());
    }

    fn open_icon_source(&self, ui: &AppWindow, name: &str) {
        let source = match name {
            "builtin" => Source::Builtin,
            "packs" => Source::Packs,
            "brandfetch" => Source::Brandfetch,
            _ => return,
        };
        let icons = &self.editor.icons;
        if icons.open.get() && icons.pick.borrow().is_some() {
            return;
        }
        icons.open.set(true);
        let picker = ui.global::<IconPicker>();
        picker.set_source(name.into());
        picker.set_query("".into());
        picker.set_busy(false);
        reset_search(icons, &picker);
        icons.send(Request::Open(source));
    }

    fn pick_icon(&self, ui: &AppWindow, key: String) {
        let icons = &self.editor.icons;
        if !icons.open.get() || icons.pick.borrow().is_some() {
            return;
        }
        let Some((orientation, tile)) = self
            .with_shown(|view, _| Some((view.orientation, view.tile.clone()?)))
            .flatten()
        else {
            return;
        };
        let (reply, result) = oneshot::channel();
        *icons.pick.borrow_mut() = Some(Pick {
            editor: self.editor.opens.get(),
            orientation,
            tile,
            result,
        });
        ui.global::<IconPicker>().set_busy(true);
        icons.send(Request::Pick(key, reply));
    }

    pub(super) fn show_icon_picker(&self, ui: &AppWindow) {
        let icons = &self.editor.icons;
        let tools = ui.global::<EditorTools>();
        if ui.get_page() != Page::Layout || tools.get_popup() != "icon" {
            icons.close();
        }
        let picker = ui.global::<IconPicker>();
        self.finish_icon_pick(ui);
        picker.set_busy(icons.pick.borrow().is_some());
        if !icons.open.get() {
            return;
        }
        let Some(connection) = icons.connection.get() else {
            return;
        };
        let view = connection.session.view();
        if picker.get_source() != source_name(view.source)
            || picker.get_query().trim() != view.query
            || icons.shown.borrow().as_ref() == Some(&view)
        {
            return;
        }
        show_view(&picker, icons, &view);
        *icons.shown.borrow_mut() = Some(view);
    }

    fn finish_icon_pick(&self, ui: &AppWindow) {
        let icons = &self.editor.icons;
        let (pick, file) = {
            let mut pending = icons.pick.borrow_mut();
            let Some(pick) = pending.as_mut() else {
                return;
            };
            let file = match pick.result.try_recv() {
                Ok(file) => file,
                Err(oneshot::error::TryRecvError::Empty) => return,
                Err(oneshot::error::TryRecvError::Closed) => None,
            };
            (pending.take(), file)
        };
        let (Some(pick), Some(file)) = (pick, file) else {
            return;
        };
        let Some(worker) = self.editor.worker.borrow().clone() else {
            return;
        };
        let view = worker.view();
        if self.editor.opens.get() != pick.editor
            || view.orientation != pick.orientation
            || !view.layout.as_ref().is_some_and(|layout| {
                layout
                    .pages
                    .iter()
                    .any(|page| page.tiles.iter().any(|t| t.tile.id == pick.tile))
            })
        {
            return;
        }
        // Preparing the Asset may have filled an earlier miss for the same file.
        if let Some(id) = file.strip_prefix("file:") {
            icons.forget_image(id);
        }
        let same_tile = view.tile.as_deref() == Some(pick.tile.as_str());
        worker.dispatch(Command::Edit(Edit::Renderer {
            tile: pick.tile,
            appearance: Appearance::Plain {
                action: None,
                icon: Some(file),
                asset: None,
            },
        }));
        if icons.open.get() && same_tile {
            icons.close();
            ui.global::<EditorTools>().set_popup("look".into());
        }
    }
}

fn reset_search(icons: &Icons, picker: &IconPicker<'_>) {
    *icons.shown.borrow_mut() = None;
    sync(&icons.hits, Vec::new());
    picker.set_status("".into());
    picker.set_status_error(false);
    picker.set_link("".into());
    picker.set_link_text("".into());
}

fn show_view(picker: &IconPicker<'_>, icons: &Icons, view: &IconPickerView) {
    use Unavailable::*;
    let (link, link_text) = match view.unavailable {
        Some(PacksOff | NoPacks) => ("icon-packs", "Open Icon packs"),
        Some(BrandfetchOff | NoCredentials) => ("brandfetch", "Open Brandfetch logos"),
        None => ("", ""),
    };
    let hits = view
        .hits
        .iter()
        .map(|hit| IconHit {
            key: hit.key.as_str().into(),
            name: hit.name.as_str().into(),
            detail: hit.detail.as_str().into(),
            attribution: hit.attribution.as_str().into(),
            image: hit.thumb.as_ref().map_or_else(Image::default, |thumb| {
                rgba_image(&thumb.rgba, thumb.width, thumb.height)
            }),
            has_image: hit.thumb.is_some(),
            preparing: view.preparing.as_ref() == Some(&hit.key),
        })
        .collect();
    sync(&icons.hits, hits);
    picker.set_status(status(view).into());
    picker.set_status_error(view.problem.is_some());
    picker.set_link(link.into());
    picker.set_link_text(link_text.into());
}

fn source_name(source: Source) -> &'static str {
    match source {
        Source::Builtin => "builtin",
        Source::Packs => "packs",
        Source::Brandfetch => "brandfetch",
    }
}

fn status(view: &IconPickerView) -> String {
    let brand = view.source == Source::Brandfetch;
    if let Some(reason) = view.unavailable {
        return match reason {
            Unavailable::PacksOff => "Icon packs are off.",
            Unavailable::NoPacks => "No Icon pack is installed yet.",
            Unavailable::BrandfetchOff => "Brandfetch logos are off.",
            Unavailable::NoCredentials => {
                "Add your Brandfetch client ID and API key to search logos."
            }
        }
        .into();
    }
    if view.preparing.is_some() {
        return if brand {
            "Getting the logo from Brandfetch…"
        } else {
            "Preparing the icon…"
        }
        .into();
    }
    if let Some(problem) = view.problem {
        return match problem {
            Problem::RateLimited => {
                "Too many Brandfetch searches for now. Wait a few minutes, then retry."
            }
            Problem::BadQuery => "Brandfetch couldn't search for that. Try a shorter brand name.",
            Problem::Offline => {
                "Can't reach Brandfetch. Check the internet connection, then retry."
            }
            Problem::Unavailable => "Brandfetch couldn't answer. Retry in a moment.",
            Problem::KeyRefused => {
                "Brandfetch refused the API key. Check it on the Brandfetch logos page."
            }
            Problem::Quota => {
                "Your Brandfetch API requests are used up. Check your plan in the Brandfetch developer portal."
            }
            Problem::StoreFull => {
                "This PC's Asset store is full. Remove Tiles you don't use and send the Layout."
            }
            Problem::RenderFailed | Problem::Worker if brand => {
                "Couldn't prepare that logo. Nothing changed."
            }
            Problem::RenderFailed | Problem::Worker => {
                "Couldn't prepare that icon. Nothing changed."
            }
        }
        .into();
    }
    if view.searching {
        return if brand {
            "Searching Brandfetch…"
        } else {
            "Searching…"
        }
        .into();
    }
    if view.searched && view.hits.is_empty() && !view.query.is_empty() {
        return if brand {
            format!("No brands match “{}”.", view.query)
        } else {
            format!("No icons match “{}”. Try a shorter word.", view.query)
        };
    }
    match view.source {
        Source::Packs if view.query.is_empty() => "Icons from your installed Icon packs.",
        Source::Brandfetch if !view.searched => "Search for a brand by name or domain.",
        _ => "",
    }
    .into()
}

fn rgba_image(rgba: &[u8], width: u32, height: u32) -> Image {
    Image::from_rgba8(SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
        rgba, width, height,
    ))
}
