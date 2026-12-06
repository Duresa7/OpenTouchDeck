use td_companion::{
    icon_packs::{IconPacksSession, IconPacksView},
    testing::TestCompanion,
};
use td_host::{
    catalog::{Error, Fetcher},
    testing::{listed, tarball},
};

const ICONS: &[u8] = br#"{"prefix":"mono","icons":{"star":{"body":"<path d=\"M0 0h16v16z\"/>"}}}"#;

#[test]
fn the_view_can_be_constructed_with_its_original_public_fields() {
    let view = IconPacksView {
        packs: Vec::new(),
        enabled: Some(true),
        loaded: true,
        busy: false,
        stage: None,
        error: None,
        installing: None,
        picking: false,
        retry: None,
    };
    assert!(view.loaded && view.retry.is_none());
}

struct Registry(Vec<u8>);
impl Fetcher for Registry {
    fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
        Ok(self.0.clone())
    }
}
async fn start() -> TestCompanion {
    let archive = tarball(&[("package/icons.json", ICONS)]);
    TestCompanion::start_with_packs(vec![listed("mono", &archive)], Box::new(Registry(archive)))
        .await
}
#[tokio::test]
async fn session_installs_and_publishes_the_list() {
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    let view = session.subscribe();
    session.load().await.unwrap();
    assert!(!view.borrow().packs[0].installed);
    session.install("mono").await.unwrap();
    assert!(view.borrow().packs[0].installed);
    assert!(!view.borrow().busy);
    assert!(view.borrow().error.is_none());
}

#[tokio::test]
async fn session_repeated_failure_and_retry_report_each_outcome() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct Repairable {
        good: Vec<u8>,
        broken: Arc<AtomicBool>,
    }
    impl Fetcher for Repairable {
        fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
            Ok(if self.broken.load(Ordering::SeqCst) {
                vec![0]
            } else {
                self.good.clone()
            })
        }
    }
    let archive = tarball(&[("package/icons.json", ICONS)]);
    let broken = Arc::new(AtomicBool::new(true));
    let td = TestCompanion::start_with_packs(
        vec![listed("mono", &archive)],
        Box::new(Repairable {
            good: archive,
            broken: broken.clone(),
        }),
    )
    .await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    for _ in 0..2 {
        assert!(session.install("mono").await.is_err());
        assert!(session.view().error.is_some());
        assert!(!session.view().packs[0].installed);
        assert!(!session.view().busy);
    }
    broken.store(false, Ordering::SeqCst);
    session.install("mono").await.unwrap();
    assert!(session.view().packs[0].installed);
    assert!(session.view().error.is_none());
}

#[tokio::test]
async fn session_removes_an_installed_pack() {
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    session.install("mono").await.unwrap();
    session.remove("mono").await.unwrap();
    assert!(!session.view().packs[0].installed);
    assert!(session.remove("mono").await.is_err());
}

#[tokio::test]
async fn session_imports_iconify_and_reports_invalid_files() {
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    assert!(session.import(b"invalid".to_vec()).await.is_err());
    let bytes = String::from_utf8(ICONS.to_vec())
        .unwrap()
        .replace("mono", "mine")
        .into_bytes();
    let pack = session.import(bytes).await.unwrap();
    assert_eq!(pack.origin, td_host::packs::PackOrigin::Imported);
    assert!(
        session
            .view()
            .packs
            .iter()
            .any(|p| p.prefix == "mine" && p.installed)
    );
    assert!(session.view().error.is_none());
}

#[tokio::test]
async fn session_switch_persists_without_removing_packs() {
    let td = start().await;
    let service = td.handle().icon_packs();
    let session = IconPacksSession::new(service.clone());
    session.load().await.unwrap();
    assert_eq!(session.view().enabled, Some(true));
    session.install("mono").await.unwrap();
    let (off, on) = tokio::join!(session.set_enabled(false), session.set_enabled(true));
    off.unwrap();
    on.unwrap();
    assert_eq!(session.view().enabled, Some(true));
    session.set_enabled(false).await.unwrap();
    let reopened = IconPacksSession::new(service);
    reopened.load().await.unwrap();
    assert_eq!(reopened.view().enabled, Some(false));
    assert!(reopened.view().packs[0].installed);
}

