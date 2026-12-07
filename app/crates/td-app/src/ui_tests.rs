//! Headless tests of the window on Slint's testing backend: no window opens and no display is
//! needed. They find elements the way a screen reader does, by accessible role and label.
use crate::{
    App, AppWindow, ContrastColors, Options, Page, Theme, about, home,
    home::tests::{connected, device},
    look,
    prefs::{Placement, Prefs},
};
use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use slint::{
    ComponentHandle, LogicalSize,
    platform::{PointerEventButton, WindowEvent},
};
use std::{cell::RefCell, path::Path, rc::Rc};
use td_companion::{
    companion::Change,
    devices::{DeviceUpdated, LinkState},
};

pub(crate) fn init() {
    thread_local!(static READY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    READY.with(|ready| {
        if !ready.replace(true) {
            i_slint_backend_testing::init_no_event_loop();
        }
    });
}

fn app(dir: &Path, close_to_tray: bool) -> App {
    init();
    App::new(Options {
        data_dir: dir.to_owned(),
        config: td_core::app_dirs::Dirs {
            config: dir.join("config"),
        },
        close_to_tray,
    })
    .unwrap()
}

/// Slint creates the contents of repeaters and conditionals lazily, before it renders or
/// handles input. The testing backend never renders, so a pointer move outside the window
/// stands in for the next frame. The window has to be shown.
fn settle(ui: &AppWindow) {
    ui.window().dispatch_event(WindowEvent::PointerMoved {
        position: slint::LogicalPosition::new(-1.0, -1.0),
    });
}

fn labelled(ui: &AppWindow, label: &str) -> Vec<ElementHandle> {
    ElementHandle::find_by_accessible_label(ui, label).collect()
}

/// The one element with this label.
fn one(ui: &AppWindow, label: &str) -> ElementHandle {
    let found = labelled(ui, label);
    assert_eq!(found.len(), 1, "elements labelled {label:?}");
    found.into_iter().next().unwrap()
}

fn with_role(ui: &AppWindow, label: &str, role: AccessibleRole) -> ElementHandle {
    let found: Vec<_> = labelled(ui, label)
        .into_iter()
        .filter(|element| element.accessible_role() == Some(role))
        .collect();
    assert_eq!(found.len(), 1, "{role:?} elements labelled {label:?}");
    found.into_iter().next().unwrap()
}

fn text_containing(ui: &AppWindow, needle: &str) -> bool {
    let needle = needle.to_owned();
    !ui.root_element()
        .query_descendants()
        .match_predicate(move |element| {
            element
                .accessible_label()
                .is_some_and(|label| label.contains(&needle))
        })
        .find_all()
        .is_empty()
}

#[test]
fn home_with_no_devices_asks_for_one() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    home::show(&app.ui, &[]);
    assert_eq!(app.ui.get_page(), Page::Devices);
    one(&app.ui, "Plug in your Device");
    assert!(text_containing(&app.ui, "with a USB data cable"));
    assert!(
        labelled(&app.ui, "Devices")
            .iter()
            .all(|e| e.accessible_role() != Some(AccessibleRole::List)),
        "no empty list"
    );
}

#[test]
fn home_lists_a_connected_device() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    home::show(&app.ui, &[device("a1", Some("Desk Deck"), connected())]);

    let list = with_role(&app.ui, "Devices", AccessibleRole::List);
    assert_eq!(list.accessible_item_count(), Some(1));
    let card = with_role(&app.ui, "Desk Deck", AccessibleRole::ListItem);
    assert_eq!(card.accessible_description().unwrap(), "Connected · USB");
    assert!(labelled(&app.ui, "Plug in your Device").is_empty());
}

#[test]
fn a_hidden_virtual_device_says_hidden_not_showing() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let mut desk = device("a1", Some("Desk deck"), connected());
    desk.carrier = Some(td_companion::devices::Carrier::Virtual);
    home::show(&app.ui, &[desk]);
    let card = || with_role(&app.ui, "Desk deck", AccessibleRole::ListItem);
    assert_eq!(
        card().accessible_description().unwrap(),
        "Showing · Virtual"
    );
    app.ui.set_virtual_device_hidden(true);
    settle(&app.ui);
    assert_eq!(card().accessible_description().unwrap(), "Hidden · Virtual");
}

