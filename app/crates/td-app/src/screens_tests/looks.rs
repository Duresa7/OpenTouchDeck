//! No layout shift: each look of each spot (`Flavor` in flavor.slint) keeps its face's outer size
//! and leaves everything around it where it was, at 1× and 2.25× text. Each test opens a host
//! screen once, then draws it in every look and measures the face, its neighbours and every
//! element a screen reader can reach.
use super::*;
use crate::{AppWindow, Flavor};
use std::collections::BTreeMap;

const SCALES: [f32; 2] = [1.0, 2.25];

#[derive(Clone, Copy, Debug)]
enum Spot {
    Switches,
    Buttons,
    Send,
    Tabs,
    Empty,
    Cards,
}

impl Spot {
    /// Every look the spot ships, as flavor.slint and docs/design.md list them.
    fn looks(self) -> &'static [&'static str] {
        match self {
            Spot::Switches => &["standard", "square", "detent", "check"],
            Spot::Buttons => &["standard", "sheen", "keycap", "bevel"],
            Spot::Send => &["ring", "sweep", "lights", "ticks", "plane"],
            Spot::Tabs => &["underline", "tray", "rail", "sheet", "capsule"],
            Spot::Empty => &["plain", "halo", "device", "brackets", "quiet"],
            Spot::Cards => &["flat", "sheen", "bay", "layered"],
        }
    }

    fn set(self, ui: &AppWindow, id: &str) {
        let flavor = ui.global::<Flavor>();
        let id = SharedString::from(id);
        match self {
            Spot::Switches => flavor.set_switches(id),
            Spot::Buttons => flavor.set_buttons(id),
            Spot::Send => flavor.set_send(id),
            Spot::Tabs => flavor.set_tabs(id),
            Spot::Empty => flavor.set_empty(id),
            Spot::Cards => flavor.set_cards(id),
        }
    }
}

/// x, y, width and height in the window, in logical pixels.
type Rect = [f32; 4];

fn rect(element: &ElementHandle) -> Rect {
    let at = element.absolute_position();
    let size = element.size();
    [at.x, at.y, size.width, size.height]
}

/// Where everything a look must not move sits: each element a screen reader reaches, keyed by
/// its role, label and place among its namesakes, and each element of the named face types.
#[derive(Debug)]
struct Shot(BTreeMap<String, Rect>);

impl Shot {
    fn take(rig: &Rig, faces: &[&str]) -> Self {
        let mut shot = BTreeMap::new();
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        let mut put = |name: String, element: &ElementHandle| {
            let n = seen.entry(name.clone()).or_default();
            shot.insert(format!("{name} #{n}"), rect(element));
            *n += 1;
        };
        for element in rig
            .app
            .ui
            .root_element()
            .query_descendants()
            .match_predicate(|e| !matches!(e.accessible_role(), None | Some(AccessibleRole::None)))
            .find_all()
        {
            let role = element.accessible_role().unwrap();
            let label = element.accessible_label().unwrap_or_default();
            put(format!("{role:?} {label:?}"), &element);
        }
        for face in faces {
            for element in rig
                .app
                .ui
                .root_element()
                .query_descendants()
                .match_inherits(*face)
                .find_all()
            {
                put(format!("<{face}>"), &element);
            }
        }
        Self(shot)
    }

    fn get(&self, key: &str) -> Rect {
        *self
            .0
            .get(key)
            .unwrap_or_else(|| panic!("no {key} on the screen: {:#?}", self.0.keys()))
    }

    fn has_face(&self, face: &str) -> bool {
        self.0.contains_key(&format!("<{face}> #0"))
    }

    /// What moved, appeared or went between `self` and `other`.
    fn changes(&self, other: &Self) -> Vec<String> {
        let mut changes = Vec::new();
        for (key, was) in &self.0 {
            match other.0.get(key) {
                None => changes.push(format!("{key} went (was {was:?})")),
                Some(now) if was.iter().zip(now).any(|(a, b)| (a - b).abs() > 0.01) => {
                    changes.push(format!("{key}: {was:?} -> {now:?}"));
                }
                Some(_) => {}
            }
        }
        for (key, now) in &other.0 {
            if !self.0.contains_key(key) {
                changes.push(format!("{key} appeared at {now:?}"));
            }
        }
        changes
    }
}

fn text_scale(rig: &Rig, scale: f32) {
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: scale,
            ..Default::default()
        },
    );
    settle(&rig.app);
}

