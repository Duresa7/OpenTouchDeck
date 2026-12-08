//! The wide-window rule in docs/design.md ("Rules from review"): at 2560 px a page's content stays
//! within its column cap, `Theme.column` for a detail or settings page and `Theme.wide-column`
//! for a page of cards or tiles. Past the cap the window stays empty.
use super::*;

/// What a page's content is capped at.
#[derive(Clone, Copy, Debug)]
enum Cap {
    /// A detail or settings page.
    Column,
    /// A page of cards or tiles.
    Wide,
    /// Cards side by side (a card page) until large text stacks them into a column.
    Cards,
}

/// The roles a page draws its content with. Hidden measuring text has no role.
const CONTENT: [AccessibleRole; 12] = [
    AccessibleRole::Button,
    AccessibleRole::Text,
    AccessibleRole::Switch,
    AccessibleRole::TextInput,
    AccessibleRole::Combobox,
    AccessibleRole::List,
    AccessibleRole::ListItem,
    AccessibleRole::Groupbox,
    AccessibleRole::Tab,
    AccessibleRole::TabList,
    AccessibleRole::RadioButton,
    AccessibleRole::Checkbox,
];

/// How far the page's content reaches: from its leftmost to its rightmost element below the
/// top tabs.
fn content_span(rig: &Rig) -> (f32, f32) {
    let root = rig.app.ui.root_element();
    let top_tabs = ["Devices", "Layout", "Plugins", "Settings"];
    let tabs_bottom = root
        .query_descendants()
        .match_accessible_role(AccessibleRole::Tab)
        .find_all()
        .into_iter()
        .filter(|e| top_tabs.contains(&e.accessible_label().unwrap_or_default().as_str()))
        .map(|e| e.absolute_position().y + e.size().height)
        .fold(0.0_f32, f32::max);
    let (mut left, mut right) = (f32::MAX, 0.0_f32);
    for role in CONTENT {
        for e in root
            .query_descendants()
            .match_accessible_role(role)
            .find_all()
        {
            let (at, size) = (e.absolute_position(), e.size());
            if at.y < tabs_bottom || size.width <= 0.0 || size.height <= 0.0 {
                continue;
            }
            left = left.min(at.x);
            right = right.max(at.x + size.width);
        }
    }
    (left, right)
}

#[test]
fn at_2560_every_page_stays_within_its_column_cap() {
    let rig = Rig::start(2560.0);
    // Tall enough for stacked Settings cards (including the Look group) at 2.25x so ScrollView
    // keeps the whole page reachable to element queries and content_span measures every card.
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(2560.0, 4000.0));
    let id = rig.plug("mock0001", BoardKind::Device);
    // Home follows the Companion through the event loop, which the rig doesn't run, so it gets
    // the Device's summary directly, as the UI would.
    let device = rig.handle().devices().get(&id).unwrap();
    crate::home::show(&rig.app.ui, std::slice::from_ref(&device));
    let name = crate::home::row(&device).name.to_string();
    let pages: [(Page, &str, Cap, &str); 8] = [
        (Page::Devices, "", Cap::Wide, "Edit Layout for "),
        (Page::Layout, "", Cap::Column, "Start blank"),
        (Page::Plugins, "", Cap::Wide, "CLIProxyAPI, Off"),
        (Page::Settings, "", Cap::Cards, "Start at sign-in"),
        (Page::Settings, "about", Cap::Column, "Updates"),
        (Page::Settings, "device", Cap::Column, "Name"),
        (Page::Plugins, "plugin:pc", Cap::Column, "PC on"),
        (Page::Plugins, "plugin:spotify", Cap::Column, "Spotify on"),
    ];
    let mut over = Vec::new();
    for scale in [1.0, 2.25] {
        look::apply(
            &rig.app.ui,
            &look::Look {
                text_scale: scale,
                ..Default::default()
            },
        );
        let theme = rig.app.ui.global::<Theme>();
        for (page, sub, cap, ready) in pages {
            if sub == "device" {
                rig.open_device_settings(&name);
            } else {
                rig.go(page, sub);
            }
            rig.until(&format!("{page:?} {sub:?} at {scale}x"), |r| {
                r.text_containing(ready)
            });
            settle(&rig.app);
            let limit = match cap {
                Cap::Column => theme.get_column(),
                Cap::Wide => theme.get_wide_column(),
                Cap::Cards if theme.get_stack_rows() => theme.get_column(),
                Cap::Cards => theme.get_wide_column(),
            };
            let (mut left, right) = content_span(&rig);
            // A Device's settings are measured from their column (its tabs), not from the back
            // arrow, which sits at the page margin to the column's left.
            if sub == "device" {
                left = rig
                    .one(&name, AccessibleRole::TabList)
                    .absolute_position()
                    .x;
            }
            let width = right - left;
            if width > limit + 0.5 {
                over.push(format!(
                    "{page:?} {sub:?} at {scale}x: content {width} px wide ({left}..{right}), cap {cap:?} {limit} px"
                ));
            }
        }
    }
    assert!(
        over.is_empty(),
        "pages past their cap:\n{}",
        over.join("\n")
    );
}
