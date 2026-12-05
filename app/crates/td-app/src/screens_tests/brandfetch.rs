//! Brandfetch logos' page, headless, against the in-process Companion in mock mode: the key lives
//! in memory and Test key gets a recorded answer, so nothing reaches Brandfetch.
use super::*;
use crate::{Brandfetch, Integrations};
use std::cell::RefCell;
use td_companion::features::brandfetch::ApiKey;
use td_core::{app_dirs::Dirs, settings::AppSettings};

const KEY: &str = "fixture-brandfetch-private-value";
const CLIENT_ID: &str = "fixture-client-id";
const ABOUT: &str = "Brand logos in the icon picker, with your own Brandfetch keys.";

fn page(rig: &Rig) -> Brandfetch<'_> {
    rig.app.ui.global::<Brandfetch>()
}

fn page_id(rig: &Rig) -> String {
    rig.app.ui.global::<Integrations>().get_page_id().into()
}

fn status(rig: &Rig) -> (Option<String>, bool) {
    let status = rig.handle().brandfetch().status(0).unwrap();
    (status.client_id, status.key_set)
}

fn switched_on(rig: &Rig) -> bool {
    AppSettings::load(&Dirs {
        config: rig.dir.path().join("config"),
    })
    .unwrap()
    .brandfetch_enabled
}

fn open_list(rig: &Rig) {
    rig.app.ui.set_page(Page::Integrations);
    rig.until("the Integrations list", |r| r.has("Open Brandfetch logos"));
}

fn open(rig: &Rig) {
    open_list(rig);
    rig.press("Open Brandfetch logos");
    // Opening reads the settings again; the fields take input once that's done.
    rig.until("the page with its settings read", |r| {
        page_id(r) == "brandfetch" && page(r).get_loaded() && !page(r).get_busy() && r.has("Keys")
    });
}

/// Flips the switch once it takes input: it is disabled while an operation runs.
fn flip(rig: &Rig) {
    rig.until("the switch to be enabled", |r| {
        r.one("Brandfetch logos", AccessibleRole::Switch)
            .accessible_enabled()
            == Some(true)
    });
    rig.one("Brandfetch logos", AccessibleRole::Switch)
        .invoke_accessible_default_action();
}

fn type_in(rig: &Rig, label: &str, text: &str) {
    rig.one(label, AccessibleRole::TextInput)
        .set_accessible_value(text);
}

fn key_field(rig: &Rig) -> bool {
    rig.labelled("API key")
        .iter()
        .any(|e| e.accessible_role() == Some(AccessibleRole::TextInput))
}

/// No property of the `Brandfetch` global and no element of the window carries the key: not a
/// label, a value, a description or a placeholder.
fn assert_no_key(rig: &Rig) {
    let global = page(rig);
    for text in [
        global.get_line(),
        global.get_tone(),
        global.get_client_id(),
        global.get_keychain(),
        global.get_logos(),
        global.get_expiry(),
        global.get_result(),
        global.get_result_tone(),
        global.get_notice(),
        global.get_notice_at(),
        global.get_confirming_forget(),
    ] {
        assert!(!text.contains(KEY), "the Brandfetch global holds the key");
    }
    for element in rig.app.ui.root_element().query_descendants().find_all() {
        for text in [
            element.accessible_label(),
            element.accessible_value(),
            element.accessible_description(),
            element.accessible_placeholder_text(),
        ]
        .into_iter()
        .flatten()
        {
            assert!(!text.contains(KEY), "an element carries the key");
        }
    }
}