/// Draws the screen in each of `looks` in turn, lets every animation finish, and measures it.
fn shots(
    rig: &Rig,
    spot: Spot,
    looks: &[&'static str],
    faces: &[&str],
) -> Vec<(&'static str, Shot)> {
    let shots = looks
        .iter()
        .map(|id| {
            spot.set(&rig.app.ui, id);
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
            settle(&rig.app);
            (*id, Shot::take(rig, faces))
        })
        .collect();
    // Leave the default, as the app starts.
    spot.set(&rig.app.ui, spot.default_look());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
    settle(&rig.app);
    shots
}

impl Spot {
    fn default_look(self) -> &'static str {
        match self {
            Spot::Switches => "detent",
            Spot::Buttons => "bevel",
            Spot::Send => "lights",
            Spot::Tabs => "tray",
            Spot::Empty => "device",
            Spot::Cards => "sheen",
        }
    }
}

/// Every shot matches the first; on failure, says what moved in which look.
fn assert_still(place: &str, shots: &[(&str, Shot)]) {
    let (first, base) = &shots[0];
    let report: Vec<String> = shots[1..]
        .iter()
        .filter_map(|(id, shot)| {
            let changes = base.changes(shot);
            (!changes.is_empty())
                .then(|| format!("  {first} -> {id}:\n    {}", changes.join("\n    ")))
        })
        .collect();
    assert!(
        report.is_empty(),
        "{place}: a look moved things\n{}",
        report.join("\n")
    );
}

/// Shows every look of `spot` and asserts nothing moved; returns the shots for further checks.
fn check(rig: &Rig, spot: Spot, place: &str, faces: &[&str]) -> Vec<(&'static str, Shot)> {
    let shots = shots(rig, spot, spot.looks(), faces);
    for face in faces {
        assert!(shots[0].1.has_face(face), "{place}: no {face} to measure");
    }
    assert_still(place, &shots);
    shots
}