#[tokio::test]
async fn held_download_keeps_the_caller_responsive_and_finishes_after_awaiter_drops() {
    use std::sync::{Mutex, mpsc};
    use std::time::Duration;
    struct Held {
        archive: Vec<u8>,
        entered: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
        release: Mutex<mpsc::Receiver<()>>,
    }
    impl Fetcher for Held {
        fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
            self.entered
                .lock()
                .unwrap()
                .take()
                .unwrap()
                .send(())
                .unwrap();
            self.release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            Ok(self.archive.clone())
        }
    }
    let archive = tarball(&[("package/icons.json", ICONS)]);
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let td = TestCompanion::start_with_packs(
        vec![listed("mono", &archive)],
        Box::new(Held {
            archive,
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(release_rx),
        }),
    )
    .await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    let installer = session.clone();
    let task = tokio::spawn(async move { installer.install("mono").await });
    tokio::time::timeout(Duration::from_secs(5), entered_rx)
        .await
        .unwrap()
        .unwrap();
    assert!(session.view().busy);
    assert_eq!(
        session.view().stage,
        Some(td_host::packs::PackStage::Download)
    );
    assert_eq!(session.view().installing.as_deref(), Some("mono"));
    task.abort();
    let _ = task.await;
    let off = session.set_enabled(false);
    let on = session.set_enabled(true);
    tokio::pin!(off, on);
    assert!(futures_util::poll!(&mut off).is_pending());
    assert!(futures_util::poll!(&mut on).is_pending());
    release_tx.send(()).unwrap();
    off.await.unwrap();
    on.await.unwrap();
    assert_eq!(session.view().enabled, Some(true));
    // This queues behind the worker, including its final publication.
    session.remove("mono").await.unwrap();
    assert!(!session.view().busy);
    assert!(!session.view().packs[0].installed);
}

#[tokio::test]
async fn retry_repeats_the_failed_install_and_clears_once_it_works() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use td_companion::icon_packs::Retry;
    struct Flaky {
        good: Vec<u8>,
        broken: Arc<AtomicBool>,
    }
    impl Fetcher for Flaky {
        fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
            if self.broken.load(Ordering::SeqCst) {
                Err(Error::Fetch("offline".into()))
            } else {
                Ok(self.good.clone())
            }
        }
    }
    let archive = tarball(&[("package/icons.json", ICONS)]);
    let broken = Arc::new(AtomicBool::new(true));
    let td = TestCompanion::start_with_packs(
        vec![listed("mono", &archive)],
        Box::new(Flaky {
            good: archive,
            broken: broken.clone(),
        }),
    )
    .await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    assert!(session.retry().await.is_none(), "nothing failed yet");
    session.load().await.unwrap();
    assert_eq!(session.view().retry, None);

    assert!(session.install("mono").await.is_err());
    let view = session.view();
    assert_eq!(view.retry, Some(Retry::Install("mono".into())));
    assert_eq!(view.installing, None);
    assert!(view.error.is_some());

    // Still failing: Retry is offered again.
    assert!(session.retry().await.unwrap().is_err());
    assert_eq!(session.view().retry, Some(Retry::Install("mono".into())));

    broken.store(false, Ordering::SeqCst);
    session.retry().await.unwrap().unwrap();
    let view = session.view();
    assert!(view.packs[0].installed);
    assert!(view.error.is_none());
    assert_eq!(view.retry, None);
    assert!(session.retry().await.is_none());
}

#[tokio::test]
async fn a_failed_remove_can_be_retried_but_a_failed_import_cannot() {
    use td_companion::icon_packs::Retry;
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    assert!(session.remove("mono").await.is_err(), "not installed");
    assert_eq!(session.view().retry, Some(Retry::Remove("mono".into())));
    assert!(
        session.retry().await.unwrap().is_err(),
        "the installed set is unchanged"
    );
    assert!(session.import(b"invalid".to_vec()).await.is_err());
    assert!(session.view().error.is_some());
    assert_eq!(session.view().retry, None, "the same file would fail again");
}