#[test]
fn home_lists_a_disconnected_device() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    home::show(&app.ui, &[device("b2", Some("Studio"), LinkState::Offline)]);
    let card = with_role(&app.ui, "Studio", AccessibleRole::ListItem);
    assert_eq!(card.accessible_description().unwrap(), "Not connected");
}

#[test]
fn home_follows_a_device_as_it_disconnects() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    home::show(&app.ui, &[device("a1", Some("Desk Deck"), connected())]);
    home::update(
        &app.ui,
        &Change::DeviceUpdated(DeviceUpdated(device(
            "a1",
            Some("Desk Deck"),
            LinkState::Disconnected,
        ))),
    );
    let card = with_role(&app.ui, "Desk Deck", AccessibleRole::ListItem);
    assert_eq!(card.accessible_description().unwrap(), "Not connected");
}

#[test]
fn the_top_tabs_switch_pages_and_clear_the_trail() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let devices = with_role(&app.ui, "Devices", AccessibleRole::Tab);
    let settings = with_role(&app.ui, "Settings", AccessibleRole::Tab);
    assert_eq!(devices.accessible_item_selected(), Some(true));
    assert_eq!(settings.accessible_item_selected(), Some(false));

    settings.invoke_accessible_default_action();
    assert_eq!(app.ui.get_page(), Page::Settings);
    assert_eq!(settings.accessible_item_selected(), Some(true));
    assert_eq!(app.ui.get_back_label(), "");

    // About and Licences are sub-pages of Settings; back goes the way it came.
    app.ui.invoke_navigate(Page::Settings, "about".into());
    assert_eq!(app.ui.get_sub(), "about");
    assert_eq!(app.ui.get_back_label(), "Settings");
    app.ui.invoke_navigate(Page::Settings, "licences".into());
    assert_eq!(app.ui.get_back_label(), "About");
    app.ui.invoke_go_back();
    assert_eq!(app.ui.get_sub(), "about");
    assert_eq!(app.ui.get_back_label(), "Settings");

    // A tab click clears the trail.
    devices.invoke_accessible_default_action();
    assert_eq!(app.ui.get_page(), Page::Devices);
    assert_eq!(app.ui.get_sub(), "");
    assert_eq!(app.ui.get_back_label(), "");
    app.ui.invoke_go_back();
    assert_eq!(app.ui.get_page(), Page::Devices, "nothing behind a tab");
}

#[test]
fn old_page_names_still_open_their_pages() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    for (name, page, sub, back) in [
        ("home", Page::Devices, "", ""),
        ("setup", Page::Devices, "", ""),
        ("integrations", Page::Plugins, "", ""),
        ("about", Page::Settings, "about", "Settings"),
        ("licences", Page::Settings, "licences", "About"),
        ("integration:this_pc", Page::Plugins, "plugin:pc", "Plugins"),
        (
            "plugin:cliproxy",
            Page::Plugins,
            "plugin:cliproxy",
            "Plugins",
        ),
        ("device:a1", Page::Devices, "device:a1", "Devices"),
    ] {
        app.open_page(name);
        assert_eq!(app.ui.get_page(), page, "{name}");
        assert_eq!(app.ui.get_sub(), sub, "{name}");
        assert_eq!(app.ui.get_back_label(), back, "{name}");
    }
}

#[test]
fn theme_os_names_the_running_system() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let os = app.ui.global::<Theme>().get_os();
    let expected = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    assert_eq!(os, expected);
}

