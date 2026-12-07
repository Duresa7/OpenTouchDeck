//! Icon packs end to end against a fake pack registry: each pack's tile in the Plugins list opens
//! its page, which installs it with its steps, removes it and carries the stored switch; a failed
//! install offers Retry, and Import from a file goes through the test's own file dialog.
use super::integrations::{has_tile, pick_tab, press_tile, tile, tile_state};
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

const IMPORT: &str = "Import an Icon pack file";
const SWITCH: &str = "Search Icon packs in the icon picker";

/// The Icons section's tiles: Brandfetch, then every pack.
fn icon_rows(rig: &Rig) -> Option<usize> {
    rig.one("Icons", AccessibleRole::List)
        .accessible_item_count()
}

/// The Plugins list, once the packs are read and its buttons take input.
fn open_list(rig: &Rig) {
    rig.go(Page::Plugins, "");
    rig.until("the packs in the list", |r| {
        has_tile(r, "Mono") && r.has(IMPORT) && !disabled(r, IMPORT)
    });
}

/// The Plugins list on its Icons tab: in one column the All tab shows Brandfetch alone.
fn open_icons(rig: &Rig) {
    rig.go(Page::Plugins, "");
    rig.until("the Icons tab", |r| r.has(IMPORT));
    pick_tab(rig, "Icons");
    rig.until("the packs in the list", |r| {
        has_tile(r, "Mono") && !disabled(r, IMPORT)
    });
}

/// A pack's own page, opened from its tile in the list.
fn open_pack(rig: &Rig, name: &str, prefix: &str) {
    press_tile(rig, name);
    rig.until("the pack's page", |r| {
        r.app.ui.get_sub() == format!("pack:{prefix}").as_str() && r.has("Facts")
    });
}

