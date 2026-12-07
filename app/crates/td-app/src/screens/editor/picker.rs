//! The docked Tile action picker. Rows come from td-core's catalog and the enabled plugins'
//! Preset tiles; a choice becomes the same stored action and renderer as before the merge, so
//! old Layouts and the Device payload don't change.
use super::*;
use crate::{EditorTools, GifSupport, PickerPage, PickerRow, PickerSource};
use slint::ComponentHandle;
use td_core::{
    editing::Appearance,
    layout::{Action, Tile},
    tile_catalog::{self, Draw, Entry, Match, Selection, Target},
};
use td_host::integrations::{IntegrationSummary, PresetTile, spotify::model::UnavailableReason};

/// One action the picker can offer now.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Item {
    pub id: String,
    pub name: String,
    pub source: String,
    pub old: Vec<&'static str>,
    pub keywords: Vec<&'static str>,
    pub entry: Option<&'static Entry>,
}

fn widget_field(preset: &PresetTile) -> Option<&str> {
    preset.action.get("field")?.as_str()
}

/// Why a Tile with this action can't run on the edited Device, from the same check the Layout
/// push uses. An absent Device fails closed.
pub(crate) fn action_unavailable(
    action: Action,
    device: Option<&DeviceSummary>,
) -> Option<UnavailableReason> {
    let tile = Tile {
        id: String::new(),
        label: String::new(),
        row: 0,
        col: 0,
        row_span: 1,
        col_span: 1,
        icon: None,
        asset: None,
        render: None,
        streams: None,
        unit: None,
        warn: None,
        style: None,
        input: false,
        action,
    };
    td_companion::editor::tile_unavailable(&tile, device)
}

/// Why a picker action can't go on the edited Device, or `None` when it can.
pub(crate) fn unavailable(
    item: &Item,
    device: Option<&DeviceSummary>,
) -> Option<UnavailableReason> {
    let field = item.entry?.shows.first()?.field;
    if item.source == "basics" {
        return None;
    }
    action_unavailable(
        Action::Widget {
            source: item.source.clone(),
            field: field.into(),
            account: String::new(),
        },
        device,
    )
}

/// Every action on offer: the basics, and each enabled plugin's entries that it really provides.
pub(crate) fn items(summaries: &[IntegrationSummary]) -> Vec<Item> {
    let enabled = |id: &str| summaries.iter().find(|s| s.id == id && s.enabled);
    let mut items: Vec<Item> = tile_catalog::ENTRIES
        .iter()
        .filter(|e| {
            e.source == "basics"
                || enabled(e.source).is_some_and(|s| {
                    e.shows.iter().any(|shows| {
                        s.presets
                            .iter()
                            .any(|p| widget_field(p) == Some(shows.field))
                    })
                })
        })
        .map(|e| Item {
            id: e.id.into(),
            name: e.name.into(),
            source: e.source.into(),
            old: e.old.to_vec(),
            keywords: e.keywords.to_vec(),
            entry: Some(e),
        })
        .collect();
    if let Some(custom) = enabled("custom") {
        let mut seen = Vec::new();
        for preset in &custom.presets {
            let Some(field) = widget_field(preset) else {
                continue;
            };
            if seen.contains(&field) {
                continue;
            }
            seen.push(field);
            let name = preset
                .name
                .strip_suffix(" value")
                .or_else(|| preset.name.strip_suffix(" graph"))
                .unwrap_or(&preset.name);
            items.push(Item {
                id: format!("custom:{field}"),
                name: name.into(),
                source: "custom".into(),
                old: vec![],
                keywords: vec![],
                entry: None,
            });
        }
    }
    items
}

pub(crate) fn source_name(id: &str) -> &'static str {
    tile_catalog::SOURCES
        .iter()
        .find(|(s, _)| *s == id)
        .map_or("", |(_, name)| name)
}

/// The rail: All, then each source that has an action on offer.
pub(crate) fn sources(items: &[Item]) -> Vec<PickerSource> {
    std::iter::once(("all", "All"))
        .chain(
            tile_catalog::SOURCES
                .iter()
                .copied()
                .filter(|(id, _)| items.iter().any(|i| i.source == *id)),
        )
        .map(|(id, name)| PickerSource {
            id: id.into(),
            name: name.into(),
        })
        .collect()
}

