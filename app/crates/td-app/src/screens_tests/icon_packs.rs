//! The Icon packs page end to end against a fake pack registry: a download with its steps and a
//! remove, the stored switch, a failed download with Retry, and Import from a file through the
//! test's own file dialog.
use super::*;
use crate::IconPacks;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
    mpsc,
};
use td_host::{
    catalog::{Error, Fetcher},
    testing::{listed, tarball},
};

const ICONS: &[u8] = br#"{"prefix":"mono","icons":{"star":{"body":"<path d=\"M0 0h16v16z\"/>"}}}"#;

fn archive() -> Vec<u8> {
    tarball(&[("package/icons.json", ICONS)])
}

/// Serves the pack, or fails while `broken` holds, and counts the attempts.
struct Registry {
    archive: Vec<u8>,
    broken: Arc<AtomicBool>,
    attempts: Arc<AtomicUsize>,
    held_retry: Option<HeldRetry>,
}
struct HeldRetry {
    entered: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl Fetcher for Registry {
    fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
        let attempt = self.attempts.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(held) = self.held_retry.as_ref().filter(|_| attempt == 2) {
            held.entered.send(()).unwrap();
            held.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
        if self.broken.load(Ordering::SeqCst) {
            Err(Error::Fetch(format!("offline on attempt {attempt}")))
        } else {
            Ok(self.archive.clone())
        }
    }
}

/// A window offering one pack, Mono, from a registry that fails while `broken` holds.
fn with_mono(width: f32, broken: bool) -> (Rig, Arc<AtomicBool>) {
    let (rig, broken, _) = counting(width, broken, None);
    (rig, broken)
}

/// As [`with_mono`], with the number of downloads tried so far.
fn counting(
    width: f32,
    broken: bool,
    held_retry: Option<HeldRetry>,
) -> (Rig, Arc<AtomicBool>, Arc<AtomicUsize>) {
    let archive = archive();
    let broken = Arc::new(AtomicBool::new(broken));
    let attempts = Arc::new(AtomicUsize::new(0));
    let mut mono = listed("mono", &archive);
    mono.license.url = Some("https://example.com/licence".into());
    let rig = Rig::start_with_packs(
        width,
        vec![mono],
        Box::new(Registry {
            archive,
            broken: broken.clone(),
            attempts: attempts.clone(),
            held_retry,
        }),
    );
    (rig, broken, attempts)
}

fn line(rig: &Rig) -> String {
    rig.app.ui.global::<IconPacks>().get_line().into()
}

fn installed(rig: &Rig) -> Vec<String> {
    rig.runtime
        .block_on(rig.handle().icon_packs().list())
        .unwrap()
        .into_iter()
        .filter(|p| p.installed)
        .map(|p| p.prefix)
        .collect()
}

fn enabled(rig: &Rig) -> bool {
    rig.runtime
        .block_on(rig.handle().icon_packs().enabled())
        .unwrap()
}

fn disabled(rig: &Rig, label: &str) -> bool {
    !rig.one(label, AccessibleRole::Button)
        .accessible_enabled()
        .unwrap_or(true)
}

fn open_page(rig: &Rig) {
    rig.app.ui.set_page(Page::Integrations);
    rig.until("the Icon packs row", |r| r.has("Open Icon packs"));
    rig.press("Open Icon packs");
    // Opening reads the list again; the buttons wait for it.
    rig.until("the packs", |r| {
        r.has("Import a pack file") && !disabled(r, "Import a pack file")
    });
}

#[test]
fn a_pack_downloads_with_its_steps_and_is_removed_through_the_page() {
    struct Held {
        archive: Vec<u8>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Fetcher for Held {
        fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            Ok(self.archive.clone())
        }
    }
    let archive = archive();
    let (release, held) = mpsc::channel();
    let rig = Rig::start_with_packs(
        960.0,
        vec![listed("mono", &archive)],
        Box::new(Held {
            archive,
            release: Mutex::new(held),
        }),
    );
    rig.app.ui.set_page(Page::Integrations);
    rig.until("the row to read the list", |r| {
        line(r).starts_with("None installed.")
    });
    open_page(&rig);
    assert_eq!(
        rig.one("Packs", AccessibleRole::List)
            .accessible_item_count(),
        Some(1)
    );
    assert!(rig.has("Mono"));
    assert!(rig.text_containing("2 icons · 1000 B · version 1.0.0"));
    assert!(rig.has("By Someone · MIT"));

    rig.press("Download Mono");
    rig.until("the download step", |r| r.has("Mono: Downloading…"));
    assert!(
        !rig.has("Download Mono"),
        "the step takes the button's place"
    );
    assert!(
        disabled(&rig, "Import a pack file"),
        "one operation at a time"
    );

    release.send(()).unwrap();
    rig.until("Remove", |r| r.has("Remove Mono"));
    assert_eq!(installed(&rig), ["mono"]);
    assert_eq!(line(&rig), "1 installed: Mono");

    let remove = rig.one("Remove Mono", AccessibleRole::Button);
    rig.press_when_enabled("Remove Mono");
    rig.until("Download again", |r| r.has("Download Mono"));
    assert!(!remove.is_valid(), "the removed pack's button is gone");
    assert!(installed(&rig).is_empty());
    assert!(line(&rig).starts_with("None installed."));
}

#[test]
fn the_switch_is_stored_and_the_row_says_when_it_is_off() {
    let (rig, _) = with_mono(960.0, false);
    open_page(&rig);
    let switch = || rig.one("Icon packs", AccessibleRole::Switch);
    rig.until("the switch to take input", |_| {
        switch().accessible_enabled() == Some(true)
    });
    assert_eq!(switch().accessible_checked(), Some(true));
    assert!(enabled(&rig));
    // Each pack's licence link names its pack.
    rig.one("Mono licence", AccessibleRole::Button);

    switch().invoke_accessible_default_action();
    rig.until("the switch to turn off", |_| {
        switch().accessible_checked() == Some(false)
    });
    assert!(!enabled(&rig), "stored in the app preferences");
    assert!(line(&rig).starts_with("Off. None installed."));
    // Packs still download while it's off; it only hides them from the picker.
    assert!(rig.has("Download Mono"));

    rig.until("the switch to take input", |_| {
        switch().accessible_enabled() == Some(true)
    });
    switch().invoke_accessible_default_action();
    rig.until("the switch to turn on", |_| {
        switch().accessible_checked() == Some(true)
    });
    assert!(enabled(&rig));
    assert!(line(&rig).starts_with("None installed."));
}

#[test]
fn a_failed_download_shows_the_problem_and_retry_installs_it() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (rig, broken, attempts) = counting(
        960.0,
        true,
        Some(HeldRetry {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        }),
    );
    open_page(&rig);
    assert!(!rig.has("Retry"), "nothing has failed");