#[test]
fn about_offers_install_for_staged_updates_and_explains_verification_failure() {
    use td_companion::updates::Status;
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    app.open_page("about");
    app.ui.show().unwrap();
    let requested = Rc::new(std::cell::Cell::new(false));
    let clicked = requested.clone();
    app.ui.on_install_update(move || clicked.set(true));
    about::show_update(
        &app.ui,
        &Status::Ready {
            version: "2.1.0".into(),
        },
    );
    settle(&app.ui);
    assert!(text_containing(&app.ui, "2.1.0 ready"));
    with_role(&app.ui, "Install and restart", AccessibleRole::Button)
        .invoke_accessible_default_action();
    assert!(requested.get());

    about::show_update(&app.ui, &Status::Installing);
    settle(&app.ui);
    assert_eq!(
        with_role(&app.ui, "Install and restart", AccessibleRole::Button).accessible_enabled(),
        Some(false)
    );
    about::show_update(&app.ui, &Status::Failed {
        message: "Couldn't install the update: invalid or missing updater signature. Keep using this version and try again after reopening Open TouchDeck.".into(),
    });
    settle(&app.ui);
    assert!(text_containing(
        &app.ui,
        "invalid or missing updater signature"
    ));
    assert!(text_containing(&app.ui, "Keep using this version"));
    assert!(labelled(&app.ui, "Install and restart").is_empty());
}

#[test]
fn a_failed_update_check_says_so_plainly_and_keeps_the_reason_under_details() {
    use td_companion::updates::Status;
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    app.open_page("about");
    app.ui.show().unwrap();
    about::show_update(
        &app.ui,
        &Status::Failed {
            message: "update request failed: http status: 403".into(),
        },
    );
    settle(&app.ui);
    assert!(text_containing(
        &app.ui,
        "Couldn't check for updates. Try again later."
    ));
    assert!(!text_containing(&app.ui, "Couldn't update."));
    assert_eq!(
        app.ui.get_update_detail(),
        "update request failed: http status: 403"
    );
    with_role(&app.ui, "Details", AccessibleRole::Button);

    about::show_update(&app.ui, &Status::UpToDate);
    settle(&app.ui);
    assert_eq!(app.ui.get_update_detail(), "");
    assert!(labelled(&app.ui, "Details").is_empty());
}

#[test]
fn about_offers_the_release_page_where_it_cannot_install() {
    use td_companion::updates::Status;
    const PAGE: &str = "https://github.com/Duresa7/OpenTouchDeck/releases/tag/v2.1.0";
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    app.open_page("about");
    app.ui.show().unwrap();
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    app.ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));
    about::show_update(
        &app.ui,
        &Status::Available {
            version: "2.1.0".into(),
            page: PAGE.into(),
        },
    );
    settle(&app.ui);
    assert!(text_containing(&app.ui, "2.1.0 is out"));
    assert!(labelled(&app.ui, "Check now").is_empty());
    with_role(&app.ui, "Open release page", AccessibleRole::Button)
        .invoke_accessible_default_action();
    assert_eq!(*opened.borrow(), [PAGE]);

    about::show_update(&app.ui, &Status::UpToDate);
    settle(&app.ui);
    assert!(labelled(&app.ui, "Open release page").is_empty());
    with_role(&app.ui, "Check now", AccessibleRole::Button);
}

#[test]
fn one_click_opens_a_page_or_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    app.ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));
    app.ui.show().unwrap();
    settle(&app.ui);

    app.open_page("about");
    settle(&app.ui);
    with_role(&app.ui, "Open TouchDeck on GitHub", AccessibleRole::Button)
        .mock_single_click(PointerEventButton::Left);
    assert_eq!(
        *opened.borrow(),
        ["https://github.com/Duresa7/OpenTouchDeck"]
    );
    with_role(&app.ui, "Devices", AccessibleRole::Tab).mock_single_click(PointerEventButton::Left);
    assert_eq!(app.ui.get_page(), Page::Devices);
}

