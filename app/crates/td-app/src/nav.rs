//! Where the window is: one of the four tabs, a sub-page inside it, and the trail back.
//!
//! The window calls `navigate(tab, sub)` and `go-back()`; [`Trail`] decides where that lands
//! and what the back arrow says. It knows nothing about Slint, so the rules are tested here:
//!
//! - A tab click (`navigate(tab, "")`) clears the trail.
//! - Opening a sub-page pushes the current place, also from another tab, so back returns to
//!   where you came from: a Device page opened from Devices says "← Devices", from Settings
//!   "← Settings"; Licences says "← About".
//! - `navigate(layout, "edit:<id>")` is Edit Layout: it goes to the Layout tab but keeps the
//!   trail, so Layout says "← Devices" or "← <Device>".

/// The four tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Devices,
    Layout,
    Plugins,
    Settings,
}

impl Tab {
    /// The tab's name, as its button and a back arrow show it.
    pub fn name(self) -> &'static str {
        match self {
            Tab::Devices => "Devices",
            Tab::Layout => "Layout",
            Tab::Plugins => "Plugins",
            Tab::Settings => "Settings",
        }
    }
}

/// A place in the window: a tab and a sub-page, "" for the tab itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub tab: Tab,
    pub sub: String,
}

impl Place {
    pub fn new(tab: Tab, sub: &str) -> Self {
        Self {
            tab,
            sub: sub.to_owned(),
        }
    }

    pub fn sub(&self) -> Sub<'_> {
        Sub::parse(&self.sub)
    }
}

