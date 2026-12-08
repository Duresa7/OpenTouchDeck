//! The Tile action picker's catalog: the names people see, mapped onto the actions and source
//! fields a Layout stores.
//!
//! The merge is presentation only. "Memory use" with Shows: Used is the stored
//! `this_pc`/`ram_used_bytes` widget, exactly as before, so old Layouts need no migration and the
//! Device payload never changes. [`classify`] reads a stored Tile into a [`Selection`] and
//! [`Selection::target`] turns it back into the field and renderer to store.
use crate::layout::{Action, Tile, TileRender};

/// How a value is drawn on its Tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Draw {
    Number,
    Graph,
    Bar,
    /// A `meter` Tile, in its Preset's style.
    Meter,
}

impl Draw {
    pub fn name(self) -> &'static str {
        match self {
            Self::Number => "Number",
            Self::Graph => "Graph",
            Self::Bar => "Bar",
            Self::Meter => "Meter",
        }
    }
    /// The renderer a Tile stores for this choice. A Number is a plain Tile.
    pub fn render(self) -> Option<TileRender> {
        match self {
            Self::Number => None,
            Self::Graph => Some(TileRender::Graph),
            Self::Bar => Some(TileRender::Bar),
            Self::Meter => Some(TileRender::Meter),
        }
    }
}

/// One choice of the "Shows" control: its name, the stored source field, and the name the
/// picker used for it before the merge (search still finds it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shows {
    pub name: &'static str,
    pub field: &'static str,
    pub old: &'static str,
    /// The Draw as choices for this value; empty when it is text.
    pub draw: &'static [Draw],
}

/// One row of the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// Stable id: a basic action kind ("key", "consumer", ...) or `<source>:<entry>`.
    pub id: &'static str,
    pub name: &'static str,
    /// The rail it sits under: "basics" or an integration id.
    pub source: &'static str,
    /// Names this action had before; shown beside the name when a search matches one.
    pub old: &'static [&'static str],
    /// More words search matches. A match shows the first old name, if any.
    pub keywords: &'static [&'static str],
    /// The values it can show. One entry means no Shows control.
    pub shows: &'static [Shows],
    /// The ⓘ on the action's page, or empty.
    pub info: &'static str,
}

impl Entry {
    /// True when picking it opens its page: a Shows or Draw as choice, or fields to fill.
    pub fn has_options(&self) -> bool {
        self.shows.len() > 1
            || self.shows.iter().any(|s| s.draw.len() > 1)
            || matches!(
                self.id,
                "key"
                    | "consumer"
                    | "mod"
                    | "page"
                    | "launch"
                    | "open"
                    | "command"
                    | "volume:slider"
            )
    }
}

const NUM_GRAPH: &[Draw] = &[Draw::Number, Draw::Graph];
/// A usage limit. The meter comes first: it is what placing the Preset makes. Not a bar: a
/// limit's stream is a percent from 0 to 100, and a bar takes a fraction from 0 to 1.
const LIMIT: &[Draw] = &[Draw::Meter, Draw::Number, Draw::Graph];
/// CPU and memory use as a percent. The meter comes first: it is what placing the Preset makes.
const PC_PCT: &[Draw] = &[Draw::Meter, Draw::Number, Draw::Graph];
const TEXT: &[Draw] = &[];

const fn one(field: &'static str, old: &'static str, draw: &'static [Draw]) -> [Shows; 1] {
    [Shows {
        name: "",
        field,
        old,
        draw,
    }]
}