#[test]
fn about_shows_the_version_and_licences_lists_crates_fonts_trademarks_and_looks() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    app.ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));
    app.open_page("about");
    // Like rendering, the search skips what is scrolled out of view, so show the whole page.
    app.ui.window().set_size(LogicalSize::new(800.0, 6000.0));
    app.ui.show().unwrap();
    settle(&app.ui);
    one(&app.ui, env!("CARGO_PKG_VERSION"));
    assert!(labelled(&app.ui, "Made with Slint").is_empty());

    app.open_page("licences");
    settle(&app.ui);
    assert!(text_containing(
        &app.ui,
        "GNU General Public License, version 3 (GPL-3.0)"
    ));
    assert!(text_containing(&app.ui, "no warranty"));
    assert!(text_containing(&app.ui, "Trademarks"));
    // Each plugin logo is listed with its source, and the marks belong to their owners.
    assert!(text_containing(
        &app.ui,
        "These marks belong to their owners."
    ));
    assert!(text_containing(
        &app.ui,
        "Spotify and the Spotify logo are trademarks of Spotify AB."
    ));
    for logo in [
        "Windows logo",
        "Apple logo",
        "Linux (Tux)",
        "Brandfetch logo",
        "CLIProxyAPI icon",
        "Spotify full logo",
        "Spotify icon",
    ] {
        assert!(text_containing(&app.ui, logo), "{logo} on Licences");
    }
    with_role(
        &app.ui,
        "GNU General Public License",
        AccessibleRole::Button,
    )
    .invoke_accessible_default_action();
    assert_eq!(
        *opened.borrow(),
        ["https://www.gnu.org/licenses/gpl-3.0.html"]
    );

    let list = with_role(&app.ui, "Third-party software", AccessibleRole::List);
    assert_eq!(
        list.accessible_item_count(),
        Some(about::COMPONENTS.len() + about::LOOK_CREDITS.len() + 1)
    );
    let slint = with_role(&app.ui, "slint", AccessibleRole::ListItem);
    assert_eq!(slint.accessible_description().unwrap(), "GPL-3.0-only");
    let tokio = with_role(&app.ui, "tokio", AccessibleRole::ListItem);
    assert_eq!(tokio.accessible_description().unwrap(), "MIT");
    for (name, sources) in about::LOOK_CREDITS {
        let look = with_role(&app.ui, name, AccessibleRole::ListItem);
        assert_eq!(look.accessible_description().unwrap(), sources.join("\n"));
    }
    let tile_looks = with_role(&app.ui, "Tile looks", AccessibleRole::ListItem);
    let credits = tile_looks.accessible_description().unwrap();
    assert!(credits.lines().eq([
        "Untitled UI React (free) · MIT · untitledui.com/react",
        "Uiverse.io · MIT · uiverse.io/elements",
        "beUI · MIT · beui.dev",
        "Kumo · MIT · kumo-ui.com",
        "Lightswind · Terms at lightswind.com/license",
    ]));
    // The bundled clock fonts have their own list, each with its foundry and licence.
    let fonts = with_role(&app.ui, "Fonts", AccessibleRole::List);
    assert_eq!(fonts.accessible_item_count(), Some(12));
    let font = with_role(&app.ui, "Bebas Neue", AccessibleRole::ListItem);
    assert!(font.accessible_description().unwrap().ends_with("OFL-1.1"));
    assert!(
        labelled(&app.ui, "Bebas Neue (font)").is_empty(),
        "listed once"
    );
}

#[test]
fn the_first_close_with_a_tray_explains_once_then_hides() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), true);
    app.ui.show().unwrap();

    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(
        app.ui.window().is_visible(),
        "the notice keeps the window open"
    );
    assert!(app.ui.get_close_notice_open());
    with_role(
        &app.ui,
        "Open TouchDeck keeps running",
        AccessibleRole::Groupbox,
    );
    assert!(!Prefs::load(dir.path()).value.close_notice_shown);

    with_role(&app.ui, "Keep running", AccessibleRole::Button).invoke_accessible_default_action();
    assert!(!app.ui.get_close_notice_open());
    assert!(!app.ui.window().is_visible());
    assert!(Prefs::load(dir.path()).value.close_notice_shown);
    assert!(!app.state.quit_requested());

    // From now on closing hides the window straight away.
    app.ui.show().unwrap();
    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(!app.ui.get_close_notice_open());
    assert!(!app.ui.window().is_visible());
    assert!(!app.state.quit_requested());
}

#[test]
fn the_notice_is_not_shown_again_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefs = Prefs::load(dir.path());
    prefs.value.close_notice_shown = true;
    prefs.save().unwrap();

    let app = app(dir.path(), true);
    app.ui.show().unwrap();
    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(!app.ui.get_close_notice_open());
    assert!(!app.ui.window().is_visible());
}

#[test]
fn quit_in_the_close_notice_ends_the_program() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), true);
    app.ui.show().unwrap();
    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    with_role(&app.ui, "Quit", AccessibleRole::Button).invoke_accessible_default_action();
    assert!(app.state.quit_requested());
    assert!(
        Prefs::load(dir.path()).value.close_notice_shown,
        "seen counts"
    );
}

