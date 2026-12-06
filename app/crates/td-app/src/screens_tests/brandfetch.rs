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
    let status = rig.handle().brandfetch().status().unwrap();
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
    rig.go(Page::Plugins, "");
    rig.until("the Plugins list", |r| r.has("Brandfetch"));
}

const SWITCH: &str = "Brandfetch on";

fn open(rig: &Rig) {
    open_list(rig);
    open_page(rig);
}

/// Opens the page from its row in the list.
fn open_page(rig: &Rig) {
    rig.press("Brandfetch");
    // Opening reads the settings again; the fields take input once that's done.
    rig.until("the page with its settings read", |r| {
        page_id(r) == "brandfetch" && page(r).get_loaded() && !page(r).get_busy() && r.has("Keys")
    });
}

/// Flips the switch once it takes input: it is disabled while an operation runs.
fn flip(rig: &Rig) {
    rig.until("the switch to be enabled", |r| {
        r.one(SWITCH, AccessibleRole::Switch).accessible_enabled() == Some(true)
    });
    rig.one(SWITCH, AccessibleRole::Switch)
        .invoke_accessible_default_action();
}

fn back(rig: &Rig) {
    rig.press("Back to Plugins");
    rig.until("the list", |r| page_id(r).is_empty() && r.has("Brandfetch"));
}