/// Shows the Companion's Devices on Home, as its follower would with an event loop running, and
/// waits for a Device's card.
fn device_card(rig: &Rig) {
    crate::home::show(&rig.app.ui, &rig.handle().snapshot().devices);
    let shown = |r: &Rig| {
        ElementHandle::find_by_element_type_name(&r.app.ui, "DeviceCard")
            .next()
            .is_some()
    };
    let deadline = Instant::now() + TEST_TIMEOUT;
    while !shown(rig) {
        rig.screens.refresh();
        settle(&rig.app);
        if Instant::now() > deadline {
            let labels: Vec<_> = rig
                .app
                .ui
                .root_element()
                .query_descendants()
                .match_predicate(|e| e.accessible_label().is_some_and(|l| !l.is_empty()))
                .find_all()
                .iter()
                .map(|e| e.accessible_label().unwrap())
                .collect();
            panic!("no Device card on Home; the page says {labels:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Opens the Layout tab on the first Device and waits for the editor to read it.
fn open_editor(rig: &Rig) {
    rig.go(Page::Layout, "");
    rig.app.ui.invoke_editor_shown();
    rig.until("the editor to read the Device", |r| {
        let state = r.app.ui.get_editor().state;
        state == "empty" || state == "ready"
    });
}

#[test]
fn switches_keep_their_size_and_rows_in_every_look() {
    const START: &str = "Start at sign-in";
    const UPDATES: &str = "Check for updates automatically";
    let rig = Rig::start(960.0);
    for scale in SCALES {
        text_scale(&rig, scale);
        rig.go(Page::Settings, "");
        rig.until("the Start at sign-in switch", |r| r.has(START));
        let shots = check(
            &rig,
            Spot::Switches,
            &format!("Settings at {scale}x"),
            &["SwitchFace", "SettingRow", "SavedMark"],
        );
        shots[0].1.get(&format!("Switch {START:?} #0"));

        rig.go(Page::Settings, "about");
        rig.until("the update switch", |r| r.has(UPDATES));
        check(
            &rig,
            Spot::Switches,
            &format!("About at {scale}x"),
            &["SwitchFace"],
        );
    }
}

#[test]
fn buttons_keep_their_size_and_neighbours_in_every_look() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    for scale in SCALES {
        text_scale(&rig, scale);
        open_editor(&rig);
        assert_eq!(rig.app.ui.get_editor().state, "empty");
        let shots = check(
            &rig,
            Spot::Buttons,
            &format!("the empty editor at {scale}x"),
            &["ButtonFace", "ActionButton"],
        );
        // The primary action and the one beside it.
        shots[0].1.get("Button \"Start a Layout\" #0");
        shots[0].1.get("Button \"Start blank\" #0");

        rig.go(Page::Devices, "");
        device_card(&rig);
        check(
            &rig,
            Spot::Buttons,
            &format!("Devices with a Device at {scale}x"),
            &["ButtonFace", "ActionButton"],
        );
    }
}

#[test]
fn send_keeps_its_size_and_the_toolbar_idle_and_sending_in_every_look() {
    const SEND: &str = "Button \"Send to Device\" #0";
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    open_editor(&rig);
    rig.press("Start blank");
    rig.until("the blank Layout", |r| {
        r.app.ui.get_editor().state == "ready"
    });
    let idle = rig.app.ui.get_editor();
    for scale in SCALES {
        text_scale(&rig, scale);
        rig.app.ui.set_editor(idle.clone());
        let at_rest = check(
            &rig,
            Spot::Send,
            &format!("the editor, idle, at {scale}x"),
            &["SendButton", "ActionButton"],
        );
        let rest = at_rest[0].1.get(SEND);

        for progress in [40, -1] {
            let mut sending = idle.clone();
            sending.sending = true;
            sending.progress = progress;
            rig.app.ui.set_editor(sending);
            // Past the 400 ms before a slow send shows its progress.
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
            settle(&rig.app);
            let busy = check(
                &rig,
                Spot::Send,
                &format!("the editor, sending at {progress}, at {scale}x"),
                &["SendButton", "ActionButton"],
            );
            assert_eq!(
                busy[0].1.get(SEND),
                rest,
                "Send keeps its box while sending at {scale}x"
            );
        }
        rig.app.ui.set_editor(idle.clone());
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(2000));
        settle(&rig.app);

        // Sent lasts 1.5 s, shorter than a pass through every look, so each look sends once.
        for id in Spot::Send.looks() {
            Spot::Send.set(&rig.app.ui, id);
            // Back to unsent, so the next send changes the save state again.
            rig.app.ui.set_editor(idle.clone());
            settle(&rig.app);
            rig.press("Send to Device");
            rig.until(&format!("Send to say Sent in {id} at {scale}x"), |r| {
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(100));
                r.one("Send to Device", AccessibleRole::Button)
                    .accessible_description()
                    .as_deref()
                    == Some("Sent to Mock Device mock0001")
            });
            let sent = Shot::take(&rig, &["SendButton", "ActionButton"]);
            assert_eq!(
                sent.get(SEND),
                rest,
                "Send keeps its box when sent in {id} at {scale}x"
            );
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(2000));
            settle(&rig.app);
        }
        Spot::Send.set(&rig.app.ui, Spot::Send.default_look());
        rig.app.ui.set_editor(idle.clone());
        settle(&rig.app);
    }
}

#[test]
fn tabs_keep_their_boxes_and_the_page_below_in_every_look() {
    let rig = Rig::start(960.0);
    for (width, scale) in [(960.0, 1.0), (960.0, 2.25), (500.0, 1.0), (500.0, 2.25)] {
        rig.app
            .ui
            .window()
            .set_size(LogicalSize::new(width, 2000.0));
        text_scale(&rig, scale);
        rig.go(Page::Devices, "");
        rig.until("the Devices page", |r| r.has("Plug in your Device"));
        let shots = check(
            &rig,
            Spot::Tabs,
            &format!("Devices, {width} px wide, at {scale}x"),
            &["TopTabs", "TopTab", "HomePage"],
        );
        let bar = shots[0].1.get("TabList \"Sections\" #0");
        let page = shots[0].1.get("<HomePage> #0");
        assert!(
            page[1] >= bar[1] + bar[3],
            "the page starts below the tabs: {bar:?}, {page:?}"
        );
        for tab in ["Devices", "Layout", "Plugins", "Settings"] {
            shots[0].1.get(&format!("Tab {tab:?} #0"));
        }
    }
}