#[test]
fn closing_without_a_tray_ends_the_program_and_saves_the_place() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    app.ui.show().unwrap();
    app.ui.window().set_size(LogicalSize::new(820.0, 610.0));

    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(app.state.quit_requested());
    assert!(
        !app.ui.get_close_notice_open(),
        "no tray, so nothing to explain"
    );
    let prefs = Prefs::load(dir.path()).value;
    let placement = prefs.placement.expect("placement saved");
    assert_eq!((placement.width, placement.height), (820.0, 610.0));
    assert!(!placement.maximized);
    assert!(!prefs.close_notice_shown);
}

#[test]
fn the_window_opens_at_its_saved_size() {
    let dir = tempfile::tempdir().unwrap();
    let mut prefs = Prefs::load(dir.path());
    prefs.value.placement = Some(Placement {
        x: 40,
        y: 30,
        width: 700.0,
        height: 520.0,
        maximized: false,
    });
    prefs.save().unwrap();

    let app = app(dir.path(), false);
    crate::window::restore(&app.ui, &app.state);
    let size = app
        .ui
        .window()
        .size()
        .to_logical(app.ui.window().scale_factor());
    assert_eq!((size.width, size.height), (700.0, 520.0));
}

/// Every control, measured with real fonts, ends inside the window.
fn assert_controls_fit(ui: &AppWindow, width: f32, page: &str) {
    for role in [AccessibleRole::Button, AccessibleRole::Tab] {
        for element in ui
            .root_element()
            .query_descendants()
            .match_accessible_role(role)
            .find_all()
        {
            let left = element.absolute_position().x;
            let right = left + element.size().width;
            let label = element.accessible_label().unwrap_or_default();
            assert!(
                left >= 0.0 && right <= width + 0.5,
                "{page}: {label:?} spans {left}..{right} in a {width} px window"
            );
            assert!(element.size().height > 0.0, "{page}: {label:?} is visible");
        }
    }
}

#[test]
fn at_the_largest_text_size_every_control_fits_the_narrowest_window() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), true);
    look::apply(
        &app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    assert_eq!(app.ui.global::<Theme>().get_body(), 14.0 * 2.25);
    app.ui.window().set_size(LogicalSize::new(500.0, 360.0));
    app.ui.show().unwrap();
    home::show(&app.ui, &[device("a1", Some("Desk Deck"), connected())]);
    assert_controls_fit(&app.ui, 500.0, "Home");

    app.open_page("about");
    assert_controls_fit(&app.ui, 500.0, "About");
    about::show_update(
        &app.ui,
        &td_companion::updates::Status::Ready {
            version: "2.1.0".into(),
        },
    );
    assert_controls_fit(&app.ui, 500.0, "About with a staged update");

    app.ui.window().dispatch_event(WindowEvent::CloseRequested);
    assert!(app.ui.get_close_notice_open());
    assert_controls_fit(&app.ui, 500.0, "close notice");
}

#[test]
fn a_contrast_theme_replaces_every_colour_with_the_system_ones() {
    let dir = tempfile::tempdir().unwrap();
    let app = app(dir.path(), false);
    let colour = slint::Color::from_rgb_u8;
    let system = ContrastColors {
        window: colour(0x20, 0x20, 0x20),
        window_text: colour(0xff, 0xff, 0xff),
        highlight: colour(0x8e, 0xe3, 0xf0),
        highlight_text: colour(0x26, 0x3b, 0x50),
        hotlight: colour(0x75, 0xe9, 0xfc),
        gray_text: colour(0xa6, 0xa6, 0xa6),
        button_face: colour(0x20, 0x20, 0x20),
        button_text: colour(0xff, 0xff, 0xff),
    };
    look::apply(
        &app.ui,
        &look::Look {
            text_scale: 1.0,
            high_contrast: true,
            contrast: Some(system.clone()),
            reduce_motion: false,
        },
    );
    let theme = app.ui.global::<Theme>();
    let brush = |c: slint::Color| slint::Brush::from(c);
    assert_eq!(theme.get_window_background(), brush(system.window));
    assert_eq!(theme.get_text(), brush(system.window_text));
    assert_eq!(theme.get_secondary_text(), brush(system.window_text));
    assert_eq!(theme.get_accent(), brush(system.highlight));
    assert_eq!(theme.get_link(), brush(system.hotlight));
    assert_eq!(theme.get_control(), brush(system.button_face));
    assert_eq!(
        theme.get_good(),
        brush(system.window_text),
        "words carry the state"
    );

    // Without system colours (Linux), black and white stand in.
    look::apply(
        &app.ui,
        &look::Look {
            text_scale: 1.0,
            high_contrast: true,
            contrast: None,
            reduce_motion: false,
        },
    );
    let text = theme.get_text().color();
    let background = theme.get_window_background().color();
    assert_ne!(text, background);
    assert!([text, background].contains(&colour(0, 0, 0)));
    assert!([text, background].contains(&colour(0xff, 0xff, 0xff)));
}