/// The row's status in the list, as a screen reader hears it.
fn row_status(rig: &Rig) -> String {
    rig.app
        .ui
        .root_element()
        .query_descendants()
        .match_predicate(|e| {
            e.accessible_role() == Some(AccessibleRole::Text)
                && e.accessible_label()
                    .is_some_and(|l| l.starts_with("Brandfetch: "))
        })
        .find_first()
        .and_then(|e| e.accessible_label())
        .unwrap_or_default()
        .into()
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

/// None of the `Brandfetch` global's string properties listed here carries the key, and no
/// element's accessible label, value, description or placeholder does. A field's own text isn't
/// reachable this way; the tests show the key's field is gone, or starts empty, instead.
fn assert_no_key(rig: &Rig) {
    let global = page(rig);
    for text in [
        global.get_line(),
        global.get_status(),
        global.get_tone(),
        global.get_client_id(),
        global.get_keychain(),
        global.get_logos(),
        global.get_refresh_result(),
        global.get_refresh_notice(),
        global.get_result(),
        global.get_result_tone(),
        global.get_page_notice(),
        global.get_switch_notice(),
        global.get_client_id_notice(),
        global.get_key_notice(),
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
    assert!(!rig.has("Test key"), "nothing to test yet");
    assert!(rig.has("No Brandfetch logos yet"));
    assert_eq!(
        rig.one("Refresh logos", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    // The terms and the hard limit sit behind the Keys card's ⓘ.
    assert_eq!(
        rig.one("About Brandfetch keys", AccessibleRole::Button)
            .accessible_description()
            .unwrap(),
        "You use your own Brandfetch account. A free one allows 100 requests in total."
    );
    assert!(
        rig.one("About API key", AccessibleRole::Button)
            .accessible_description()
            .unwrap()
            .starts_with("Stored in ")
    );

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
    rig.press_when_enabled("Save keys");
    rig.until("the problem", |r| {
        r.text_containing("That doesn't look like a client ID.")
    });
    assert!(page(&rig).get_client_id_notice().contains("client ID"));
    assert_eq!(status(&rig).0.as_deref(), Some(CLIENT_ID));
    // Typing the saved one back leaves nothing for Save keys.
    type_in(&rig, "Client ID", CLIENT_ID);

    // The key: its words never reach the accessibility tree, and once saved the field goes.
    type_in(&rig, "API key", KEY);
    assert_eq!(
        rig.one("API key", AccessibleRole::TextInput)
            .accessible_value()
            .unwrap(),
        ""
    );
    assert_no_key(&rig);
    rig.press_when_enabled("Save keys");
    rig.until("the key to save", |r| {
        status(r).1 && r.has("API key: Saved") && !key_field(r)
    });
    assert_eq!(page(&rig).get_key_notice(), "");
    assert_no_key(&rig);

    rig.press_when_enabled("Refresh logos");
    assert_eq!(
        rig.one("Refresh logos", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "one refresh at a time"
    );
    rig.until("no picked logos to refresh", |r| {
        r.has("No logos to refresh.")
    });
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
    // Off and on again keep both values.
    flip(&rig);
    rig.until("off", |r| !switched_on(r) && !page(r).get_enabled());
    flip(&rig);
    rig.until("on again", |r| switched_on(r) && page(r).get_enabled());
    assert_eq!(status(&rig), (Some(CLIENT_ID.into()), true));
    assert!(rig.has("API key: Saved"));

    // Replace shows an empty field; keeping the saved one puts "Saved" back. The switch's
    // operation publishes its view before the page takes input again, so wait for Replace.
    rig.press_when_enabled("Replace the API key");
    rig.until("the key field", |r| {
        key_field(r) && !r.has("API key: Saved")
    });
    assert_eq!(
        rig.one("Save keys", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "a new field starts empty"
    );
    rig.press("Keep the saved API key");
    rig.until("Saved", |r| r.has("API key: Saved"));

    // A replacement that isn't a key is refused and stays in its field. Keeping the saved one
    // then drops that draft and its problem, and the saved key stays.
    rig.press_when_enabled("Replace the API key");
    rig.until("the key field", key_field);
    type_in(&rig, "API key", "not a key");
    rig.press_when_enabled("Save keys");
    rig.until("the problem", |r| {
        page(r)
            .get_key_notice()
            .contains("doesn't look like an API key")
    });
    assert!(key_field(&rig), "the draft stays to be corrected");
    rig.press_when_enabled("Keep the saved API key");
    rig.until("Saved", |r| {
        r.has("API key: Saved") && page(r).get_key_notice().is_empty()
    });
    assert!(status(&rig).1);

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
    assert!(!rig.has("Test key"));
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
    rig.press("Get keys from Brandfetch");
    assert_eq!(
        *opened.borrow(),
        ["https://developers.brandfetch.com/dashboard/keys"]
    );
    assert_no_key(&rig);
}

#[test]
fn set_up_in_the_list_opens_its_page_and_on_before_setup_waits() {
    let rig = Rig::start(960.0);
    open_list(&rig);
    rig.until("the settings to be read", |r| page(r).get_loaded());
    // Without its keys the row offers setup instead of a status.
    assert_eq!(row_status(&rig), "");
    rig.press("Set up Brandfetch");
    rig.until("its page", |r| {
        page_id(r) == "brandfetch" && r.has("Keys") && !page(r).get_busy()
    });
    assert_eq!(rig.app.ui.get_sub(), "plugin:brandfetch");
    assert!(rig.has("Not set up"));
    flip(&rig);
    rig.until("on and waiting", |r| {
        switched_on(r) && page(r).get_line() == "Finish setup"
    });
    assert_eq!(page(&rig).get_tone(), "wait");
}

fn reopen(rig: &Rig) {
    back(rig);
    open_page(rig);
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
    reopen(&rig);
    rig.until("the saved values", |r| {
        r.has("API key: Saved") && page(r).get_client_id() == CLIENT_ID
    });
    assert_no_key(&rig);

    // A test result belongs to the key it tested: reopening keeps it while that key stays...
    rig.press_when_enabled("Test key");
    rig.until("the result", |r| {
        page(r).get_result() == "Brandfetch accepted the key."
    });
    reopen(&rig);
    assert_eq!(page(&rig).get_result(), "Brandfetch accepted the key.");
    // ...and drops it once another window replaces or forgets the key.
    brandfetch
        .save_key(ApiKey::from("fixture-other-value"))
        .unwrap();
    reopen(&rig);
    assert!(rig.has("API key: Saved"));
    assert_eq!(page(&rig).get_result(), "");
    rig.press_when_enabled("Test key");
    rig.until("the result", |r| !page(r).get_result().is_empty());
    brandfetch.forget_key().unwrap();
    reopen(&rig);
    assert!(key_field(&rig));
    assert_eq!(page(&rig).get_result(), "");
}

/// Opening the page reads its settings again. The page takes no input from the moment it
/// starts, before the session's worker says it's busy, and a change sent in that gap keeps its
/// problem: the session publishes outcomes in the order it ran them.
#[test]
fn a_change_sent_while_the_page_reloads_keeps_its_problem() {
    use td_companion::checkpoints::Checkpoint;
    let rig = Rig::start(960.0);
    open(&rig);
    back(&rig);
    let points = rig.handle().checkpoints().clone();
    points.hold_once(Checkpoint::BrandfetchOperation);
    // Lets the held worker go if an assertion fails, so the Companion can still shut down.
    struct Release(td_companion::checkpoints::Checkpoints);
    impl Drop for Release {
        fn drop(&mut self) {
            self.0.release(Checkpoint::BrandfetchOperation, false);
        }
    }
    let _release = Release(points.clone());
    rig.press("Brandfetch");
    rig.until("the reload to wait", |_| {
        points.waiting(Checkpoint::BrandfetchOperation)
    });
    // The worker waits before it publishes busy, yet nothing on the page takes input.
    assert!(page(&rig).get_busy());
    for label in ["Client ID", "API key"] {
        assert_eq!(
            rig.one(label, AccessibleRole::TextInput)
                .accessible_enabled(),
            Some(false),
            "{label}"
        );
    }
    assert_eq!(
        rig.one(SWITCH, AccessibleRole::Switch).accessible_enabled(),
        Some(false)
    );
    // A Save that got through anyway queues behind the reload, and its problem survives it.
    page(&rig).invoke_save_client_id("not a client id".into());
    points.release(Checkpoint::BrandfetchOperation, false);
    rig.until("the problem, with nothing busy", |r| {
        !page(r).get_busy() && page(r).get_client_id_notice().contains("client ID")
    });
    for _ in 0..5 {
        rig.screens.refresh();
    }
    assert!(page(&rig).get_client_id_notice().contains("client ID"));
}

fn damage_settings(rig: &Rig) {
    let dirs = Dirs {
        config: rig.dir.path().join("config"),
    };
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.app_settings(), "{bad").unwrap();
}

/// The replacement is stored before the settings are read back. When that read fails, the page
/// says so on its own and shows the key as saved: the draft goes, as nothing is left to keep.
#[test]
fn a_replacement_stored_before_a_failed_read_leaves_no_draft() {
    let rig = Rig::start_with(960.0, |handle| {
        handle
            .brandfetch()
            .save_client_id(CLIENT_ID.into())
            .unwrap();
        handle
            .brandfetch()
            .save_key(ApiKey::from("fixture-first-value"))
            .unwrap();
    });
    open(&rig);
    rig.press_when_enabled("Replace the API key");
    rig.until("the key field", key_field);
    damage_settings(&rig);
    type_in(&rig, "API key", KEY);
    rig.press_when_enabled("Save keys");
    rig.until("Saved, with the read problem", |r| {
        r.has("API key: Saved") && !key_field(r) && !page(r).get_page_notice().is_empty()
    });
    assert!(
        page(&rig)
            .get_page_notice()
            .starts_with("Couldn't read the Brandfetch settings.")
    );
    assert_eq!(page(&rig).get_key_notice(), "");
    assert!(!rig.has("Keep the saved API key"));
    assert!(status(&rig).1);
    assert_no_key(&rig);
}

/// With both values saved and the preferences unwritable, a flip fails. The page says so, the
/// row in the list says so too, and the page still does after it opens again, until the next flip.
#[test]
fn a_switch_that_cannot_be_written_says_so_in_the_list_and_on_the_page() {
    let rig = Rig::start_with(960.0, |handle| {
        handle
            .brandfetch()
            .save_client_id(CLIENT_ID.into())
            .unwrap();
        handle.brandfetch().save_key(ApiKey::from(KEY)).unwrap();
    });
    open_list(&rig);
    rig.until("the settings to be read", |r| {
        page(r).get_loaded() && page(r).get_ready()
    });
    assert_eq!(row_status(&rig), "Brandfetch: Off");
    open_page(&rig);
    damage_settings(&rig);
    flip(&rig);
    rig.until("the problem", |r| {
        page(r).get_tone() == "bad" && !page(r).get_busy()
    });
    let line = page(&rig).get_line();
    assert!(line.starts_with("Couldn't save the Brandfetch settings."));
    assert_eq!(page(&rig).get_switch_notice(), line);
    assert!(rig.text_containing(&line));
    assert!(
        !rig.one(SWITCH, AccessibleRole::Switch)
            .accessible_checked()
            .unwrap()
    );

    back(&rig);
    assert_eq!(row_status(&rig), format!("Brandfetch: Problem. {line}"));
    open_page(&rig);
    assert_eq!(page(&rig).get_switch_notice(), line);
    assert!(rig.text_containing(&line));

    let dirs = Dirs {
        config: rig.dir.path().join("config"),
    };
    std::fs::remove_file(dirs.app_settings()).unwrap();
    flip(&rig);
    rig.until("the retry to turn the switch on", |r| {
        !page(r).get_busy() && page(r).get_enabled()
    });
    assert!(switched_on(&rig));
    assert_eq!(
        rig.one(SWITCH, AccessibleRole::Switch).accessible_checked(),
        Some(true)
    );
    assert_eq!(page(&rig).get_switch_notice(), "");
    assert_eq!(page(&rig).get_page_notice(), "");
    back(&rig);
    assert_ne!(page(&rig).get_tone(), "bad");
    assert_eq!(row_status(&rig), "Brandfetch: On");
    assert!(!rig.text_containing(&line));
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

    rig.press_when_enabled("Replace the API key");
    rig.until("the key field", key_field);
    type_in(&rig, "Client ID", "not a client id");
    rig.press_when_enabled("Save keys");
    rig.until("the problem", |r| {
        !page(r).get_client_id_notice().is_empty()
    });
    super::integrations::fits(&rig, "Brandfetch replacing its key");
}