/// A sub-page, parsed from the window's `sub` string.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub<'a> {
    /// The tab itself.
    Root,
    /// A Device page, by Device id.
    Device(&'a str),
    /// A plugin's page, by the window's plugin id (`pc`, `cliproxy`, `brandfetch`...).
    Plugin(&'a str),
    /// An Icon pack's page, by pack id.
    Pack(&'a str),
    About,
    Licences,
    /// A sub-page this build doesn't know; it shows the tab.
    Other(&'a str),
}

impl<'a> Sub<'a> {
    pub fn parse(sub: &'a str) -> Self {
        if sub.is_empty() {
            return Sub::Root;
        }
        if let Some(id) = sub.strip_prefix("device:") {
            return Sub::Device(id);
        }
        if let Some(id) = sub.strip_prefix("plugin:") {
            return Sub::Plugin(id);
        }
        if let Some(id) = sub.strip_prefix("pack:") {
            return Sub::Pack(id);
        }
        match sub {
            "about" => Sub::About,
            "licences" => Sub::Licences,
            _ => Sub::Other(sub),
        }
    }
}

/// The plugin ids the window uses, and the Integration ids the Companion knows them by.
const PLUGINS: [(&str, &str, &str); 7] = [
    ("pc", "this_pc", "PC"),
    ("media", "media", "Media"),
    ("volume", "volume", "Volume"),
    ("spotify", "spotify", "Spotify"),
    ("cliproxy", "cliproxyapi", "CLIProxyAPI"),
    ("custom", "custom", "Custom"),
    ("brandfetch", "brandfetch", "Brandfetch"),
];

/// The Companion's Integration id for a window plugin id. Unknown ids pass through, so a new
/// Integration opens by its own id.
pub fn integration_id(plugin: &str) -> &str {
    PLUGINS
        .iter()
        .find(|(window, _, _)| *window == plugin)
        .map_or(plugin, |(_, companion, _)| companion)
}

/// The window's plugin id for a Companion Integration id; the reverse of [`integration_id`].
pub fn plugin_id(integration: &str) -> &str {
    PLUGINS
        .iter()
        .find(|(_, companion, _)| *companion == integration)
        .map_or(integration, |(window, _, _)| window)
}

/// What a move did, for the caller to load or close the screens it touches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    pub from: Place,
    pub to: Place,
    /// Edit Layout's Device id, when the move was Edit Layout with one.
    pub edit: Option<String>,
}

/// The current place and the places back to the last tab click.
#[derive(Clone, Debug, Default)]
pub struct Trail {
    here: Place,
    back: Vec<Place>,
}

impl Trail {
    /// Starts at a place with nothing behind it.
    #[cfg(any(test, feature = "mock"))]
    pub fn at(here: Place) -> Self {
        Self {
            here,
            back: Vec::new(),
        }
    }

    pub fn here(&self) -> &Place {
        &self.here
    }

    /// How many places back leads through.
    #[cfg(test)]
    pub fn depth(&self) -> usize {
        self.back.len()
    }

    /// Goes to `sub` in `tab`; see the module notes. Returns `None` when nothing changes.
    pub fn navigate(&mut self, tab: Tab, sub: &str) -> Option<Moved> {
        let from = self.here.clone();
        let edit = if sub == "edit" {
            Some(None)
        } else {
            sub.strip_prefix("edit:").map(|id| Some(id.to_owned()))
        };
        if let Some(device) = edit {
            // Edit Layout is a link: back returns to the page it was clicked on.
            if self.here != Place::new(tab, "") {
                self.back.push(from.clone());
            }
            self.here = Place::new(tab, "");
            return Some(Moved {
                from,
                to: self.here.clone(),
                edit: device,
            });
        }
        let to = Place::new(tab, sub);
        if sub.is_empty() {
            self.back.clear();
        } else if to != self.here {
            self.back.push(from.clone());
        }
        if to == from {
            return None;
        }
        self.here = to;
        Some(Moved {
            from,
            to: self.here.clone(),
            edit: None,
        })
    }

    /// Returns to the place before this one. Returns `None` at a tab with nothing behind it.
    pub fn go_back(&mut self) -> Option<Moved> {
        let to = self.back.pop()?;
        let from = std::mem::replace(&mut self.here, to);
        Some(Moved {
            from,
            to: self.here.clone(),
            edit: None,
        })
    }

    /// Leaves every place `gone` matches, such as a removed Device's page: they drop out of the
    /// trail, and if the current place is one of them the window goes back to the nearest place
    /// left, or to its tab.
    pub fn leave(&mut self, gone: impl Fn(&Place) -> bool) -> Option<Moved> {
        self.back.retain(|place| !gone(place));
        if !gone(&self.here) {
            return None;
        }
        let to = self
            .back
            .pop()
            .unwrap_or_else(|| Place::new(self.here.tab, ""));
        let from = std::mem::replace(&mut self.here, to);
        Some(Moved {
            from,
            to: self.here.clone(),
            edit: None,
        })
    }

    /// The back arrow's words: "" with nothing behind, else the name of the place back leads
    /// to. `name` names a Device or Icon pack by id; it falls back to "Device" or "Icon pack".
    pub fn back_label(&self, name: impl Fn(&Sub<'_>) -> Option<String>) -> String {
        let Some(place) = self.back.last() else {
            return String::new();
        };
        label(place, name)
    }
}

/// A place's name, as a back arrow shows it.
pub fn label(place: &Place, name: impl Fn(&Sub<'_>) -> Option<String>) -> String {
    let sub = place.sub();
    if let Some(named) = name(&sub).filter(|n| !n.trim().is_empty()) {
        return named;
    }
    match sub {
        Sub::Root | Sub::Other(_) => place.tab.name().to_owned(),
        Sub::Device(_) => "Device".to_owned(),
        Sub::Plugin(id) => PLUGINS
            .iter()
            .find(|(window, _, _)| *window == id)
            .map_or_else(|| "Plugins".to_owned(), |(_, _, n)| (*n).to_owned()),
        Sub::Pack(_) => "Icon pack".to_owned(),
        Sub::About => "About".to_owned(),
        Sub::Licences => "Licences".to_owned(),
    }
}

/// Reads a `--page` name for mock screenshots and tests: a tab (`devices`, `layout`, `plugins`,
/// `settings`), a sub-page (`device:<id>`, `plugin:<id>`, `pack:<id>`, `about`, `licences`),
/// or a 1.x-era name (`home`, `setup`, `integrations`, `integration:<id>`, `icon-packs`,
/// `brandfetch`). Returns the trail that leads there, so the back arrow is right.
#[cfg(any(test, feature = "mock"))]
pub fn page_trail(page: &str) -> Option<Trail> {
    let root = |tab| Trail::at(Place::new(tab, ""));
    let mut trail = match page {
        "devices" | "home" | "setup" => return Some(root(Tab::Devices)),
        "layout" => return Some(root(Tab::Layout)),
        "plugins" | "integrations" => return Some(root(Tab::Plugins)),
        "settings" => return Some(root(Tab::Settings)),
        _ => root(Tab::Settings),
    };
    match page {
        "about" => {
            trail.navigate(Tab::Settings, "about");
        }
        "licences" => {
            trail.navigate(Tab::Settings, "about");
            trail.navigate(Tab::Settings, "licences");
        }
        // Icon packs list on the Plugins tab itself.
        "icon-packs" | "integration:icon-packs" | "plugin:icon-packs" => {
            trail = root(Tab::Plugins);
        }
        "brandfetch" => {
            trail = root(Tab::Plugins);
            trail.navigate(Tab::Plugins, "plugin:brandfetch");
        }
        _ => {
            if page.starts_with("device:") {
                trail = root(Tab::Devices);
                trail.navigate(Tab::Devices, page);
            } else if let Some(id) = page
                .strip_prefix("plugin:")
                .or_else(|| page.strip_prefix("integration:"))
            {
                trail = root(Tab::Plugins);
                let id = plugin_id(id).to_owned();
                trail.navigate(Tab::Plugins, &format!("plugin:{id}"));
            } else if page.starts_with("pack:") {
                trail = root(Tab::Plugins);
                trail.navigate(Tab::Plugins, page);
            } else {
                return None;
            }
        }
    }
    Some(trail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &Sub<'_>) -> Option<String> {
        None
    }

    fn desk(sub: &Sub<'_>) -> Option<String> {
        matches!(sub, Sub::Device("d1")).then(|| "Desk".to_owned())
    }

    #[test]
    fn a_tab_click_clears_the_trail() {
        let mut trail = Trail::default();
        trail.navigate(Tab::Settings, "");
        trail.navigate(Tab::Settings, "about");
        trail.navigate(Tab::Settings, "licences");
        assert_eq!(trail.depth(), 2);
        let moved = trail.navigate(Tab::Plugins, "").unwrap();
        assert_eq!(moved.from, Place::new(Tab::Settings, "licences"));
        assert_eq!(trail.here(), &Place::new(Tab::Plugins, ""));
        assert_eq!(trail.depth(), 0);
        assert_eq!(trail.back_label(none), "");
        assert!(trail.go_back().is_none());
    }

    #[test]
    fn clicking_the_open_tab_returns_to_its_root() {
        let mut trail = Trail::at(Place::new(Tab::Settings, ""));
        trail.navigate(Tab::Settings, "device:d1");
        let moved = trail.navigate(Tab::Settings, "").unwrap();
        assert_eq!(moved.to, Place::new(Tab::Settings, ""));
        assert_eq!(trail.depth(), 0);
        assert!(trail.navigate(Tab::Settings, "").is_none());
    }

    #[test]
    fn a_device_page_goes_back_where_it_came_from() {
        let mut trail = Trail::default();
        trail.navigate(Tab::Devices, "device:d1");
        assert_eq!(trail.here().tab, Tab::Devices, "the Devices tab stays lit");
        assert_eq!(trail.back_label(none), "Devices");

        let mut trail = Trail::at(Place::new(Tab::Settings, ""));
        trail.navigate(Tab::Settings, "device:d1");
        assert_eq!(trail.back_label(none), "Settings");
        let moved = trail.go_back().unwrap();
        assert_eq!(moved.to, Place::new(Tab::Settings, ""));
        assert_eq!(trail.back_label(none), "");
    }

    #[test]
    fn licences_says_about_then_settings() {
        let mut trail = Trail::at(Place::new(Tab::Settings, ""));
        trail.navigate(Tab::Settings, "about");
        assert_eq!(trail.back_label(none), "Settings");
        trail.navigate(Tab::Settings, "licences");
        assert_eq!(trail.back_label(none), "About");
        trail.go_back();
        assert_eq!(trail.here().sub(), Sub::About);
        assert_eq!(trail.back_label(none), "Settings");
    }

    #[test]
    fn edit_layout_keeps_the_trail() {
        let mut trail = Trail::default();
        trail.navigate(Tab::Devices, "device:d1");
        let moved = trail.navigate(Tab::Layout, "edit:d1").unwrap();
        assert_eq!(moved.edit.as_deref(), Some("d1"));
        assert_eq!(trail.here(), &Place::new(Tab::Layout, ""));
        assert_eq!(trail.back_label(desk), "Desk");
        assert_eq!(trail.back_label(none), "Device");
        trail.go_back();
        assert_eq!(trail.here(), &Place::new(Tab::Devices, "device:d1"));
        assert_eq!(trail.back_label(none), "Devices");

        // From a Device card on Devices, back says Devices.
        let mut trail = Trail::default();
        let moved = trail.navigate(Tab::Layout, "edit").unwrap();
        assert_eq!(moved.edit, None);
        assert_eq!(trail.back_label(none), "Devices");
    }

    #[test]
    fn a_link_to_another_tab_comes_back() {
        let mut trail = Trail::at(Place::new(Tab::Layout, ""));
        trail.navigate(Tab::Plugins, "plugin:brandfetch");
        assert_eq!(trail.here().tab, Tab::Plugins);
        assert_eq!(trail.back_label(none), "Layout");
        trail.go_back();
        assert_eq!(trail.here(), &Place::new(Tab::Layout, ""));
    }

    #[test]
    fn opening_the_same_page_twice_adds_nothing() {
        let mut trail = Trail::default();
        trail.navigate(Tab::Plugins, "");
        trail.navigate(Tab::Plugins, "plugin:pc");
        assert!(trail.navigate(Tab::Plugins, "plugin:pc").is_none());
        assert_eq!(trail.depth(), 1);
        assert_eq!(trail.back_label(none), "Plugins");
    }

    #[test]
    fn a_removed_device_leaves_the_trail() {
        let mut trail = Trail::default();
        trail.navigate(Tab::Devices, "device:d1");
        trail.navigate(Tab::Layout, "edit:d1");
        assert!(
            trail.leave(|p| p.sub() == Sub::Device("d1")).is_none(),
            "Layout itself stays"
        );
        assert_eq!(trail.back_label(none), "Devices");

        let mut trail = Trail::at(Place::new(Tab::Settings, ""));
        trail.navigate(Tab::Settings, "device:d1");
        let moved = trail.leave(|p| p.sub() == Sub::Device("d1")).unwrap();
        assert_eq!(moved.to, Place::new(Tab::Settings, ""));

        let mut trail = Trail::at(Place::new(Tab::Devices, "device:d1"));
        let moved = trail.leave(|p| p.sub() == Sub::Device("d1")).unwrap();
        assert_eq!(
            moved.to,
            Place::new(Tab::Devices, ""),
            "nothing behind: the tab"
        );
    }

    #[test]
    fn labels_name_plugins_and_fall_back() {
        let place = |tab, sub: &str| Place::new(tab, sub);
        assert_eq!(label(&place(Tab::Plugins, "plugin:pc"), none), "PC");
        assert_eq!(
            label(&place(Tab::Plugins, "plugin:cliproxy"), none),
            "CLIProxyAPI"
        );
        assert_eq!(label(&place(Tab::Plugins, "plugin:new"), none), "Plugins");
        assert_eq!(
            label(&place(Tab::Plugins, "pack:tabler"), none),
            "Icon pack"
        );
        assert_eq!(label(&place(Tab::Devices, "device:d1"), desk), "Desk");
        assert_eq!(label(&place(Tab::Settings, "wat"), none), "Settings");
        let blank = |_: &Sub<'_>| Some("  ".to_owned());
        assert_eq!(label(&place(Tab::Devices, "device:d1"), blank), "Device");
    }

    #[test]
    fn subs_parse() {
        assert_eq!(Sub::parse(""), Sub::Root);
        assert_eq!(Sub::parse("device:mock0001"), Sub::Device("mock0001"));
        assert_eq!(Sub::parse("plugin:pc"), Sub::Plugin("pc"));
        assert_eq!(Sub::parse("pack:mdi"), Sub::Pack("mdi"));
        assert_eq!(Sub::parse("about"), Sub::About);
        assert_eq!(Sub::parse("licences"), Sub::Licences);
        assert_eq!(Sub::parse("nope"), Sub::Other("nope"));
    }

    #[test]
    fn plugin_ids_map_both_ways() {
        assert_eq!(integration_id("pc"), "this_pc");
        assert_eq!(integration_id("cliproxy"), "cliproxyapi");
        assert_eq!(integration_id("media"), "media");
        assert_eq!(integration_id("future"), "future");
        assert_eq!(plugin_id("this_pc"), "pc");
        assert_eq!(plugin_id("cliproxyapi"), "cliproxy");
        assert_eq!(plugin_id("brandfetch"), "brandfetch");
    }

    #[test]
    fn page_names_old_and_new() {
        let at = |page: &str| page_trail(page).map(|t| (t.here().clone(), t.depth()));
        assert_eq!(at("home"), Some((Place::new(Tab::Devices, ""), 0)));
        assert_eq!(at("setup"), Some((Place::new(Tab::Devices, ""), 0)));
        assert_eq!(at("devices"), Some((Place::new(Tab::Devices, ""), 0)));
        assert_eq!(at("integrations"), Some((Place::new(Tab::Plugins, ""), 0)));
        assert_eq!(at("plugins"), Some((Place::new(Tab::Plugins, ""), 0)));
        assert_eq!(at("about"), Some((Place::new(Tab::Settings, "about"), 1)));
        assert_eq!(
            at("licences"),
            Some((Place::new(Tab::Settings, "licences"), 2))
        );
        assert_eq!(
            at("integration:this_pc"),
            Some((Place::new(Tab::Plugins, "plugin:pc"), 1))
        );
        assert_eq!(
            at("plugin:cliproxy"),
            Some((Place::new(Tab::Plugins, "plugin:cliproxy"), 1))
        );
        assert_eq!(
            at("brandfetch"),
            Some((Place::new(Tab::Plugins, "plugin:brandfetch"), 1))
        );
        assert_eq!(
            at("pack:mdi"),
            Some((Place::new(Tab::Plugins, "pack:mdi"), 1))
        );
        assert_eq!(
            at("device:mock0001"),
            Some((Place::new(Tab::Devices, "device:mock0001"), 1))
        );
        assert_eq!(at("icon-packs"), Some((Place::new(Tab::Plugins, ""), 0)));
        assert_eq!(
            at("integration:icon-packs"),
            Some((Place::new(Tab::Plugins, ""), 0))
        );
        assert!(at("nowhere").is_none());
    }
}