/// The list for a source and a search. A search covers every source; All and a search put
/// each source's name above its rows. `blocked` names why an action can't go on this Device.
pub(crate) fn rows(
    items: &[Item],
    source: &str,
    query: &str,
    current: Option<&str>,
    gif: &GifSupport,
    blocked: &dyn Fn(&Item) -> Option<&'static str>,
) -> Vec<PickerRow> {
    let searching = !query.trim().is_empty();
    let mut rows = Vec::new();
    for (id, name) in tile_catalog::SOURCES {
        if !searching && source != "all" && source != *id {
            continue;
        }
        let group: Vec<PickerRow> = items
            .iter()
            .filter(|i| i.source == *id)
            .filter_map(|i| {
                let found = tile_catalog::search(&i.name, &i.old, &i.keywords, query)?;
                let gif_row = i.id == "gif";
                let refused = blocked(i);
                Some(PickerRow {
                    id: i.id.as_str().into(),
                    name: i.name.as_str().into(),
                    source: i.source.as_str().into(),
                    old: match found {
                        Match::Old(Some(old)) => old.into(),
                        _ => "".into(),
                    },
                    header: false,
                    current: current == Some(i.id.as_str()),
                    enabled: refused.is_none() && (!gif_row || gif.enabled),
                    reason: match refused {
                        Some(reason) => reason.into(),
                        None if gif_row => gif.reason.clone(),
                        None => "".into(),
                    },
                })
            })
            .collect();
        if group.is_empty() {
            continue;
        }
        if searching || source == "all" {
            rows.push(PickerRow {
                id: format!("header:{id}").into(),
                name: (*name).into(),
                source: (*id).into(),
                header: true,
                enabled: true,
                ..Default::default()
            });
        }
        rows.extend(group);
    }
    rows
}

/// The Draw as choices for one value, without Graph where the Device can't draw one.
fn draws(entry: &Item, shows: usize, draws_graphs: bool) -> Vec<Draw> {
    let all: &[Draw] = match entry.entry {
        Some(e) => e.shows.get(shows).map_or(&[], |s| s.draw),
        None => &[Draw::Number, Draw::Graph],
    };
    all.iter()
        .copied()
        .filter(|d| *d != Draw::Graph || draws_graphs)
        .collect()
}

/// The Draw as choice when an action is first picked: Meter where offered, else Graph when
/// the Device draws graphs, else Number.
fn default_draw(item: &Item, draws_graphs: bool) -> Draw {
    let choices = draws(item, 0, draws_graphs);
    if choices.contains(&Draw::Meter) {
        Draw::Meter
    } else if draws_graphs && choices.contains(&Draw::Graph) {
        Draw::Graph
    } else {
        Draw::Number
    }
}

/// True when choosing the item opens its page.
pub(crate) fn has_options(item: &Item, draws_graphs: bool) -> bool {
    match item.entry {
        Some(e) => {
            e.has_options()
                && (e.shows.len() > 1
                    || e.source == "basics"
                    || e.id == "volume:slider"
                    || draws(item, 0, draws_graphs).len() > 1)
        }
        None => draws_graphs,
    }
}

/// The Sticky modifier's keys, as stored and as shown.
pub(crate) const MODIFIERS: [(&str, &str); 4] = [
    ("ctrl", "Ctrl"),
    ("shift", "Shift"),
    ("alt", "Alt"),
    ("win", "Win"),
];

/// The page of the selected Tile's action.
pub(crate) fn page(
    item: &Item,
    selection: &Selection,
    tile: Option<&Tile>,
    draws_graphs: bool,
) -> PickerPage {
    let names = |list: Vec<&str>| {
        let list: Vec<SharedString> = list.into_iter().map(SharedString::from).collect();
        ModelRc::from(Rc::new(VecModel::from(list)))
    };
    let shows: Vec<&str> = item
        .entry
        .map(|e| e.shows.iter().map(|s| s.name).collect())
        .unwrap_or_default();
    let draw = draws(item, selection.shows, draws_graphs);
    PickerPage {
        id: item.id.as_str().into(),
        name: item.name.as_str().into(),
        plugin: source_name(&item.source)
            .to_string()
            .replace("Basics", "")
            .into(),
        info: item.entry.map_or("", |e| e.info).into(),
        shows: names(if shows.len() > 1 { shows } else { vec![] }),
        shows_index: selection.shows as i32,
        draw: names(if draw.len() > 1 {
            draw.iter().map(|d| d.name()).collect()
        } else {
            vec![]
        }),
        draw_index: draw.iter().position(|d| *d == selection.draw).unwrap_or(0) as i32,
        keys: names(if item.id == "mod" {
            MODIFIERS.iter().map(|(_, name)| *name).collect()
        } else {
            vec![]
        }),
        key_index: match tile.map(|t| &t.action) {
            Some(Action::Mod { modifier }) => {
                let stored = serde_json::to_value(modifier).unwrap_or_default();
                MODIFIERS
                    .iter()
                    .position(|(id, _)| stored.as_str() == Some(id))
                    .unwrap_or(0) as i32
            }
            _ => 0,
        },
    }
}