/// Every built-in entry, in rail order. Custom adds one entry per source at run time.
pub const ENTRIES: &[Entry] = &[
    Entry {
        id: "key",
        name: "Press a key",
        source: "basics",
        old: &["Key"],
        keywords: &["shortcut", "hotkey", "keyboard"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "consumer",
        name: "Press a media key",
        source: "basics",
        old: &["Media key"],
        keywords: &["play", "pause", "skip", "mute"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "mod",
        name: "Sticky modifier",
        source: "basics",
        old: &["Modifier", "Hold a modifier"],
        keywords: &["hold", "ctrl", "shift", "alt", "win", "sticky keys"],
        shows: &[],
        info: "Tap once for the next key. Double-tap to lock it.",
    },
    Entry {
        id: "launch",
        name: "Open an app",
        source: "basics",
        old: &["Launch program"],
        keywords: &["launch", "start", "program"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "open",
        name: "Open a website or file",
        source: "basics",
        old: &["Open URL or file"],
        keywords: &["url", "link", "folder", "document"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "page",
        name: "Go to a Page",
        source: "basics",
        old: &["Go to Page"],
        keywords: &["jump"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "command",
        name: "Run a command",
        source: "basics",
        old: &["Run command"],
        keywords: &["script", "shell"],
        shows: &[],
        info: "A command runs only after you approve it on this PC.",
    },
    Entry {
        id: "gif",
        name: "Show a GIF",
        source: "basics",
        old: &["GIF Tile"],
        keywords: &["animated", "animation"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "none",
        name: "Label or icon only",
        source: "basics",
        old: &["No action"],
        keywords: &["do nothing", "nothing"],
        shows: &[],
        info: "",
    },
    Entry {
        id: "media:now-playing",
        name: "Now playing",
        source: "media",
        old: &[],
        keywords: &["title", "artist", "cover", "song"],
        shows: &one("title", "Now playing", TEXT),
        info: "",
    },
    Entry {
        id: "volume:slider",
        name: "Volume slider",
        source: "volume",
        old: &["Volume bar"],
        keywords: &["volume"],
        shows: &one("level", "Volume bar", TEXT),
        info: "",
    },
    Entry {
        id: "spotify:now-playing",
        name: "Now playing",
        source: "spotify",
        old: &[],
        keywords: &["spotify", "title", "artist", "cover", "song"],
        shows: &one("title", "Now playing", TEXT),
        info: "",
    },
    Entry {
        id: "spotify:up-next",
        name: "Up next",
        source: "spotify",
        old: &[],
        keywords: &["spotify", "queue", "next", "track"],
        shows: &one("up_next", "Up next", TEXT),
        info: "",
    },
    Entry {
        id: "this_pc:cpu",
        name: "CPU use",
        source: "this_pc",
        old: &["CPU usage"],
        keywords: &["processor"],
        shows: &one("cpu_pct", "CPU usage", PC_PCT),
        info: "",
    },
    Entry {
        id: "this_pc:memory",
        name: "Memory use",
        source: "this_pc",
        old: &["RAM usage", "RAM used", "RAM total"],
        keywords: &["ram"],
        shows: &[
            Shows {
                name: "Percent",
                field: "ram_pct",
                old: "RAM usage",
                draw: PC_PCT,
            },
            Shows {
                name: "Used",
                field: "ram_used_bytes",
                old: "RAM used",
                draw: NUM_GRAPH,
            },
            Shows {
                name: "Total",
                field: "ram_total_bytes",
                old: "RAM total",
                draw: NUM_GRAPH,
            },
        ],
        info: "",
    },
    Entry {
        id: "this_pc:gpu",
        name: "GPU use",
        source: "this_pc",
        old: &["GPU usage"],
        keywords: &["graphics"],
        shows: &one("gpu_pct", "GPU usage", NUM_GRAPH),
        info: "",
    },
    Entry {
        id: "this_pc:disk",
        name: "Disk activity",
        source: "this_pc",
        old: &["Disk read", "Disk write"],
        keywords: &["drive"],
        shows: &[
            Shows {
                name: "Busy",
                field: "disk_active_pct",
                old: "Disk activity",
                draw: NUM_GRAPH,
            },
            Shows {
                name: "Read",
                field: "disk_read_bytes_s",
                old: "Disk read",
                draw: NUM_GRAPH,
            },
            Shows {
                name: "Write",
                field: "disk_write_bytes_s",
                old: "Disk write",
                draw: NUM_GRAPH,
            },
        ],
        info: "",
    },
    Entry {
        id: "this_pc:download",
        name: "Download speed",
        source: "this_pc",
        old: &["Network receive"],
        keywords: &["network"],
        shows: &one("network_receive_bytes_s", "Network receive", NUM_GRAPH),
        info: "",
    },
    Entry {
        id: "this_pc:upload",
        name: "Upload speed",
        source: "this_pc",
        old: &["Network send"],
        keywords: &["network"],
        shows: &one("network_send_bytes_s", "Network send", NUM_GRAPH),
        info: "",
    },
    Entry {
        id: "cliproxyapi:limit5",
        name: "5-hour limit",
        source: "cliproxyapi",
        old: &["5-hour used", "5-hour reset in"],
        keywords: &["usage"],
        shows: &[
            Shows {
                name: "Used",
                field: "five_hour_pct",
                old: "5-hour used",
                draw: LIMIT,
            },
            Shows {
                name: "Resets in",
                field: "five_hour_reset",
                old: "5-hour reset in",
                draw: TEXT,
            },
        ],
        info: "",
    },
    Entry {
        id: "cliproxyapi:limit7",
        name: "7-day limit",
        source: "cliproxyapi",
        old: &["7-day used", "7-day reset in"],
        keywords: &["usage", "weekly"],
        shows: &[
            Shows {
                name: "Used",
                field: "seven_day_pct",
                old: "7-day used",
                draw: LIMIT,
            },
            Shows {
                name: "Resets in",
                field: "seven_day_reset",
                old: "7-day reset in",
                draw: TEXT,
            },
        ],
        info: "",
    },
    Entry {
        id: "cliproxyapi:status",
        name: "Account status",
        source: "cliproxyapi",
        old: &["Plan"],
        keywords: &["account"],
        shows: &[
            Shows {
                name: "Status",
                field: "status",
                old: "Account status",
                draw: TEXT,
            },
            Shows {
                name: "Plan",
                field: "plan",
                old: "Plan",
                draw: TEXT,
            },
        ],
        info: "",
    },
    Entry {
        id: "cliproxyapi:requests",
        name: "Requests",
        source: "cliproxyapi",
        old: &["Requests OK", "Requests failed", "Requests 10 min"],
        keywords: &["calls"],
        shows: &[
            Shows {
                name: "All",
                field: "recent_10m",
                old: "Requests 10 min",
                draw: NUM_GRAPH,
            },
            Shows {
                name: "OK",
                field: "success",
                old: "Requests OK",
                draw: NUM_GRAPH,
            },
            Shows {
                name: "Failed",
                field: "failed",
                old: "Requests failed",
                draw: NUM_GRAPH,
            },
        ],
        info: "",
    },
];

/// The rail's built-in sources, in order, with their short names.
pub const SOURCES: &[(&str, &str)] = &[
    ("basics", "Basics"),
    ("media", "Media"),
    ("volume", "Volume"),
    ("spotify", "Spotify"),
    ("this_pc", "PC"),
    ("cliproxyapi", "CLIProxyAPI"),
    ("custom", "Custom"),
];

pub fn entry(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// What a stored Tile is in picker terms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    /// The entry id; a Custom source is `custom:<field>`.
    pub entry: String,
    /// Index into the entry's Shows; 0 when it has none.
    pub shows: usize,
    pub draw: Draw,
}

/// The source field and renderer to store for a selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub source: String,
    pub field: String,
    pub draw: Draw,
}

impl Selection {
    /// The stored widget field for an integration entry; `None` for a basic action.
    pub fn target(&self) -> Option<Target> {
        if let Some(field) = self.entry.strip_prefix("custom:") {
            return Some(Target {
                source: "custom".into(),
                field: field.into(),
                draw: self.draw,
            });
        }
        let entry = entry(&self.entry)?;
        let shows = entry.shows.get(self.shows)?;
        Some(Target {
            source: entry.source.into(),
            field: shows.field.into(),
            draw: if shows.draw.contains(&self.draw) {
                self.draw
            } else {
                shows.draw.first().copied().unwrap_or(Draw::Number)
            },
        })
    }
}

/// Reads a stored Tile as a picker selection. `None` for a widget the catalog doesn't know.
pub fn classify(tile: &Tile) -> Option<Selection> {
    let basic = |id: &str| {
        Some(Selection {
            entry: id.into(),
            shows: 0,
            draw: Draw::Number,
        })
    };
    match &tile.action {
        Action::Key { .. } => basic("key"),
        Action::Consumer { .. } => basic("consumer"),
        Action::Mod { .. } => basic("mod"),
        Action::Page { .. } => basic("page"),
        Action::Launch { .. } => basic("launch"),
        Action::Open { .. } => basic("open"),
        Action::Command { .. } => basic("command"),
        Action::None if tile.render == Some(TileRender::Gif) => basic("gif"),
        Action::None => basic("none"),
        Action::Widget { source, field, .. } => {
            let draw = match tile.render {
                Some(TileRender::Graph) => Draw::Graph,
                Some(TileRender::Bar) => Draw::Bar,
                Some(TileRender::Meter) => Draw::Meter,
                _ => Draw::Number,
            };
            if source == "custom" {
                return Some(Selection {
                    entry: format!("custom:{field}"),
                    shows: 0,
                    draw,
                });
            }
            ENTRIES.iter().filter(|e| e.source == source).find_map(|e| {
                let shows = e.shows.iter().position(|s| s.field == field)?;
                Some(Selection {
                    entry: e.id.into(),
                    shows,
                    draw,
                })
            })
        }
    }
}

/// How a search matched an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Match {
    /// The current name matched, or there is no query.
    Name,
    /// An old name or keyword matched; carries the old name to show beside the row, if any.
    Old(Option<&'static str>),
}

/// Matches a picker search against a name and its old names and keywords. Case doesn't
/// matter; every word of the query must start a word of the same name.
pub fn search(name: &str, old: &[&'static str], keywords: &[&str], query: &str) -> Option<Match> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Some(Match::Name);
    }
    // Each query word starts a word of the text, so "ram" finds "RAM usage", not "program".
    let hit = |text: &str| {
        let text = text.to_lowercase();
        let parts: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).collect();
        words
            .iter()
            .all(|w| parts.iter().any(|p| p.starts_with(w.as_str())))
    };
    if hit(name) {
        return Some(Match::Name);
    }
    if let Some(old) = old.iter().find(|o| hit(o)) {
        return Some(Match::Old(Some(old)));
    }
    keywords
        .iter()
        .any(|k| hit(k))
        .then(|| Match::Old(old.first().copied()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Tile;

    fn widget(source: &str, field: &str, render: Option<TileRender>) -> Tile {
        let mut tile: Tile = serde_json::from_value(serde_json::json!({
            "id": "t", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1, "label": "x", "icon": null,
            "action": {"type": "widget", "source": source, "field": field, "account": ""}
        }))
        .unwrap();
        tile.render = render;
        tile
    }

    #[test]
    fn every_stored_field_maps_to_one_entry_and_back() {
        for entry in ENTRIES.iter().filter(|e| e.source != "basics") {
            for (index, shows) in entry.shows.iter().enumerate() {
                let draws: Vec<Draw> = if shows.draw.is_empty() {
                    vec![Draw::Number]
                } else {
                    shows.draw.to_vec()
                };
                for draw in draws {
                    let tile = widget(entry.source, shows.field, draw.render());
                    let selection = classify(&tile).expect(shows.field);
                    assert_eq!(selection.entry, entry.id);
                    assert_eq!(selection.shows, index);
                    let target = selection.target().unwrap();
                    assert_eq!(
                        (target.source.as_str(), target.field.as_str()),
                        (entry.source, shows.field)
                    );
                    assert_eq!(target.draw.render(), tile.render, "{}", shows.field);
                }
            }
        }
    }

    #[test]
    fn merged_entries_use_the_agreed_shows_names() {
        let names = |id| {
            entry(id)
                .unwrap()
                .shows
                .iter()
                .map(|s| s.name)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("this_pc:memory"), ["Percent", "Used", "Total"]);
        assert_eq!(names("this_pc:disk"), ["Busy", "Read", "Write"]);
        assert_eq!(names("cliproxyapi:requests"), ["All", "OK", "Failed"]);
        assert_eq!(names("cliproxyapi:status"), ["Status", "Plan"]);
        let ram_used = classify(&widget("this_pc", "ram_used_bytes", None)).unwrap();
        assert_eq!(
            (ram_used.entry.as_str(), ram_used.shows),
            ("this_pc:memory", 1)
        );
    }

    #[test]
    fn search_finds_old_names_and_keywords() {
        let find = |query: &str| {
            ENTRIES
                .iter()
                .filter_map(|e| search(e.name, e.old, e.keywords, query).map(|m| (e.name, m)))
                .collect::<Vec<_>>()
        };
        assert_eq!(find("ram"), [("Memory use", Match::Old(Some("RAM usage")))]);
        assert_eq!(
            find("disk write"),
            [("Disk activity", Match::Old(Some("Disk write")))]
        );
        assert_eq!(
            find("launch"),
            [("Open an app", Match::Old(Some("Launch program")))]
        );
        assert_eq!(
            find("requests failed"),
            [("Requests", Match::Old(Some("Requests failed")))]
        );
        assert_eq!(
            find("no action"),
            [("Label or icon only", Match::Old(Some("No action")))]
        );
        assert_eq!(find("modifier"), [("Sticky modifier", Match::Name)]);
        assert_eq!(
            find("hold"),
            [("Sticky modifier", Match::Old(Some("Hold a modifier")))]
        );
        assert_eq!(
            find("CTRL"),
            [("Sticky modifier", Match::Old(Some("Modifier")))]
        );
        assert_eq!(find("cpu"), [("CPU use", Match::Name)]);
        assert!(find("zzz").is_empty());
        assert_eq!(find("").len(), ENTRIES.len());
    }

    #[test]
    fn limits_and_pc_percents_offer_the_meter_first() {
        let draws = |id, shows: usize| entry(id).unwrap().shows[shows].draw;
        for limit in ["cliproxyapi:limit5", "cliproxyapi:limit7"] {
            assert_eq!(draws(limit, 0), [Draw::Meter, Draw::Number, Draw::Graph]);
            assert!(draws(limit, 1).is_empty());
        }
        assert_eq!(
            draws("this_pc:cpu", 0),
            [Draw::Meter, Draw::Number, Draw::Graph]
        );
        assert_eq!(
            draws("this_pc:memory", 0),
            [Draw::Meter, Draw::Number, Draw::Graph]
        );
        for (id, shows) in [
            ("this_pc:memory", 1),
            ("this_pc:memory", 2),
            ("this_pc:gpu", 0),
            ("this_pc:disk", 0),
            ("this_pc:download", 0),
            ("cliproxyapi:requests", 0),
        ] {
            assert_eq!(draws(id, shows), [Draw::Number, Draw::Graph], "{id}");
        }
        assert_eq!(Draw::Meter.name(), "Meter");
        assert_eq!(Draw::Meter.render(), Some(TileRender::Meter));
        let meter = classify(&widget(
            "cliproxyapi",
            "seven_day_pct",
            Some(TileRender::Meter),
        ))
        .unwrap();
        assert_eq!(
            (meter.entry.as_str(), meter.shows, meter.draw),
            ("cliproxyapi:limit7", 0, Draw::Meter)
        );
        // A meter where the value offers none reads as the value's first draw on the way back.
        let gpu = classify(&widget("this_pc", "gpu_pct", Some(TileRender::Meter))).unwrap();
        assert_eq!(gpu.target().unwrap().draw, Draw::Number);
    }

    #[test]
    fn basic_actions_classify_by_kind() {
        let mut tile = widget("x", "y", None);
        tile.action = Action::None;
        assert_eq!(classify(&tile).unwrap().entry, "none");
        tile.render = Some(TileRender::Gif);
        assert_eq!(classify(&tile).unwrap().entry, "gif");
        assert!(classify(&widget("this_pc", "unknown", None)).is_none());
        assert_eq!(
            classify(&widget("custom", "temp", Some(TileRender::Graph))),
            Some(Selection {
                entry: "custom:temp".into(),
                shows: 0,
                draw: Draw::Graph
            })
        );
    }
}