    rig.press("Download Mono");
    rig.until("the first failed download", |r| {
        r.has("Retry") && r.text_containing("offline on attempt 1")
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert!(rig.text_containing("Mono wasn't installed. The Icon pack didn't download"));
    assert!(installed(&rig).is_empty());

    // Wait for the second failure to render before letting the registry succeed.
    rig.press_when_enabled("Retry");
    let second_failure_rendered = |r: &Rig| {
        r.text_containing("offline on attempt 2") && r.has("Retry") && !disabled(r, "Retry")
    };
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    // The window still shows the first failure until the UI refreshes.
    let accepted_first_failure = second_failure_rendered(&rig);
    release_tx.send(()).unwrap();
    assert!(
        !accepted_first_failure,
        "the first failure must not satisfy the second wait"
    );
    rig.until("the second attempt to fail", second_failure_rendered);
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert!(rig.text_containing("Mono wasn't installed."));

    broken.store(false, Ordering::SeqCst);
    rig.press("Retry");
    rig.until("the pack to install", |r| r.has("Remove Mono"));
    assert!(!rig.has("Retry"));
    assert!(!rig.text_containing("wasn't installed"));
    assert_eq!(attempts.load(Ordering::SeqCst), 3);
    assert_eq!(installed(&rig), ["mono"]);
}

#[test]
fn a_failed_picker_enables_import_while_another_session_installs() {
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (rig, broken, _) = counting(
        960.0,
        true,
        Some(HeldRetry {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        }),
    );
    open_page(&rig);
    let service = rig.handle().icon_packs();
    assert!(rig.runtime.block_on(service.install("mono")).is_err());
    broken.store(false, Ordering::SeqCst);
    let install = rig
        .runtime
        .spawn(async move { service.install("mono").await });
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();

    let (opened_tx, opened_rx) = mpsc::channel();
    let (fail_tx, fail_rx) = mpsc::channel();
    let fail_rx = Mutex::new(fail_rx);
    rig.screens.set_pack_picker(Arc::new(move || {
        opened_tx.send(()).unwrap();
        fail_rx.lock().unwrap().recv().unwrap();
        Err("The file dialog failed.".into())
    }));
    rig.press("Import a pack file");
    opened_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    rig.until("Import to wait for the dialog", |r| {
        disabled(r, "Import a pack file")
    });
    fail_tx.send(()).unwrap();
    rig.until("Import to become available with the install held", |r| {
        !disabled(r, "Import a pack file")
    });
    assert!(!install.is_finished());
    assert!(!rig.text_containing("The file dialog failed."));
    release_tx.send(()).unwrap();
    rig.runtime.block_on(install).unwrap().unwrap();
    rig.until("the picker error to publish", |r| {
        r.text_containing("The file dialog failed.")
    });
}

#[test]
fn import_reads_the_file_the_person_chooses() {
    let (rig, _) = with_mono(960.0, false);
    open_page(&rig);
    assert!(rig.text_containing("Import an Iconify JSON file"));
    assert_eq!(
        rig.one("Your packs", AccessibleRole::List)
            .accessible_item_count(),
        Some(0)
    );

    // Cancelled: nothing changes and nothing is wrong.
    let asked = Arc::new(AtomicBool::new(false));
    let seen = asked.clone();
    rig.screens.set_pack_picker(Arc::new(move || {
        seen.store(true, Ordering::SeqCst);
        Ok(None)
    }));
    rig.press("Import a pack file");
    rig.until("the dialog", |r| {
        asked.load(Ordering::SeqCst) && !disabled(r, "Import a pack file")
    });
    assert!(!rig.has("Retry"));
    assert!(rig.text_containing("Import an Iconify JSON file"));

    // Not a pack: the problem shows, with no Retry, since the same file would fail again.
    rig.screens
        .set_pack_picker(Arc::new(|| Ok(Some(b"not json".to_vec()))));
    rig.press("Import a pack file");
    rig.until("the problem", |r| {
        r.text_containing("This isn't a usable Iconify JSON pack")
    });
    assert!(!rig.has("Retry"));

    let named = |prefix: &str, name: &str| {
        format!(
            r#"{{"prefix":"{prefix}","info":{{"name":"{name}"}},"icons":{{"star":{{"body":"<path d=\"M0 0h16v16z\"/>"}}}}}}"#
        )
        .into_bytes()
    };
    let mine = named("mine", "My Icons");
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(mine.clone()))));
    rig.press_when_enabled("Import a pack file");
    rig.until("the imported pack", |r| r.has("Remove My Icons"));
    assert_eq!(
        rig.one("Your packs", AccessibleRole::List)
            .accessible_item_count(),
        Some(1)
    );
    assert!(!rig.text_containing("usable Iconify JSON"));
    assert_eq!(installed(&rig), ["mine"]);

    // A second pack with the same name: each button names its own, by prefix.
    let yours = named("yours", "My Icons");
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(yours.clone()))));
    rig.press_when_enabled("Import a pack file");
    rig.until("both packs", |r| {
        r.has("Remove My Icons (mine)") && r.has("Remove My Icons (yours)")
    });
    assert!(!rig.has("Remove My Icons"));
    let third = named("third", "My Icons (mine)");
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(third.clone()))));
    rig.press_when_enabled("Import a pack file");
    rig.until("all three imports", |r| {
        r.one("Your packs", AccessibleRole::List)
            .accessible_item_count()
            == Some(3)
    });
    rig.one("Remove My Icons (mine)", AccessibleRole::Button);
    rig.one("Remove My Icons (yours)", AccessibleRole::Button);
    rig.one("Remove My Icons (mine) (third)", AccessibleRole::Button);
    rig.press_when_enabled("Remove My Icons (mine)");
    rig.until("the other two packs to remain", |r| {
        r.one("Your packs", AccessibleRole::List)
            .accessible_item_count()
            == Some(2)
    });
    assert_eq!(installed(&rig), ["third", "yours"]);
}