/// The editor with a two-Page Layout, filled in directly as `screens::editor` would.
fn editor(dir: &Path, width: f32, folded: bool) -> App {
    use crate::{CanvasCell, CanvasTile, EditorState, FilmPage};
    use slint::{ModelRc, VecModel};
    let app = app(dir, false);
    app.ui.set_editor(EditorState {
        state: "ready".into(),
        device_id: "mock0001".into(),
        device_name: "Desk".into(),
        aspect: 1024.0 / 600.0,
        save_state: "Sending…".into(),
        save_mark: "ring".into(),
        page_id: "main".into(),
        page_title: "Main".into(),
        page_count: 2,
        rows: 1,
        cols: 2,
        can_add_page: true,
        can_remove_page: true,
        canvas_description: "Main, 1 rows by 2 columns".into(),
        ..Default::default()
    });
    app.ui
        .global::<crate::EditorTools>()
        .set_state(crate::ToolbarState {
            page: "Main".into(),
            layout: "Desk".into(),
            rows: 1,
            cols: 2,
            can_add: true,
            ..Default::default()
        });
    let page = |n: i32, title: &str, current: bool| FilmPage {
        id: title.to_lowercase().into(),
        number: n,
        title: title.into(),
        current,
        label: format!(
            "Page {n} of 2, {title}{}",
            if current { ", current" } else { "" }
        )
        .into(),
        ..Default::default()
    };
    app.ui.set_editor_pages(ModelRc::new(VecModel::from(vec![
        page(1, "Main", true),
        page(2, "Media", false),
    ])));
    app.ui
        .set_editor_tiles(ModelRc::new(VecModel::from(vec![CanvasTile {
            id: "mute".into(),
            label: "Mute".into(),
            x: 0.05,
            y: 0.2,
            w: 0.4,
            h: 0.6,
            name: "Mute, row 1, column 1, 1 by 1".into(),
            problem: "Give the Tile a name.".into(),
            ..Default::default()
        }])));
    app.ui.set_editor_cells(ModelRc::new(VecModel::from(vec![
        CanvasCell {
            x: 0.05,
            y: 0.2,
            w: 0.4,
            h: 0.6,
            name: "Add Tile, row 1, column 1".into(),
            ..Default::default()
        },
        CanvasCell {
            col: 1,
            x: 0.55,
            y: 0.2,
            w: 0.4,
            h: 0.6,
            empty: true,
            name: "Add Tile, row 1, column 2".into(),
            ..Default::default()
        },
    ])));
    app.ui.set_filmstrip_folded(folded);
    app.ui.window().set_size(LogicalSize::new(width, 700.0));
    app.ui.set_page(Page::Layout);
    app.ui.show().unwrap();
    settle(&app.ui);
    app
}

/// The editor tab stops in the order Tab reaches them.
fn tab_stops(app: &App) -> Vec<String> {
    use slint::platform::Key;
    let mut seen: Vec<String> = Vec::new();
    for _ in 0..16 {
        app.ui.window().dispatch_event(WindowEvent::KeyPressed {
            text: Key::Tab.into(),
        });
        app.ui.window().dispatch_event(WindowEvent::KeyReleased {
            text: Key::Tab.into(),
        });
        let area = app.ui.global::<crate::EditorFocus>().get_area().to_string();
        if !area.is_empty() && seen.last() != Some(&area) {
            if seen.contains(&area) {
                break;
            }
            seen.push(area);
        }
    }
    seen
}