#[test]
fn empty_pages_keep_their_card_and_words_in_every_look() {
    // Every look, Plain too: Plain leaves the art's space empty, so nothing around it moves.
    let rig = Rig::start(960.0);
    let looks_ids = Spot::Empty.looks();
    for scale in SCALES {
        text_scale(&rig, scale);
        rig.go(Page::Devices, "");
        rig.until("the empty Devices page", |r| r.has("Plug in your Device"));
        let place = format!("Devices, no Device, at {scale}x");
        let looks = shots(&rig, Spot::Empty, looks_ids, &["EmptyArt", "Card"]);
        assert!(
            looks.iter().all(|(_, shot)| shot.has_face("EmptyArt")),
            "{place}: every look keeps the art's box"
        );
        assert_still(&place, &looks);
    }

    rig.plug("mock0001", BoardKind::Device);
    for scale in SCALES {
        text_scale(&rig, scale);
        open_editor(&rig);
        assert_eq!(rig.app.ui.get_editor().state, "empty");
        let place = format!("the editor, no Layout, at {scale}x");
        let looks = shots(&rig, Spot::Empty, looks_ids, &["EmptyArt", "ActionButton"]);
        assert!(
            looks.iter().all(|(_, shot)| shot.has_face("EmptyArt")),
            "{place}: every look keeps the art's box"
        );
        assert_still(&place, &looks);
    }
}

#[test]
fn cards_keep_their_size_and_the_next_card_in_every_look() {
    let rig = Rig::start(960.0);
    rig.plug("mock0001", BoardKind::Device);
    for scale in SCALES {
        text_scale(&rig, scale);
        rig.go(Page::Settings, "");
        rig.until("Settings", |r| r.has("Start at sign-in"));
        let shots = check(
            &rig,
            Spot::Cards,
            &format!("Settings at {scale}x"),
            &["FluentCard", "GeneralCard", "DevicesCard", "SavedMark"],
        );
        let general = shots[0].1.get("<GeneralCard> #0");
        let devices = shots[0].1.get("<DevicesCard> #0");
        assert!(
            devices[1] >= general[1],
            "Devices follows General: {general:?}, {devices:?}"
        );

        rig.go(Page::Devices, "");
        device_card(&rig);
        check(
            &rig,
            Spot::Cards,
            &format!("Devices with a Device at {scale}x"),
            &["Card"],
        );

        rig.open_device_settings("Mock Device mock0001");
        check(
            &rig,
            Spot::Cards,
            &format!("Device settings at {scale}x"),
            &["FluentCard", "SavedMark"],
        );
    }
}

#[test]
fn the_measure_sees_a_shift() {
    // The check above is only as good as its measure: a change that does move things, the text
    // size, must show up in it, the switch and its row among them.
    let rig = Rig::start(960.0);
    rig.go(Page::Settings, "");
    rig.until("the Start at sign-in switch", |r| r.has("Start at sign-in"));
    let faces = ["SwitchFace", "SettingRow"];
    let small = Shot::take(&rig, &faces);
    text_scale(&rig, 2.25);
    let large = Shot::take(&rig, &faces);
    let changes = small.changes(&large);
    for moved in [
        "Switch \"Start at sign-in\" #0",
        "<SwitchFace> #0",
        "<SettingRow> #0",
    ] {
        assert!(
            changes.iter().any(|c| c.starts_with(moved)),
            "{moved} moved with the text size: {changes:#?}"
        );
    }
    assert!(!small.changes(&Shot::take(&rig, &faces)).is_empty());
    assert!(
        large.changes(&Shot::take(&rig, &faces)).is_empty(),
        "a second look sees the same"
    );
}