#[test]
fn an_uninstalled_pack_does_not_disambiguate_the_integrations_summary() {
    let (rig, _) = with_mono(960.0, false);
    let mine = br#"{"prefix":"mine","info":{"name":"Mono"},"icons":{"star":{"body":"<path d=\"M0 0h16v16z\"/>"}}}"#;
    open_page(&rig);
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(mine.to_vec()))));
    rig.press("Import a pack file");
    rig.until("the summary to show the imported pack", |r| {
        line(r).starts_with("1 installed:")
    });
    assert_eq!(line(&rig), "1 installed: Mono");

    rig.one("Download Mono (mono)", AccessibleRole::Button);
    rig.one("Remove Mono (mine)", AccessibleRole::Button);
}

#[test]
fn at_the_largest_text_size_the_page_fits_the_narrowest_window() {
    let (rig, _) = with_mono(500.0, true);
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
    rig.app.ui.set_page(Page::Integrations);
    rig.until("the Icon packs row", |r| r.has("Open Icon packs"));
    assert_fits(&rig, 500.0, "Integrations");
    open_page(&rig);
    rig.press("Download Mono");
    rig.until("the problem", |r| r.has("Retry"));
    assert_fits(&rig, 500.0, "Icon packs");
}

#[test]
fn at_the_largest_text_size_a_long_pack_name_stays_inside_its_row() {
    // An imported pack names itself, so its name can be one long word wider than the window.
    let archive = archive();
    let mut long = listed("mono", &archive);
    long.name = "Pictogrammers Materialdesigniconscommunityextended".into();
    let rig = Rig::start_with_packs(
        500.0,
        vec![long],
        Box::new(Registry {
            archive,
            broken: Arc::new(AtomicBool::new(false)),
            attempts: Arc::new(AtomicUsize::new(0)),
            held_retry: None,
        }),
    );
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
    open_page(&rig);
    super::integrations::fits(&rig, "Icon packs, long name");
}