#[tokio::test]
async fn import_file_picks_on_a_worker_and_reports_cancel_and_dialog_failures() {
    use std::sync::Arc;
    use td_companion::icon_packs::{Error as PacksError, Picker};
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());

    let cancel: Picker = Arc::new(|| Ok(None));
    assert!(session.import_file(cancel).await.unwrap().is_none());
    let view = session.view();
    assert!(view.error.is_none() && !view.picking && !view.busy);

    let broken: Picker = Arc::new(|| Err("Could not open the native dialog.".into()));
    assert!(session.import_file(broken).await.is_err());
    let view = session.view();
    assert!(!view.picking);
    assert!(matches!(
        view.error.as_deref(),
        Some(PacksError::File(text)) if text == "Could not open the native dialog."
    ));
    assert_eq!(view.retry, None);

    // The dialog is open while the picker runs; the import follows once it returns.
    let (opened_tx, opened_rx) = std::sync::mpsc::channel();
    let (choose_tx, choose_rx) = std::sync::mpsc::channel::<()>();
    let choose_rx = std::sync::Mutex::new(choose_rx);
    let mine = String::from_utf8(ICONS.to_vec())
        .unwrap()
        .replace("mono", "mine")
        .into_bytes();
    let file: Picker = Arc::new(move || {
        opened_tx.send(()).unwrap();
        choose_rx.lock().unwrap().recv().unwrap();
        Ok(Some(mine.clone()))
    });
    let importer = session.clone();
    let task = tokio::spawn(async move { importer.import_file(file).await });
    tokio::task::spawn_blocking(move || opened_rx.recv().unwrap())
        .await
        .unwrap();
    assert!(session.view().picking);
    assert!(
        !session.view().busy,
        "nothing is held while the dialog is open"
    );
    choose_tx.send(()).unwrap();
    let pack = task.await.unwrap().unwrap().unwrap();
    assert_eq!(pack.prefix, "mine");
    let view = session.view();
    assert!(!view.picking && view.error.is_none());
    assert!(view.packs.iter().any(|p| p.prefix == "mine" && p.installed));
}

/// A registry that tells the test when a download starts, then answers as the test says: the
/// pack, or a failure.
struct Gated {
    archive: Vec<u8>,
    entered: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
    answer: std::sync::Mutex<std::sync::mpsc::Receiver<bool>>,
}
impl Fetcher for Gated {
    fn fetch(&self, _: &str) -> Result<Vec<u8>, Error> {
        // Nobody may be waiting for a later download to start.
        let _ = self.entered.lock().unwrap().send(());
        let ok = self
            .answer
            .lock()
            .unwrap()
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        if ok {
            Ok(self.archive.clone())
        } else {
            Err(Error::Fetch("offline".into()))
        }
    }
}
/// A Companion offering Mono through [`Gated`]: wait on the first channel for a download to
/// start, and send its answer on the second.
async fn gated() -> (
    TestCompanion,
    std::sync::mpsc::Receiver<()>,
    std::sync::mpsc::Sender<bool>,
) {
    let archive = tarball(&[("package/icons.json", ICONS)]);
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    let (answer_tx, answer_rx) = std::sync::mpsc::channel();
    let td = TestCompanion::start_with_packs(
        vec![listed("mono", &archive)],
        Box::new(Gated {
            archive,
            entered: std::sync::Mutex::new(entered_tx),
            answer: std::sync::Mutex::new(answer_rx),
        }),
    )
    .await;
    (td, entered_rx, answer_tx)
}
async fn started(entered: std::sync::mpsc::Receiver<()>) -> std::sync::mpsc::Receiver<()> {
    tokio::task::spawn_blocking(move || {
        entered
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        entered
    })
    .await
    .unwrap()
}
fn named(prefix: &str) -> Vec<u8> {
    String::from_utf8(ICONS.to_vec())
        .unwrap()
        .replace("mono", prefix)
        .into_bytes()
}

#[tokio::test]
async fn a_load_queued_behind_a_failing_install_keeps_its_failure_and_retry() {
    use td_companion::icon_packs::Retry;
    let (td, entered, answer) = gated().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    let installer = session.clone();
    let install = tokio::spawn(async move { installer.install("mono").await });
    started(entered).await;
    // Reopening the page reads the list again, queued behind the install.
    let reload = session.load();
    tokio::pin!(reload);
    assert!(futures_util::poll!(&mut reload).is_pending());
    answer.send(false).unwrap();
    assert!(install.await.unwrap().is_err());
    reload.await.unwrap();
    let view = session.view();
    assert!(view.error.is_some(), "the failed download still shows");
    assert_eq!(view.retry, Some(Retry::Install("mono".into())));
    assert!(view.loaded && !view.busy);
    assert_eq!(view.enabled, Some(true), "the reload still read the switch");

    // Retry still repeats the download.
    let retry = session.retry();
    tokio::pin!(retry);
    assert!(futures_util::poll!(&mut retry).is_pending());
    answer.send(true).unwrap();
    retry.await.unwrap().unwrap();
    assert!(session.view().packs[0].installed);
    assert!(session.view().error.is_none());
}