#[test]
fn the_editor_names_its_parts_for_screen_readers() {
    let dir = tempfile::tempdir().unwrap();
    let app = editor(dir.path(), 960.0, false);
    with_role(&app.ui, "Sections", AccessibleRole::TabList);
    let layout = with_role(&app.ui, "Layout", AccessibleRole::Tab);
    assert_eq!(layout.accessible_item_selected(), Some(true));

    let pages = with_role(&app.ui, "Pages", AccessibleRole::List);
    assert_eq!(pages.accessible_item_count(), Some(2));
    let main = with_role(
        &app.ui,
        "Page 1 of 2, Main, current",
        AccessibleRole::ListItem,
    );
    assert_eq!(main.accessible_item_selected(), Some(true));
    with_role(&app.ui, "Page 2 of 2, Media", AccessibleRole::ListItem);
    with_role(&app.ui, "Add Page", AccessibleRole::Button);
    with_role(&app.ui, "More for Media", AccessibleRole::Button);

    let canvas = with_role(&app.ui, "Device canvas", AccessibleRole::Groupbox);
    assert_eq!(
        canvas.accessible_description().unwrap(),
        "Main, 1 rows by 2 columns"
    );
    let mute = with_role(
        &app.ui,
        "Mute, row 1, column 1, 1 by 1",
        AccessibleRole::Button,
    );
    assert_eq!(
        mute.accessible_description().unwrap(),
        "Give the Tile a name."
    );
    with_role(&app.ui, "Add Tile, row 1, column 2", AccessibleRole::Button);
    assert!(
        labelled(&app.ui, "Add Tile, row 1, column 1").is_empty(),
        "a cell under a Tile offers nothing"
    );
    with_role(&app.ui, "Send to Device", AccessibleRole::Button);
    with_role(&app.ui, "Sending…", AccessibleRole::Text);
    with_role(&app.ui, "Page: Main", AccessibleRole::Groupbox);
    with_role(&app.ui, "Page name", AccessibleRole::TextInput);
    let tools = app.ui.global::<crate::EditorTools>();
    let mut state = tools.get_state();
    state.selected = true;
    state.label = "Mute".into();
    tools.set_state(state);
    settle(&app.ui);
    with_role(&app.ui, "Tile: Mute", AccessibleRole::Groupbox);
    with_role(&app.ui, "Label", AccessibleRole::TextInput);
    with_role(&app.ui, "Done", AccessibleRole::Button);
}

#[test]
fn tab_goes_header_filmstrip_canvas_and_a_folded_filmstrip_leaves_the_order() {
    let dir = tempfile::tempdir().unwrap();
    let app = editor(dir.path(), 960.0, false);
    assert_eq!(
        tab_stops(&app),
        ["layout", "fold", "send", "filmstrip", "canvas", "toolbar"]
    );

    let dir = tempfile::tempdir().unwrap();
    let app = editor(dir.path(), 960.0, true);
    assert_eq!(
        tab_stops(&app),
        ["layout", "fold", "send", "canvas", "toolbar"]
    );
    assert!(labelled(&app.ui, "Pages").is_empty(), "nor in the tree");
    with_role(&app.ui, "Show Pages", AccessibleRole::Button);
}

#[test]
fn below_720_px_the_filmstrip_folds_by_itself() {
    let dir = tempfile::tempdir().unwrap();
    let app = editor(dir.path(), 719.0, false);
    assert!(labelled(&app.ui, "Pages").is_empty());
    with_role(&app.ui, "Show Pages", AccessibleRole::Button);

    app.ui.window().set_size(LogicalSize::new(720.0, 700.0));
    settle(&app.ui);
    // The column widens over 200 ms; the testing backend's clock moves only when told to.
    i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(250));
    settle(&app.ui);
    with_role(&app.ui, "Pages", AccessibleRole::List);
    with_role(&app.ui, "Hide Pages", AccessibleRole::Button);
}