/// The plugin and Preset tile that store a target.
pub(crate) fn preset_for<'a>(
    summaries: &'a [IntegrationSummary],
    target: &Target,
) -> Option<(&'a IntegrationSummary, &'a PresetTile)> {
    let summary = summaries.iter().find(|s| s.id == target.source)?;
    let matching: Vec<&PresetTile> = summary
        .presets
        .iter()
        .filter(|p| widget_field(p) == Some(target.field.as_str()))
        .collect();
    let preset = matching
        .iter()
        .find(|p| p.render == target.draw.render())
        .or_else(|| matching.first())?;
    Some((summary, preset))
}

/// The appearance that stores a target, drawn as chosen. A Number is a plain Tile that keeps
/// its icon; an entry without Draw as keeps its Preset's own renderer.
pub(crate) fn appearance(
    summary: &IntegrationSummary,
    preset: &PresetTile,
    target: &Target,
    fixed: bool,
    icon: Option<String>,
    draws_graphs: bool,
) -> Option<Appearance> {
    let action: Action = serde_json::from_value(preset.action.clone()).ok()?;
    let plain = Appearance::Plain {
        action: Some(action),
        icon,
        asset: None,
    };
    if fixed {
        return Some(
            td_companion::editor::placed_appearance(
                preset,
                &summary.id,
                &summary.streams,
                draws_graphs,
            )
            .unwrap_or(plain),
        );
    }
    let Some(render) = target.draw.render() else {
        return Some(plain);
    };
    let mut drawn = preset.clone();
    drawn.render = Some(render);
    drawn.input = false;
    if preset.render != Some(render) {
        // Drop renderer-specific streams (such as a meter's caption) and styles when switching
        // renderers; `placed_appearance` binds `value` and fills `unit`/`warn` where allowed.
        drawn.style = None;
        drawn.streams = None;
    }
    Some(
        td_companion::editor::placed_appearance(
            &drawn,
            &summary.id,
            &summary.streams,
            draws_graphs,
        )
        .unwrap_or(plain),
    )
}

/// The Renderer edit that turns a Tile into a selection, keeping its id and label.
pub(crate) fn renderer_edit(
    summaries: &[IntegrationSummary],
    tile: &Tile,
    selection: &Selection,
    draws_graphs: bool,
) -> Option<Edit> {
    let target = selection.target()?;
    let fixed = tile_catalog::entry(&selection.entry)
        .and_then(|e| e.shows.get(selection.shows))
        .is_some_and(|s| s.draw.is_empty());
    let (summary, preset) = preset_for(summaries, &target)?;
    let icon = tile.render.is_none().then(|| tile.icon.clone()).flatten();
    Some(Edit::Renderer {
        tile: tile.id.clone(),
        appearance: appearance(summary, preset, &target, fixed, icon, draws_graphs)?,
    })
}

impl Screens {
    pub(super) fn wire_picker(self: &Rc<Self>, ui: &AppWindow) {
        let tools = ui.global::<EditorTools>();
        tools.set_picker_rows(ModelRc::from(self.editor.models.picker_rows.clone()));
        tools.set_picker_sources(ModelRc::from(self.editor.models.picker_sources.clone()));
        on!(self, tools, on_picker_filter, |s| s.show_picker());
        on!(self, tools, on_open_action, |s| s.open_action());
        on!(self, tools, on_open_plugins, |s| s
            .navigate(crate::nav::Tab::Plugins, ""));
        on!(self, tools, on_picker_choose, |s, id: SharedString| s
            .picker_choose(&id));
        on!(self, tools, on_picker_shows, |s, index: i32| s
            .picker_option(Some(index), None));
        on!(self, tools, on_picker_draw, |s, index: i32| s
            .picker_option(None, Some(index)));
        on!(self, tools, on_picker_key, |s, index: i32| {
            let Some((id, _)) = usize::try_from(index).ok().and_then(|i| MODIFIERS.get(i)) else {
                return;
            };
            if let Some(Ok(command)) =
                s.with_shown(|view, _| super::toolbar::command(view, "mod", id))
            {
                s.dispatch(command);
            }
        });
    }