#[tokio::test]
async fn retry_skips_a_failure_that_was_replaced_while_it_waited() {
    use td_companion::icon_packs::Retry;
    let (td, entered, answer) = gated().await;
    let page = IconPacksSession::new(td.handle().icon_packs());
    assert!(page.remove("mine").await.is_err(), "not installed yet");
    assert_eq!(page.view().retry, Some(Retry::Remove("mine".into())));

    // Another session's download holds the gate, so the next two queue in order.
    let other = IconPacksSession::new(td.handle().icon_packs());
    let holder = tokio::spawn(async move { other.install("mono").await });
    started(entered).await;
    let import = page.import(named("mine"));
    let retry = page.retry();
    tokio::pin!(import, retry);
    assert!(futures_util::poll!(&mut import).is_pending());
    assert!(futures_util::poll!(&mut retry).is_pending());
    answer.send(true).unwrap();
    holder.await.unwrap().unwrap();

    import.await.unwrap();
    assert!(
        retry.await.is_none(),
        "the import replaced the failed remove"
    );
    assert!(
        page.view()
            .packs
            .iter()
            .any(|p| p.prefix == "mine" && p.installed),
        "the replacement stays"
    );
}

#[tokio::test]
async fn remove_retry_preserves_a_replacement_from_another_session() {
    let (td, entered, answer) = gated().await;
    let service = td.handle().icon_packs();
    let page = IconPacksSession::new(service.clone());
    let other = IconPacksSession::new(service.clone());
    assert!(page.remove("mine").await.is_err());

    let installer = other.clone();
    let holder = tokio::spawn(async move { installer.install("mono").await });
    started(entered).await;
    let import = other.import(named("mine"));
    let retry = page.retry();
    tokio::pin!(import, retry);
    assert!(futures_util::poll!(&mut import).is_pending());
    assert!(futures_util::poll!(&mut retry).is_pending());
    answer.send(false).unwrap();
    assert!(holder.await.unwrap().is_err());
    import.await.unwrap();
    let outcome = retry.await;
    assert!(
        service
            .list()
            .await
            .unwrap()
            .iter()
            .any(|p| p.prefix == "mine")
    );
    assert!(outcome.is_none(), "a stale remove must not run");
    let view = page.view();
    assert!(view.retry.is_none() && view.error.is_none());
    assert!(view.packs.iter().any(|p| p.prefix == "mine"));
}

#[tokio::test]
async fn remove_retry_still_removes_after_an_unrelated_install() {
    let td = start().await;
    let service = td.handle().icon_packs();
    let page = IconPacksSession::new(service.clone());
    page.import(named("mine")).await.unwrap();

    // Make the pack temporarily unreadable without replacing it.
    let metadata = td.data_dir().join("packs/mine/pack.json");
    let backup = metadata.with_extension("bak");
    std::fs::rename(&metadata, &backup).unwrap();
    assert!(page.remove("mine").await.is_err());
    std::fs::rename(&backup, &metadata).unwrap();

    service.install("mono").await.unwrap();
    page.retry().await.expect("Retry should still run").unwrap();
    let view = page.view();
    assert!(!view.packs.iter().any(|p| p.prefix == "mine"));
    assert!(view.packs.iter().any(|p| p.prefix == "mono" && p.installed));
    assert!(view.error.is_none() && view.retry.is_none());
}