fn back_to_list(rig: &Rig) {
    rig.press("Back to Plugins");
    rig.until("the list", |r| {
        r.app.ui.get_sub().is_empty() && r.has(IMPORT)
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
            // The sender drops on unwind, releasing the fetch before Rig shuts down.
            let _ = self.release.lock().unwrap().recv();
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
    let release_on_unwind = release;
    open_list(&rig);
    assert!(line(&rig).starts_with("None installed."));
    // Brandfetch, then the one pack. Its tile says only its state; its page gives the facts.
    assert_eq!(icon_rows(&rig), Some(2));
    assert_eq!(tile_state(&rig, "Mono"), "Not installed");
    open_pack(&rig, "Mono", "mono");
    assert!(rig.has("Icons: 2"), "the count, on the page");
    assert!(rig.has("Size: 1000 B"), "the size, on the page");

    rig.press("Install Mono");
    rig.until("the download step", |r| {
        r.has("Installing Mono")
            && r.one("Installing Mono", AccessibleRole::Button)
                .accessible_description()
                .as_deref()
                == Some("Downloading…")
    });
    assert!(
        !rig.has("Install Mono"),
        "the step takes the button's place"
    );
    assert!(
        rig.app.ui.global::<IconPacks>().get_busy(),
        "one operation at a time"
    );

    release_on_unwind.send(()).unwrap();
    rig.until("Installed", |r| r.has("Mono: Installed"));
    assert_eq!(installed(&rig), ["mono"]);
    assert_eq!(line(&rig), "1 installed: Mono");
    back_to_list(&rig);
    assert_eq!(tile_state(&rig, "Mono"), "Installed");

    // Its page names what it is and removes it.
    open_pack(&rig, "Mono", "mono");
    assert!(rig.has("Mono: Installed"));
    assert!(rig.text_containing("Icons: "), "the pack's facts");
    assert!(rig.has("Author: Someone"));
    assert!(rig.has("Licence: MIT"));
    let remove = rig.one("Remove Mono", AccessibleRole::Button);
    rig.press("Remove Mono");
    rig.until("Install again", |r| r.has("Install Mono"));
    assert!(!remove.is_valid(), "the removed pack's button is gone");
    assert!(installed(&rig).is_empty());
    assert!(line(&rig).starts_with("None installed."));
    back_to_list(&rig);
    assert_eq!(tile_state(&rig, "Mono"), "Not installed");
}

#[test]
fn the_switch_is_stored_and_the_row_says_when_it_is_off() {
    let (rig, _) = with_mono(960.0, false);
    open_list(&rig);
    open_pack(&rig, "Mono", "mono");
    // Until the pack is installed its page has no switch to suggest it is on.
    assert!(!rig.has(SWITCH));
    rig.press("Install Mono");
    rig.until("Installed", |r| r.has("Mono: Installed") && r.has(SWITCH));
    let switch = || rig.one(SWITCH, AccessibleRole::Switch);
    rig.until("the switch to take input", |_| {
        switch().accessible_enabled() == Some(true)
    });
    assert_eq!(switch().accessible_checked(), Some(true));
    assert!(enabled(&rig));
    // Each pack's licence link names its pack.
    rig.one("Mono licence", AccessibleRole::Button);

    switch().invoke_accessible_default_action();
    rig.until("the switch to turn off", |_| {
        switch().accessible_checked() == Some(false) && switch().accessible_enabled() == Some(true)
    });
    assert!(!enabled(&rig), "stored in the app preferences");
    assert!(line(&rig).starts_with("Off. 1 installed"));
    // The pack stays installed while it's off; it only hides them from the picker.
    assert!(rig.has("Mono: Installed"));
    assert!(!disabled(&rig, "Remove Mono"));

    rig.until("the switch to take input", |_| {
        switch().accessible_enabled() == Some(true)
    });
    switch().invoke_accessible_default_action();
    rig.until("the switch to turn on", |_| {
        switch().accessible_checked() == Some(true)
    });
    assert!(enabled(&rig));
    assert!(line(&rig).starts_with("1 installed"));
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
    open_list(&rig);
    open_pack(&rig, "Mono", "mono");
    assert!(!rig.has("Retry"), "nothing has failed");

    rig.press("Install Mono");
    rig.until("the first failed download", |r| {
        r.has("Retry") && r.text_containing("offline on attempt 1")
    });
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert!(rig.text_containing("Mono wasn't installed. The Icon pack didn't download"));
    assert!(installed(&rig).is_empty());

    // Wait for the second failure to render before letting the registry succeed.
    rig.press("Retry");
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

    // The list shows the same problem and its Retry.
    back_to_list(&rig);
    assert!(rig.text_containing("Mono wasn't installed."));
    broken.store(false, Ordering::SeqCst);
    rig.press("Retry");
    rig.until("the pack to install", |r| {
        tile_state(r, "Mono") == "Installed"
    });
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
    open_list(&rig);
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
    rig.press(IMPORT);
    opened_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    rig.until("Import to wait for the dialog", |r| disabled(r, IMPORT));
    fail_tx.send(()).unwrap();
    rig.until("Import to become available with the install held", |r| {
        !disabled(r, IMPORT)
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
    open_list(&rig);
    // Brandfetch and Mono.
    assert_eq!(icon_rows(&rig), Some(2));

    // Cancelled: nothing changes and nothing is wrong.
    let (cancel, waiting) = mpsc::channel::<()>();
    let waiting = Mutex::new(waiting);
    rig.screens.set_pack_picker(Arc::new(move || {
        let _ = waiting.lock().unwrap().recv();
        Ok(None)
    }));
    rig.press(IMPORT);
    rig.until("Import to wait for the dialog", |r| disabled(r, IMPORT));
    drop(cancel);
    rig.until("Import to be enabled after cancellation", |r| {
        !disabled(r, IMPORT)
    });
    assert!(!rig.has("Retry"));
    assert_eq!(icon_rows(&rig), Some(2));

    // Not a pack: the problem shows, with no Retry, since the same file would fail again.
    rig.screens
        .set_pack_picker(Arc::new(|| Ok(Some(b"not json".to_vec()))));
    rig.press(IMPORT);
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
    rig.press(IMPORT);
    // An imported pack keeps its whole name.
    rig.until("the imported pack", |r| {
        has_tile(r, "My Icons") && tile_state(r, "My Icons") == "Installed"
    });
    assert_eq!(icon_rows(&rig), Some(3));
    assert!(!rig.text_containing("usable Iconify JSON"));
    assert_eq!(installed(&rig), ["mine"]);

    // A second pack with the same name: each row names its own, by prefix.
    let yours = named("yours", "My Icons");
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(yours.clone()))));
    rig.press(IMPORT);
    rig.until("both packs", |r| {
        has_tile(r, "My Icons (mine)") && has_tile(r, "My Icons (yours)")
    });
    assert_eq!(tile_state(&rig, "My Icons (mine)"), "Installed");
    assert_eq!(tile_state(&rig, "My Icons (yours)"), "Installed");
    assert!(!has_tile(&rig, "My Icons"));
    let third = named("third", "My Icons (mine)");
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(third.clone()))));
    rig.press(IMPORT);
    rig.until("all three imports", |r| icon_rows(r) == Some(5));
    tile(&rig, "My Icons (mine)");
    tile(&rig, "My Icons (yours)");
    tile(&rig, "My Icons (mine) (third)");

    // Its page removes the one it names.
    open_pack(&rig, "My Icons (mine)", "mine");
    rig.press("Remove My Icons (mine)");
    rig.until("the pack to go", |r| installed(r) == ["third", "yours"]);
    // The removed import has no page left: the trail leaves it for the list.
    rig.until("the list", |r| r.has(IMPORT));
    rig.until("the other two packs to remain", |r| icon_rows(r) == Some(4));
    // With no clash left, each shows its own name again: the third is "My Icons (mine)".
    rig.until("their own names", |r| {
        has_tile(r, "My Icons")
            && !has_tile(r, "My Icons (yours)")
            && !has_tile(r, "My Icons (mine) (third)")
    });
    tile(&rig, "My Icons (mine)");
}