    /// The Device the editor is editing, when the Companion knows it.
    pub(super) fn edited_device(&self) -> Option<DeviceSummary> {
        self.with_shown(|v, _| td_companion::devices::DeviceId::parse(&v.device))
            .flatten()
            .and_then(|id| self.handle.devices().get(&id))
    }

    fn draws_graphs(&self) -> bool {
        self.with_shown(|v, _| td_companion::devices::DeviceId::parse(&v.device))
            .flatten()
            .and_then(|id| self.handle.devices().get(&id))
            .and_then(|d| d.capabilities)
            .is_some_and(|c| c.tile_kinds.iter().any(|k| k == "graph"))
    }

    fn selected_tile(&self) -> Option<Tile> {
        self.with_shown(|view, _| {
            let (_, _, page) = current(view)?;
            page.tiles
                .iter()
                .find(|t| Some(&t.tile.id) == view.tile.as_ref())
                .map(|t| t.tile.clone())
        })
        .flatten()
    }

    /// Opens the picker on the selected Tile's action: on its page when it has options.
    pub(super) fn open_action(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let tools = ui.global::<EditorTools>();
        let summaries = self.handle.integrations().summaries();
        let items = items(&summaries);
        let detail = self
            .selected_tile()
            .and_then(|t| tile_catalog::classify(&t))
            .and_then(|sel| items.iter().find(|i| i.id == sel.entry).cloned())
            .is_some_and(|item| has_options(&item, self.draws_graphs()))
            || !tools.get_state().problem.is_empty();
        tools.set_picker_source("all".into());
        tools.set_picker_query("".into());
        tools.set_error("".into());
        tools.set_picker_detail(detail);
        tools.set_picker("action".into());
        self.show_picker();
    }

    /// Refills the rail, the rows and the page from the current Tile and search.
    pub(super) fn show_picker(&self) {
        let Some(ui) = self.ui.upgrade() else { return };
        let tools = ui.global::<EditorTools>();
        if tools.get_picker().is_empty() {
            return;
        }
        let summaries = self.handle.integrations().summaries();
        let items = items(&summaries);
        let tile = (tools.get_picker() == "action")
            .then(|| self.selected_tile())
            .flatten();
        let selection = tile.as_ref().and_then(tile_catalog::classify);
        let current = selection.as_ref().map(|s| s.entry.as_str());
        let sources = sources(&items);
        if !sources.iter().any(|s| s.id == tools.get_picker_source()) {
            tools.set_picker_source("all".into());
        }
        sync(&self.editor.models.picker_sources, sources);
        let device = self.edited_device();
        let rows = rows(
            &items,
            &tools.get_picker_source(),
            &tools.get_picker_query(),
            current,
            &tools.get_state().gif_support,
            &|item| unavailable(item, device.as_ref()).map(UnavailableReason::message),
        );
        sync(&self.editor.models.picker_rows, rows);
        let item = selection
            .as_ref()
            .and_then(|s| items.iter().find(|i| i.id == s.entry));
        match (item, &selection) {
            (Some(item), Some(selection)) => {
                let mut page = page(item, selection, tile.as_ref(), self.draws_graphs());
                // The same models each time, so a choice made with the keyboard keeps focus.
                let models = &self.editor.models;
                page.shows = keep(&models.page_shows, &page.shows);
                page.draw = keep(&models.page_draw, &page.draw);
                page.keys = keep(&models.page_keys, &page.keys);
                tools.set_picker_page(page)
            }
            _ if tools.get_picker_detail() && tile.is_some() => {
                // A plugin action the catalog doesn't know: its raw fields still edit it.
                tools.set_picker_page(PickerPage {
                    name: tools.get_state().action,
                    ..Default::default()
                })
            }
            _ => tools.set_picker_detail(false),
        }
    }