#[test]
fn save_test_and_forget_both_values_without_showing_the_key() {
    let rig = Rig::start(960.0);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    rig.app
        .ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));
    open(&rig);
    assert_eq!(status(&rig), (None, false));
    assert!(key_field(&rig));
    assert_eq!(
        rig.one("Test key", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert!(rig.has("No Brandfetch logos yet"));
    assert!(rig.text_containing("Logos stay the trademarks of their owners."));
    assert!(rig.text_containing("100 Brand API requests in total"));

    // The client ID: Enter saves it, and the field shows it, as it isn't a secret.
    rig.type_and_enter("Client ID", CLIENT_ID);
    rig.until("the client ID to save", |r| {
        status(r).0.as_deref() == Some(CLIENT_ID) && page(r).get_client_id() == CLIENT_ID
    });
    assert_eq!(
        rig.one("Client ID", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        CLIENT_ID
    );

    // One that isn't a client ID is refused under its field, and the saved one stays.
    type_in(&rig, "Client ID", "not a client id");
    rig.press_when_enabled("Save the client ID");
    rig.until("the problem", |r| {
        r.text_containing("That doesn't look like a client ID.")
    });
    assert_eq!(page(&rig).get_notice_at(), "client-id");
    assert_eq!(status(&rig).0.as_deref(), Some(CLIENT_ID));

    // The key: its words never reach the accessibility tree, and once saved the field goes.
    type_in(&rig, "API key", KEY);
    assert_eq!(
        rig.one("API key", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        ""
    );
    assert_no_key(&rig);
    rig.press_when_enabled("Save the API key");
    rig.until("the key to save", |r| {
        status(r).1 && r.has("API key: Saved") && !key_field(r)
    });
    assert_eq!(page(&rig).get_notice(), "");
    assert_no_key(&rig);

    // Test key asks the recorded Brand API, through the session's worker.
    rig.press_when_enabled("Test key");
    rig.until("the test result", |r| {
        page(r).get_result() == "Brandfetch accepted the key."
    });
    assert_eq!(page(&rig).get_result_tone(), "ok");
    assert!(rig.text_containing("Brandfetch accepted the key."));
    assert_no_key(&rig);

    // The switch is stored in the app settings; the row's line has nothing to wait for.
    flip(&rig);
    rig.until("on", |r| switched_on(r) && page(r).get_enabled());
    assert_eq!(page(&rig).get_line(), ABOUT);

    // Replace shows an empty field; keeping the saved one puts "Saved" back.
    rig.press("Replace the API key");
    rig.until("the key field", |r| {
        key_field(r) && !r.has("API key: Saved")
    });
    assert_eq!(
        rig.one("Save the API key", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "a new field starts empty"
    );
    rig.press("Keep the saved API key");
    rig.until("Saved", |r| r.has("API key: Saved"));

    // Forget asks first, and Cancel keeps the key.
    rig.press("Forget the API key");
    rig.until("the question", |r| r.has("Forget the API key?"));
    rig.press("Cancel");
    rig.until("the question to go", |r| !r.has("Forget the API key?"));
    assert!(status(&rig).1);
    rig.press("Forget the API key");
    rig.until("the question", |r| r.has("Forget the API key?"));
    rig.press("Forget");
    rig.until("the key to go", |r| !status(r).1 && key_field(r));
    // A new key test result waits for a new key, and the switch waits for one.
    assert_eq!(page(&rig).get_result(), "");
    assert_eq!(
        rig.one("Test key", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(page(&rig).get_line(), "Finish setup");
    assert!(switched_on(&rig), "forgetting the key keeps the switch");

    rig.press_when_enabled("Forget the client ID");
    rig.until("the question", |r| r.has("Forget the client ID?"));
    rig.press("Forget");
    rig.until("the client ID to go", |r| {
        status(r).0.is_none() && page(r).get_client_id().is_empty()
    });

    // The switch goes off and stays off.
    flip(&rig);
    rig.until("off", |r| !switched_on(r) && !page(r).get_enabled());
    assert_eq!(page(&rig).get_line(), ABOUT);

    // The portal opens in the browser through the window's link helper.
    rig.press("Get a client ID and API key from Brandfetch");
    assert_eq!(
        *opened.borrow(),
        ["https://developers.brandfetch.com/dashboard/keys"]
    );
    assert_no_key(&rig);
}

#[test]
fn turning_it_on_from_the_list_before_setup_opens_its_page() {
    let rig = Rig::start(960.0);
    open_list(&rig);
    rig.until("the settings to be read", |r| page(r).get_loaded());
    flip(&rig);
    rig.until("its page, on and waiting", |r| {
        page_id(r) == "brandfetch" && switched_on(r) && page(r).get_line() == "Finish setup"
    });
    assert_eq!(page(&rig).get_tone(), "wait");
}

#[test]
fn a_change_made_elsewhere_shows_when_the_page_opens() {
    let rig = Rig::start(960.0);
    open(&rig);
    assert!(key_field(&rig));
    // Another window saves both values.
    let brandfetch = rig.handle().brandfetch().clone();
    brandfetch.save_client_id(CLIENT_ID.into()).unwrap();
    brandfetch.save_key(ApiKey::from(KEY)).unwrap();
    rig.press("Integrations");
    rig.until("the list", |r| page_id(r).is_empty());
    rig.press("Open Brandfetch logos");
    rig.until("the saved values", |r| {
        r.has("API key: Saved") && page(r).get_client_id() == CLIENT_ID
    });
    assert_no_key(&rig);
}

#[test]
fn at_the_largest_text_size_the_page_fits_the_narrowest_window() {
    let rig = Rig::start_with(500.0, |handle| {
        handle
            .brandfetch()
            .save_client_id(CLIENT_ID.into())
            .unwrap();
        handle.brandfetch().save_key(ApiKey::from(KEY)).unwrap();
    });
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(500.0, 12000.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    open(&rig);
    rig.until("Saved", |r| r.has("API key: Saved"));
    rig.press_when_enabled("Test key");
    rig.until("the result", |r| {
        page(r).get_result() == "Brandfetch accepted the key."
    });
    super::integrations::fits(&rig, "Brandfetch");

    rig.press_when_enabled("Forget the API key");
    rig.until("the question", |r| r.has("Forget the API key?"));
    super::integrations::fits(&rig, "Brandfetch forgetting its key");
    rig.press("Cancel");

    rig.press("Replace the API key");
    rig.until("the key field", |r| key_field(r));
    type_in(&rig, "Client ID", "not a client id");
    rig.press_when_enabled("Save the client ID");
    rig.until("the problem", |r| !page(r).get_notice().is_empty());
    super::integrations::fits(&rig, "Brandfetch replacing its key");
}