#[test]
fn an_uninstalled_pack_does_not_disambiguate_the_integrations_summary() {
    let (rig, _) = with_mono(960.0, false);
    let mine = br#"{"prefix":"mine","info":{"name":"Mono"},"icons":{"star":{"body":"<path d=\"M0 0h16v16z\"/>"}}}"#;
    open_list(&rig);
    rig.screens
        .set_pack_picker(Arc::new(move || Ok(Some(mine.to_vec()))));
    rig.press(IMPORT);
    rig.until("the summary to show the imported pack", |r| {
        line(r).starts_with("1 installed:")
    });
    assert_eq!(line(&rig), "1 installed: Mono");

    // The tiles tell the two apart.
    rig.until("both tiles", |r| has_tile(r, "Mono (mono)"));
    assert_eq!(tile_state(&rig, "Mono (mono)"), "Not installed");
    assert_eq!(tile_state(&rig, "Mono (mine)"), "Installed");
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
    open_icons(&rig);
    assert_fits(&rig, 500.0, "Plugins");
    open_pack(&rig, "Mono", "mono");
    rig.press("Install Mono");
    rig.until("the problem", |r| r.has("Retry"));
    assert_fits(&rig, 500.0, "Mono");
}

#[test]
fn at_the_largest_text_size_a_short_pack_header_and_its_facts_stay_inline() {
    let (rig, _) = with_mono(1280.0, false);
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(1280.0, 12000.0));
    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    open_list(&rig);
    open_pack(&rig, "Mono", "mono");
    let middle = |e: &ElementHandle| e.absolute_position().y + e.size().height / 2.0;
    let span = |e: &ElementHandle| {
        let y = e.absolute_position().y;
        y..y + e.size().height
    };
    // Install sits beside the name, not on a row of its own.
    let title = rig.one("Mono", AccessibleRole::Text);
    let install = rig.one("Install Mono", AccessibleRole::Button);
    assert!(
        span(&title).contains(&middle(&install)),
        "Install beside the name: {:?} vs {}",
        span(&title),
        middle(&install)
    );
    assert!(install.absolute_position().x > title.absolute_position().x);
    // The facts stand in one row: Licence, Icons and Size side by side.
    let licence = rig.one("Mono licence", AccessibleRole::Button);
    let icons = rig.one("Icons: 2", AccessibleRole::Text);
    let size = rig.one("Size: 1000 B", AccessibleRole::Text);
    assert!(licence.absolute_position().x < icons.absolute_position().x);
    assert!(icons.absolute_position().x < size.absolute_position().x);
    assert!((icons.absolute_position().y - size.absolute_position().y).abs() < 0.5);
    assert_fits(&rig, 1280.0, "Mono at 2.25");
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
    let name = "Pictogrammers Materialdesigniconscommunityextended";
    rig.go(Page::Plugins, "");
    rig.until("the list", |r| r.has(IMPORT));
    pick_tab(&rig, "Icons");
    rig.until("the pack's tile", |r| has_tile(r, name));
    super::integrations::fits(&rig, "Plugins, long name");
    open_pack(&rig, name, "mono");
    super::integrations::fits(&rig, "Icon pack, long name");
}

#[test]
fn an_installed_pack_shows_its_own_sample_icons() {
    use slint::Model;
    let archive = archive();
    let mut mono = listed("mono", &archive);
    // A sample the pack doesn't hold is skipped.
    mono.samples = vec!["star".into(), "missing".into()];
    let rig = Rig::start_with_packs(
        960.0,
        vec![mono],
        Box::new(Registry {
            archive,
            broken: Arc::default(),
            attempts: Arc::default(),
            held_retry: None,
        }),
    );
    let samples = |r: &Rig| {
        r.app
            .ui
            .global::<IconPacks>()
            .get_curated_meta()
            .row_data(0)
            .map(|meta| {
                (
                    meta.mono,
                    meta.samples
                        .iter()
                        .map(|image| image.size().width)
                        .collect::<Vec<_>>(),
                )
            })
    };
    open_list(&rig);
    assert_eq!(
        samples(&rig).map(|(_, sizes)| sizes),
        Some(vec![]),
        "nothing to draw before the install: the tile keeps the stand-in"
    );

    open_pack(&rig, "Mono", "mono");
    rig.press("Install Mono");
    rig.until("the pack's own icon", |r| {
        samples(r).is_some_and(|(_, sizes)| !sizes.is_empty())
    });
    assert_eq!(
        samples(&rig),
        Some((true, vec![96])),
        "one drawn sample, inked in the theme's colour"
    );

    rig.press("Remove Mono");
    rig.until("the samples to go with the pack", |r| {
        r.has("Install Mono") && samples(r).is_some_and(|(_, sizes)| sizes.is_empty())
    });
}