    fn picker_choose(&self, id: &str) {
        let Some(ui) = self.ui.upgrade() else { return };
        let tools = ui.global::<EditorTools>();
        let adding = tools.get_picker() == "add";
        let summaries = self.handle.integrations().summaries();
        let items = items(&summaries);
        let Some(item) = items.iter().find(|i| i.id == id).cloned() else {
            return;
        };
        // The row is disabled; a choice that still arrives can't place what the Device refuses.
        if unavailable(&item, self.edited_device().as_ref()).is_some() {
            return;
        }
        let draws_graphs = self.draws_graphs();
        let opens = has_options(&item, draws_graphs);
        if id == "gif" {
            tools.invoke_close_picker();
            self.pick_gif(adding);
            return;
        }
        if adding {
            let Some(target) = self.editor.add_target.get() else {
                return;
            };
            if item.source == "basics" {
                let Some(kind) = super::toolbar::add_kind(id) else {
                    return;
                };
                self.dispatch(Command::Add { kind, target });
            } else {
                let selection = Selection {
                    entry: item.id.clone(),
                    shows: 0,
                    draw: default_draw(&item, draws_graphs),
                };
                let Some((summary, preset)) =
                    selection.target().and_then(|t| preset_for(&summaries, &t))
                else {
                    return;
                };
                self.dispatch(Command::PlacePreset {
                    integration: summary.id.clone(),
                    preset: preset.clone(),
                    streams: summary.streams.clone(),
                    draws_graphs,
                    target,
                });
            }
            // The new Tile becomes the selection; its page opens when it arrives.
            self.editor.follow.set(opens);
            if !opens {
                tools.invoke_close_picker();
            }
            return;
        }
        let Some(tile) = self.selected_tile() else {
            return;
        };
        let same = tile_catalog::classify(&tile).is_some_and(|s| s.entry == item.id);
        let edit = if same {
            // Choosing the current action opens its page and keeps what the Tile has.
            None
        } else if item.source == "basics" {
            let command = self.with_shown(|view, _| super::toolbar::command(view, "kind", id));
            match command {
                Some(Ok(command)) => Some(command),
                Some(Err(error)) => {
                    tools.set_error(error.into());
                    None
                }
                None => None,
            }
        } else {
            let draw = tile_catalog::classify(&tile)
                .filter(|s| s.entry == item.id)
                .map_or_else(|| default_draw(&item, draws_graphs), |s| s.draw);
            let selection = Selection {
                entry: item.id.clone(),
                shows: 0,
                draw,
            };
            renderer_edit(&summaries, &tile, &selection, draws_graphs).map(Command::Edit)
        };
        if let Some(command) = edit {
            self.dispatch(command);
        }
        if opens {
            tools.set_picker_detail(true);
            self.show_picker();
        } else {
            tools.invoke_close_picker();
        }
    }

    /// A Shows or Draw as choice on the selected Tile. The canvas follows when the edit lands.
    fn picker_option(&self, shows: Option<i32>, draw: Option<i32>) {
        let Some(tile) = self.selected_tile() else {
            return;
        };
        let Some(mut selection) = tile_catalog::classify(&tile) else {
            return;
        };
        let summaries = self.handle.integrations().summaries();
        let items = items(&summaries);
        let Some(item) = items.iter().find(|i| i.id == selection.entry) else {
            return;
        };
        let draws_graphs = self.draws_graphs();
        if let Some(index) = shows.and_then(|i| usize::try_from(i).ok()) {
            selection.shows = index;
        }
        if let Some(index) = draw.and_then(|i| usize::try_from(i).ok())
            && let Some(choice) = draws(item, selection.shows, draws_graphs).get(index)
        {
            selection.draw = *choice;
        }
        if let Some(edit) = renderer_edit(&summaries, &tile, &selection, draws_graphs) {
            self.dispatch(Command::Edit(edit));
        }
        // A label that was the old value's name follows the new one.
        if shows.is_some()
            && let Some(entry) = tile_catalog::entry(&selection.entry)
        {
            let named = |field: &str| {
                selection.target().and_then(|t| {
                    preset_for(
                        &summaries,
                        &Target {
                            field: field.into(),
                            ..t
                        },
                    )
                    .map(|(_, p)| label_of(&p.name))
                })
            };
            let was = tile_catalog::classify(&tile)
                .and_then(|s| entry.shows.get(s.shows))
                .and_then(|s| named(s.field));
            let now = entry
                .shows
                .get(selection.shows)
                .and_then(|s| named(s.field));
            if let (Some(was), Some(now)) = (was, now)
                && tile.label == was
                && was != now
            {
                self.dispatch(Command::Edit(Edit::Label {
                    tile: tile.id.clone(),
                    label: now,
                }));
            }
        }
    }
}

/// Copies a page's option names into a model the window keeps.
fn keep(
    model: &Rc<VecModel<SharedString>>,
    names: &ModelRc<SharedString>,
) -> ModelRc<SharedString> {
    use slint::Model;
    sync(model, names.iter().collect());
    ModelRc::from(model.clone())
}

/// A Preset's name as a new Tile's label: the first 16 characters.
fn label_of(name: &str) -> String {
    name.trim()
        .chars()
        .take(16)
        .collect::<String>()
        .trim()
        .into()
}

#[cfg(test)]
#[path = "../../screens_tests/editor_picker_catalog.rs"]
mod tests;