#[test]
fn settings_look_previews_stay_decorative() {
    let rig = Rig::start(960.0);
    rig.go(Page::Settings, "");
    rig.until("Settings", |r| r.has("Start at sign-in"));
    let root = rig.app.ui.root_element();

    // Every preview face inside the Look group stays out of the accessibility tree; only the
    // radio choices themselves are exposed.
    for label in ["Send to Device", "A", "B", "Saved"] {
        let leaked: Vec<_> = rig
            .labelled(label)
            .into_iter()
            .filter(|e| !matches!(e.accessible_role(), None | Some(AccessibleRole::None)))
            .collect();
        assert!(
            leaked.is_empty(),
            "Settings Look preview leaked {label:?} into the accessibility tree"
        );
    }
    // "Send" is the LookRow heading and radio group, never a preview Button.
    let send_buttons: Vec<_> = rig
        .labelled("Send")
        .into_iter()
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert!(
        send_buttons.is_empty(),
        "Settings Look button previews leaked Button \"Send\" into the accessibility tree"
    );

    let tab_lists: Vec<_> = root
        .query_descendants()
        .match_accessible_role(AccessibleRole::TabList)
        .find_all();
    assert_eq!(
        tab_lists.len(),
        1,
        "only the window's top Tabs bar is a TabList on Settings"
    );

    let radios: Vec<_> = root
        .query_descendants()
        .match_accessible_role(AccessibleRole::RadioButton)
        .find_all();
    let expected: usize = [
        Spot::Switches,
        Spot::Buttons,
        Spot::Send,
        Spot::Tabs,
        Spot::Empty,
        Spot::Cards,
    ]
    .iter()
    .map(|s| s.looks().len())
    .sum();
    // Exactly one radio per look: no preview adds one. The Theme choices are the only others.
    let rows = [
        "Switches",
        "Buttons",
        "Send",
        "Tabs",
        "Empty pages",
        "Cards",
    ];
    let look_radios = radios
        .iter()
        .filter(|radio| {
            let label = radio.accessible_label().unwrap_or_default();
            rows.iter()
                .any(|row| label.starts_with(&format!("{row}: ")))
        })
        .count();
    assert_eq!(look_radios, expected, "one radio per look");
}

fn look_name(id: &str) -> String {
    let mut chars = id.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().collect::<String>() + chars.as_str())
        .unwrap_or_default()
}

/// The Look group as a person uses it: each choice is a radio named "Switches: Detent", a click
/// applies and saves it, the arrow keys move on from there, and Reset to defaults is enabled only
/// while something differs.
#[test]
fn the_look_group_is_named_and_works_from_the_pointer_and_keyboard() {
    let rig = Rig::start(960.0);
    rig.go(Page::Settings, "");
    rig.until("Settings", |r| r.has("Start at sign-in"));
    let data_dir = rig.dir.path().join("data");
    let rows = [
        (Spot::Switches, "Switches", "detent"),
        (Spot::Buttons, "Buttons", "bevel"),
        (Spot::Send, "Send", "lights"),
        (Spot::Tabs, "Tabs", "tray"),
        (Spot::Empty, "Empty pages", "device"),
        (Spot::Cards, "Cards", "sheen"),
    ];
    for (spot, row, default) in rows {
        for id in spot.looks() {
            let radio = rig.one(
                &format!("{row}: {}", look_name(id)),
                AccessibleRole::RadioButton,
            );
            assert_eq!(
                radio.accessible_checked(),
                Some(id == &default),
                "{row}: {id} is marked only when it is the current look"
            );
        }
    }
    let reset = rig.one("Reset to defaults", AccessibleRole::Button);
    assert_eq!(
        reset.accessible_enabled(),
        Some(false),
        "nothing differs yet"
    );

    // A click applies and saves the look, and marks it.
    rig.one("Switches: Square", AccessibleRole::RadioButton)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    rig.until("Square applied", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "square"
    });
    assert_eq!(
        Prefs::load(&data_dir).value.flavor.switches,
        crate::prefs::SwitchLook::Square
    );
    assert_eq!(
        rig.one("Switches: Square", AccessibleRole::RadioButton)
            .accessible_checked(),
        Some(true)
    );
    assert_eq!(
        rig.one("Reset to defaults", AccessibleRole::Button)
            .accessible_enabled(),
        Some(true),
        "a look differs"
    );

    // The arrow keys go on from the clicked choice, and each step is saved.
    let press = |key: Key| {
        let window = rig.app.ui.window();
        window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
        window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    };
    press(Key::RightArrow);
    rig.until("Right moved to Detent", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "detent"
    });
    press(Key::RightArrow);
    rig.until("Right moved to Check", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "check"
    });
    assert_eq!(
        Prefs::load(&data_dir).value.flavor.switches,
        crate::prefs::SwitchLook::Check
    );
    press(Key::RightArrow);
    rig.until("Right wrapped to Standard", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "standard"
    });
    press(Key::LeftArrow);
    rig.until("Left went back to Check", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "check"
    });

    // Reset to defaults puts every look back, saves it, and turns itself off.
    rig.one("Reset to defaults", AccessibleRole::Button)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    rig.until("the defaults", |r| {
        r.app.ui.global::<Flavor>().get_switches() == "detent"
    });
    assert!(Prefs::load(&data_dir).value.flavor.is_default());
    assert_eq!(
        rig.one("Reset to defaults", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
}