#[tokio::test]
async fn picker_failure_publishes_after_an_in_flight_retry() {
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;
    use td_companion::icon_packs::Error as PacksError;

    let (td, entered, answer) = gated().await;
    let page = IconPacksSession::new(td.handle().icon_packs());
    answer.send(false).unwrap();
    assert!(page.install("mono").await.is_err());
    let entered = started(entered).await;

    let (opened_tx, opened_rx) = mpsc::channel();
    let (fail_tx, fail_rx) = mpsc::channel();
    let fail_rx = Mutex::new(fail_rx);
    let importer = page.clone();
    let import = tokio::spawn(async move {
        importer
            .import_file(Arc::new(move || {
                opened_tx.send(()).unwrap();
                fail_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                Err("The file dialog failed.".into())
            }))
            .await
    });
    started(opened_rx).await;

    let retrying = page.clone();
    let retry = tokio::spawn(async move { retrying.retry().await });
    started(entered).await;
    let mut view = page.subscribe();
    assert!(view.borrow().picking);
    fail_tx.send(()).unwrap();
    let closed = tokio::time::timeout(
        Duration::from_secs(3),
        view.wait_for(|v| !v.picking && v.busy && v.error.is_none()),
    )
    .await
    .is_ok_and(|result| result.is_ok());
    let published_early = import.is_finished() || page.view().error.is_some();
    answer.send(false).unwrap();
    assert!(retry.await.unwrap().unwrap().is_err());

    assert!(
        !published_early,
        "the picker published while Retry held the gate"
    );
    assert!(closed, "the dialog should close while Retry holds the gate");
    assert!(import.await.unwrap().is_err());
    let view = page.view();
    assert!(matches!(view.error.as_deref(), Some(PacksError::File(_))));
    assert!(!view.picking && view.retry.is_none());
}

#[tokio::test]
async fn retry_does_not_repeat_a_later_failure_of_the_same_operation() {
    use std::sync::Arc;

    let (td, entered, answer) = gated().await;
    let page = IconPacksSession::new(td.handle().icon_packs());
    let first = page.remove("mine").await.unwrap_err();

    let other = IconPacksSession::new(td.handle().icon_packs());
    let holder = tokio::spawn(async move { other.install("mono").await });
    started(entered).await;
    // The same remove queues first and fails again: a new failure that reads the same.
    let again = page.remove("mine");
    let retry = page.retry();
    tokio::pin!(again, retry);
    assert!(futures_util::poll!(&mut again).is_pending());
    assert!(futures_util::poll!(&mut retry).is_pending());
    answer.send(true).unwrap();
    holder.await.unwrap().unwrap();

    let second = again.await.unwrap_err();
    assert_eq!(first.to_string(), second.to_string());
    assert!(!Arc::ptr_eq(&first, &second));
    assert!(
        retry.await.is_none(),
        "Retry was for the first failure, not the second"
    );
    assert!(
        Arc::ptr_eq(&page.view().error.unwrap(), &second),
        "nothing ran again"
    );
}

#[tokio::test]
async fn a_dropped_import_still_closes_its_dialog_and_imports() {
    use std::sync::{Arc, mpsc};
    use td_companion::icon_packs::{Error as PacksError, Picker};
    let td = start().await;
    let session = IconPacksSession::new(td.handle().icon_packs());
    let (opened_tx, opened_rx) = mpsc::channel();
    let (choose_tx, choose_rx) = mpsc::channel::<()>();
    let choose_rx = std::sync::Mutex::new(choose_rx);
    let mine = named("mine");
    let file: Picker = Arc::new(move || {
        opened_tx.send(()).unwrap();
        choose_rx.lock().unwrap().recv().unwrap();
        Ok(Some(mine.clone()))
    });
    let importer = session.clone();
    let task = tokio::spawn(async move { importer.import_file(file).await });
    let opened_rx = started(opened_rx).await;
    assert!(session.view().picking);

    // A second import while the dialog is open opens none.
    let second = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let asked = second.clone();
    let other: Picker = Arc::new(move || {
        asked.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok(None)
    });
    assert!(matches!(
        session.import_file(other).await.unwrap_err().as_ref(),
        PacksError::DialogOpen
    ));
    assert!(!second.load(std::sync::atomic::Ordering::SeqCst));
    assert!(session.view().picking, "the first dialog is still open");
    assert!(session.view().error.is_none(), "nothing failed");

    // The page goes away while the dialog is open.
    task.abort();
    let _ = task.await;
    let mut view = session.subscribe();
    choose_tx.send(()).unwrap();
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        view.wait_for(|v| !v.picking && !v.busy && v.packs.iter().any(|p| p.prefix == "mine")),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(session.view().error.is_none());
    drop(opened_rx);
}
