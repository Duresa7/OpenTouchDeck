//! Native Brandfetch settings through the same session the future page will use.
use td_companion::{
    features::brandfetch::{
        ApiKey, BrandfetchError, BrandfetchSession, BrandfetchView, KeyTestResult, Operation,
        Outcome, Outcomes, Problem,
    },
    testing::InProcessCompanion,
};
use td_core::app_dirs::Dirs;

const KEY: &str = "fixture-private-brandfetch-value";

struct ReleaseCheckpoint<'a> {
    points: &'a td_companion::checkpoints::Checkpoints,
    at: td_companion::checkpoints::Checkpoint,
}

impl Drop for ReleaseCheckpoint<'_> {
    fn drop(&mut self) {
        self.points.release(self.at, false);
    }
}

#[test]
fn brandfetch_view_preserves_its_public_fields() {
    let view = BrandfetchView {
        loaded: true,
        enabled: true,
        client_id: Some("fixture-client-id".into()),
        key_set: true,
        test_result: KeyTestResult::Passed,
        logos: 1,
        need_refresh: 1,
        expired: Vec::new(),
        busy: None,
        problem: None,
    };
    let BrandfetchView {
        loaded,
        enabled,
        client_id,
        key_set,
        test_result,
        logos,
        need_refresh,
        expired,
        busy,
        problem,
    } = view;
    assert!(loaded && enabled && client_id.is_some() && key_set);
    assert_eq!(test_result, KeyTestResult::Passed);
    assert_eq!((logos, need_refresh), (1, 1));
    assert!(expired.is_empty() && busy.is_none() && problem.is_none());
}

#[tokio::test]
async fn save_test_and_forget_both_values_without_exposing_the_key() {
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: folder.path().join("config"),
    };
    let session = BrandfetchSession::new(td.handle.clone(), dirs.clone());
    let mut views = session.subscribe();
    session.load().await.unwrap();
    assert!(views.has_changed().unwrap());
    assert!(!session.view().key_set);
    assert!(!session.view().enabled);
    assert!(matches!(
        session.test_key().await,
        Err(BrandfetchError::NoKey)
    ));
    session
        .save_client_id("test-client-id".into())
        .await
        .unwrap();
    session.save_key(ApiKey::new(KEY.into())).await.unwrap();
    session.set_enabled(true).await.unwrap();
    let view = views.borrow_and_update().clone();
    assert_eq!(view.client_id.as_deref(), Some("test-client-id"));
    assert!(view.key_set && view.enabled);
    assert_eq!(view.test_result, KeyTestResult::NotTested);
    assert_eq!(view.logos, 0);
    assert!(view.expired.is_empty());
    assert!(!format!("{view:?}").contains(KEY));
    session.test_key().await.unwrap();
    assert_eq!(session.view().test_result, KeyTestResult::Passed);
    assert!(!format!("{:?}", session.view()).contains(KEY));
    assert!(!format!("{:?}", ApiKey::new(KEY.into())).contains(KEY));
    session.set_enabled(false).await.unwrap();
    assert!(session.view().key_set, "off keeps credentials");
    session.forget_key().await.unwrap();
    assert!(!session.view().key_set);
    assert_eq!(session.view().test_result, KeyTestResult::NotTested);
    session.forget_client_id().await.unwrap();
    let fresh = BrandfetchSession::new(td.handle.clone(), dirs);
    fresh.load().await.unwrap();
    let view = fresh.view();
    assert_eq!(view.client_id, None);
    assert!(!view.key_set && !view.enabled);
    assert!(!format!("{view:?}").contains(KEY));
    td.shutdown().await;
}

#[tokio::test]
async fn client_id_updates_preserve_unknown_fields_and_refuse_damaged_settings() {
    let mut td = td_companion::testing::TestCompanion::start().await;
    let dirs = Dirs {
        config: td.data_dir().join("config"),
    };
    let session = BrandfetchSession::new(td.handle(), dirs);
    session.save_client_id("first-id".into()).await.unwrap();
    let path = td.data_dir().join("brandfetch/settings.json");
    std::fs::write(&path, br#"{"client_id":"first-id","future":[1,2]}"#).unwrap();
    session.save_client_id(" second-id ".into()).await.unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({"client_id":"second-id","future":[1,2]})
    );
    session.forget_client_id().await.unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({"client_id":null,"future":[1,2]})
    );
    for damaged in ["{bad", "[]", r#"{"client_id":42}"#] {
        std::fs::write(&path, damaged).unwrap();
        assert!(matches!(
            session.save_client_id("valid-id".into()).await,
            Err(BrandfetchError::Store(_))
        ));
        assert!(matches!(
            session.forget_client_id().await,
            Err(BrandfetchError::Store(_))
        ));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
    }
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

/// The server consumes the request and never answers. Its only exit is the client
/// closing the connection, or the test's failure deadline closing the fixture.
#[tokio::test]
async fn a_nonresponding_key_test_is_bounded_and_leaves_no_request_or_busy_view() {
    use std::time::{Duration, Instant};
    use tokio::{io::AsyncReadExt, net::TcpListener, sync::oneshot, time::timeout};

    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let session = BrandfetchSession::new(
        td.handle.clone(),
        Dirs {
            config: folder.path().join("config"),
        },
    );
    session.save_key(ApiKey::from(KEY)).await.unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    td.handle
        .brandfetch()
        .use_api(&format!("http://{}", listener.local_addr().unwrap()));
    let (received, started) = oneshot::channel();
    let server = tokio::spawn(async move {
        timeout(Duration::from_secs(25), async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 1024];
            assert!(socket.read(&mut bytes).await.unwrap() > 0);
            received.send(()).unwrap();
            // There is deliberately no response or timer that completes the request.
            loop {
                match socket.read(&mut bytes).await {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => break,
                    Err(error) => panic!("unexpected socket error: {error}"),
                }
            }
        })
        .await
    });
    let began = Instant::now();
    let testing = tokio::spawn({
        let session = session.clone();
        async move { session.test_key().await }
    });
    // This test uses a single-thread runtime: receipt proves the caller is not blocked.
    timeout(Duration::from_secs(2), started)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session.view().test_result, KeyTestResult::Testing);
    assert!(session.view().busy.is_some());
    assert!(!format!("{:?}", session.view()).contains(KEY));
    let result = testing.await.unwrap();
    let elapsed = began.elapsed();
    let closed = server.await.unwrap();
    assert!(
        closed.is_ok(),
        "the request socket must close without server intervention"
    );
    assert!(
        elapsed < Duration::from_secs(24),
        "key test exceeded its 20-second request budget: {elapsed:?}"
    );
    assert!(matches!(result, Err(BrandfetchError::Unavailable(_))));
    let view = session.view();
    assert_eq!(
        view.test_result,
        KeyTestResult::Failed(td_companion::features::brandfetch::Problem::Unavailable)
    );
    assert_eq!(view.busy, None);
    assert!(!format!("{view:?} {result:?}").contains(KEY));
    timeout(Duration::from_secs(2), session.forget_key())
        .await
        .unwrap()
        .unwrap();
    assert!(!session.view().key_set);
    td.shutdown().await;
}

#[tokio::test]
async fn cancelling_a_test_still_publishes_and_serializes_quick_switches_across_sessions() {
    use std::time::Duration;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        sync::oneshot,
        time::timeout,
    };
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let dirs = Dirs {
        config: folder.path().join("config"),
    };
    let session = BrandfetchSession::new(td.handle.clone(), dirs.clone());
    let other = BrandfetchSession::new(td.handle.clone(), dirs);
    session.save_key(ApiKey::from(KEY)).await.unwrap();
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    td.handle
        .brandfetch()
        .use_api(&format!("http://{}", listener.local_addr().unwrap()));
    let (received, started) = oneshot::channel();
    let (release, released) = oneshot::channel();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = [0; 1024];
        assert!(socket.read(&mut bytes).await.unwrap() > 0);
        received.send(()).unwrap();
        released.await.unwrap();
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
            .await
            .unwrap();
    });
    let testing = tokio::spawn({
        let session = session.clone();
        async move { session.test_key().await }
    });
    timeout(Duration::from_secs(2), started)
        .await
        .unwrap()
        .unwrap();
    testing.abort();
    assert!(testing.await.unwrap_err().is_cancelled());
    assert_eq!(session.view().test_result, KeyTestResult::Testing);

    let on = other.set_enabled(true);
    tokio::pin!(on);
    // The server checkpoint holds the shared operation gate after the caller is gone.
    assert!(timeout(Duration::from_millis(100), &mut on).await.is_err());
    let off = other.set_enabled(false);
    tokio::pin!(off);
    assert!(futures_util::poll!(off.as_mut()).is_pending());
    release.send(()).unwrap();
    timeout(Duration::from_secs(2), async {
        on.await.unwrap();
        off.await.unwrap();
    })
    .await
    .unwrap();
    server.await.unwrap();
    assert_eq!(session.view().test_result, KeyTestResult::Passed);
    assert_eq!(session.view().busy, None);
    assert!(!other.view().enabled);
    session.load().await.unwrap();
    assert!(!session.view().enabled);
    session.forget_key().await.unwrap();
    assert!(!session.view().key_set);
    assert!(!format!("{:?} {:?}", session.view(), other.view()).contains(KEY));
    td.shutdown().await;
}

#[tokio::test]
async fn provider_errors_are_typed_and_never_echo_the_key_into_views_or_errors() {
    use td_companion::features::brandfetch::Problem;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let session = BrandfetchSession::new(
        td.handle.clone(),
        Dirs {
            config: folder.path().join("config"),
        },
    );
    session.save_key(ApiKey::from(KEY)).await.unwrap();
    for (status, problem) in [
        (401, Problem::KeyRefused),
        (429, Problem::Quota),
        (500, Problem::Unavailable),
    ] {
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        td.handle
            .brandfetch()
            .use_api(&format!("http://{}", listener.local_addr().unwrap()));
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = [0; 2048];
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                let read = socket.read(&mut bytes).await.unwrap();
                assert!(read > 0 && request.len() < 8192);
                request.extend_from_slice(&bytes[..read]);
            }
            let request = String::from_utf8_lossy(&request);
            assert!(request.contains("GET /v2/brands/brandfetch.com HTTP/1.1"));
            assert!(request.contains(&format!("Bearer {KEY}")));
            let response = format!(
                "HTTP/1.1 {status} Failed\r\nx-bf-error: {KEY}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{KEY}",
                KEY.len()
            );
            socket.write_all(response.as_bytes()).await.unwrap();
        });
        let error = session.test_key().await.unwrap_err();
        server.await.unwrap();
        let view = session.view();
        assert_eq!(view.test_result, KeyTestResult::Failed(problem));
        assert_eq!(view.problem, Some(problem));
        assert_eq!(view.busy, None);
        assert!(!format!("{view:?} {error:?} {error}").contains(KEY));
        assert!(view.key_set);
    }
    let error = session
        .save_key(ApiKey::from("fixture private value"))
        .await
        .unwrap_err();
    assert_eq!(session.view().problem, Some(Problem::InvalidInput));
    assert!(!format!("{:?} {error:?}", session.view()).contains("fixture private value"));
    assert_eq!(format!("{}", ApiKey::from(KEY)), "[redacted]");
    td.shutdown().await;
}

#[tokio::test]
async fn load_publishes_logo_counts_and_expiry_after_asset_changes() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use td_companion::{
        api::NoQuery,
        features::{
            assets::{Create, CreateAsset},
            brandfetch::{EXPIRE_AFTER_S, REFRESH_AFTER_S},
        },
        testing::TestCompanion,
    };
    let mut td = TestCompanion::start().await;
    let session = BrandfetchSession::new(
        td.handle(),
        Dirs {
            config: td.data_dir().join("config"),
        },
    );
    session.save_key(ApiKey::from(KEY)).await.unwrap();
    let asset: CreateAsset = serde_json::from_value(serde_json::json!({"source": {
        "kind": "brandfetch", "brand": "example.com", "logo_type": "icon", "theme": "auto",
        "padding": 4, "background": null, "tint": null
    }}))
    .unwrap();
    let job = td.call::<Create>((), NoQuery, asset).await.unwrap();
    let done = td.wait(&job).await;
    assert_eq!(done.state, td_companion::jobs::JobState::Succeeded);
    let id = done.result.unwrap()["id"].as_str().unwrap().to_owned();
    session.load().await.unwrap();
    assert_eq!(session.view().logos, 1);
    assert_eq!(session.view().need_refresh, 0);
    assert!(session.view().expired.is_empty());
    td.clock().advance(Duration::from_secs(REFRESH_AFTER_S + 1));
    session.load().await.unwrap();
    assert_eq!(session.view().need_refresh, 1);
    session.forget_key().await.unwrap();
    let expired_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + EXPIRE_AFTER_S
        + 1;
    td.refresh_brandfetch(expired_at).await;
    session.load().await.unwrap();
    let view = session.view();
    assert_eq!(view.logos, 1);
    assert_eq!(view.expired, vec![id]);
    assert!(!format!("{view:?}").contains(KEY));
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

fn session_in(td: &InProcessCompanion, folder: &tempfile::TempDir) -> (BrandfetchSession, Dirs) {
    let dirs = Dirs {
        config: folder.path().join("config"),
    };
    (
        BrandfetchSession::new(td.handle.clone(), dirs.clone()),
        dirs,
    )
}

/// A key test's result belongs to the key it tested. Reading the settings again keeps it, but a
/// key stored or forgotten anywhere else, in another window or an endpoint, clears it.
#[tokio::test]
async fn a_test_result_is_cleared_when_the_key_changes_elsewhere() {
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let (session, dirs) = session_in(&td, &folder);
    let other = BrandfetchSession::new(td.handle.clone(), dirs);
    session.save_key(ApiKey::from(KEY)).await.unwrap();
    session.test_key().await.unwrap();
    session.load().await.unwrap();
    assert_eq!(session.view().test_result, KeyTestResult::Passed);

    other
        .save_key(ApiKey::from("fixture-other-value"))
        .await
        .unwrap();
    session.load().await.unwrap();
    assert!(session.view().key_set);
    assert_eq!(session.view().test_result, KeyTestResult::NotTested);

    session.test_key().await.unwrap();
    td.handle.brandfetch().forget_key().unwrap();
    session.load().await.unwrap();
    assert!(!session.view().key_set);
    assert_eq!(session.view().test_result, KeyTestResult::NotTested);
    td.shutdown().await;
}

#[tokio::test]
async fn a_key_test_discards_its_result_after_an_http_key_change() {
    use td_companion::{
        api::NoQuery,
        checkpoints::Checkpoint,
        features::brandfetch::{ApiKeyBody, KeyDelete, KeyPut},
        testing::TestCompanion,
    };
    let mut td = TestCompanion::start().await;
    let session = BrandfetchSession::new(
        td.handle(),
        Dirs {
            config: td.data_dir().join("config"),
        },
    );
    let points = td.checkpoints();
    let at = Checkpoint::BeforeBrandfetchKeyRequest;
    for replace in [true, false] {
        session.save_key(ApiKey::from(KEY)).await.unwrap();
        points.hold_once(at);
        let release = ReleaseCheckpoint { points, at };
        let testing = tokio::spawn({
            let session = session.clone();
            async move { session.test_key().await }
        });
        td.until(|_| points.waiting(at)).await;
        assert_eq!(session.view().test_result, KeyTestResult::Testing);
        let status = if replace {
            td.call::<KeyPut>(
                (),
                NoQuery,
                ApiKeyBody {
                    value: "fixture-replacement-value".into(),
                },
            )
            .await
        } else {
            td.call::<KeyDelete>((), NoQuery, ()).await
        }
        .unwrap();
        assert_eq!(status.key_set, replace);
        drop(release);
        let result = testing.await.unwrap();
        let view = session.view();
        assert_eq!(view.test_result, KeyTestResult::NotTested);
        assert_eq!(view.key_set, replace);
        assert!(matches!(result, Err(BrandfetchError::KeyChanged)));
        assert!(!format!("{view:?} {result:?}").contains(KEY));
    }
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

#[tokio::test]
async fn a_stale_key_test_reports_key_changed() {
    use td_companion::{
        api::NoQuery,
        checkpoints::Checkpoint,
        features::brandfetch::{ApiKeyBody, KeyDelete, KeyPut},
        testing::TestCompanion,
    };
    let mut td = TestCompanion::start().await;
    let session = BrandfetchSession::new(
        td.handle(),
        Dirs {
            config: td.data_dir().join("config"),
        },
    );
    let points = td.checkpoints();
    let at = Checkpoint::BeforeBrandfetchKeyRequest;
    for replace in [true, false] {
        session.save_key(ApiKey::from(KEY)).await.unwrap();
        points.hold_once(at);
        let release = ReleaseCheckpoint { points, at };
        let testing = tokio::spawn({
            let session = session.clone();
            async move { session.test_key().await }
        });
        td.until(|_| points.waiting(at)).await;
        assert_eq!(session.view().test_result, KeyTestResult::Testing);
        let status = if replace {
            td.call::<KeyPut>(
                (),
                NoQuery,
                ApiKeyBody {
                    value: "fixture-replacement-value".into(),
                },
            )
            .await
        } else {
            td.call::<KeyDelete>((), NoQuery, ()).await
        }
        .unwrap();
        assert_eq!(status.key_set, replace);
        drop(release);
        let result = testing.await.unwrap();
        let view = session.view();
        assert_eq!(view.test_result, KeyTestResult::NotTested);
        assert_eq!(view.problem, Some(Problem::KeyChanged));
        assert_eq!(view.key_set, replace);
        assert!(matches!(result, Err(BrandfetchError::KeyChanged)));
        assert!(!format!("{view:?} {result:?}").contains(KEY));
    }
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

#[tokio::test]
async fn an_http_key_test_reports_conflict_when_the_key_is_forgotten() {
    use td_companion::{
        api::NoQuery,
        checkpoints::Checkpoint,
        features::brandfetch::{KeyDelete, KeyTest},
        testing::TestCompanion,
    };
    let mut td = TestCompanion::start().await;
    td.brandfetch().save_key(ApiKey::from(KEY)).unwrap();
    let points = td.checkpoints();
    let at = Checkpoint::BeforeBrandfetchKeyRequest;
    points.hold_once(at);
    let release = ReleaseCheckpoint { points, at };
    let request = td.request::<KeyTest>((), NoQuery, &());
    let testing = tokio::spawn(request.send());
    td.until(|_| points.waiting(at)).await;
    assert!(!td.call::<KeyDelete>((), NoQuery, ()).await.unwrap().key_set);
    drop(release);
    let response = testing.await.unwrap().unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::CONFLICT);
    let body: serde_json::Value = response.json().await.unwrap();
    assert_eq!(body["error"]["code"], "brandfetch.key_changed");
    assert!(!body.to_string().contains(KEY));
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

#[tokio::test]
async fn key_write_readback_reflects_a_later_http_delete() {
    use td_companion::{
        api::NoQuery, checkpoints::Checkpoint, features::brandfetch::KeyDelete,
        testing::TestCompanion,
    };
    let mut td = TestCompanion::start().await;
    let session = BrandfetchSession::new(
        td.handle(),
        Dirs {
            config: td.data_dir().join("config"),
        },
    );
    let points = td.checkpoints();
    let at = Checkpoint::AfterBrandfetchKeyWrite;
    points.hold_once(at);
    let release = ReleaseCheckpoint { points, at };
    let save = tokio::spawn({
        let session = session.clone();
        async move { session.save_key(ApiKey::from(KEY)).await }
    });
    td.until(|_| points.waiting(at)).await;
    assert!(td.brandfetch().status(0).unwrap().key_set);
    assert!(!td.call::<KeyDelete>((), NoQuery, ()).await.unwrap().key_set);
    drop(release);
    save.await.unwrap().unwrap();
    let (view, outcomes) = session.view_and_take_outcomes();
    assert_eq!(outcomes.key.unwrap().problem, None);
    assert!(!view.key_set, "the readback sees the later Delete");
    assert!(td.stop(std::time::Duration::from_secs(5)).await);
}

/// Outcomes come from the session in the order its operations ran. A Load held before it
/// publishes busy finishes first, and the Save queued behind it is the outcome left.
#[tokio::test]
async fn outcomes_are_published_in_the_order_the_operations_ran() {
    use std::time::Duration;
    use td_companion::checkpoints::Checkpoint;
    use tokio::time::timeout;
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let (session, _) = session_in(&td, &folder);
    let points = td.checkpoints();
    let at = Checkpoint::BrandfetchOperation;
    points.hold_once(at);
    let release = ReleaseCheckpoint { points, at };
    let load = tokio::spawn({
        let session = session.clone();
        async move { session.load().await }
    });
    timeout(Duration::from_secs(5), async {
        while !points.waiting(at) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(session.view().busy, None, "held before busy is published");
    // The Save waits for the gate the held Load keeps.
    let save = session.save_client_id("not a client id".into());
    tokio::pin!(save);
    assert!(futures_util::poll!(save.as_mut()).is_pending());
    drop(release);
    let completed = timeout(Duration::from_secs(5), load).await;
    // Let the runtime shut down even if the guard failed to release the worker.
    points.release(at, false);
    completed
        .expect("the release guard unblocks Load")
        .unwrap()
        .unwrap();
    let (view, outcomes) = session.view_and_take_outcomes();
    assert!(view.loaded);
    assert_eq!(outcomes.latest.unwrap().operation, Operation::Load);
    assert!(outcomes.client_id.is_none());
    assert!(matches!(save.await, Err(BrandfetchError::Common(_))));
    let (view, outcomes) = session.view_and_take_outcomes();
    let save = Outcome {
        operation: Operation::SaveClientId,
        problem: Some(Problem::InvalidInput),
        refresh: None,
    };
    assert_eq!(view.problem, save.problem);
    assert_eq!(outcomes.latest, Some(save));
    assert_eq!(outcomes.client_id, Some(save));
    td.shutdown().await;
}

#[tokio::test]
async fn switch_failure_survives_a_burst_of_reloads_until_read() {
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let (session, dirs) = session_in(&td, &folder);
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.app_settings(), "{bad").unwrap();
    assert!(session.set_enabled(true).await.is_err());
    std::fs::remove_file(dirs.app_settings()).unwrap();
    for _ in 0..24 {
        session.load().await.unwrap();
    }

    let (view, outcomes) = session.view_and_take_outcomes();
    assert!(view.loaded && !view.enabled);
    assert_eq!(outcomes.latest.unwrap().operation, Operation::Load);
    assert_eq!(outcomes.latest.unwrap().refresh, None);
    assert_eq!(
        outcomes.switch,
        Some(Outcome {
            operation: Operation::SetEnabled,
            problem: Some(Problem::Storage),
            refresh: Some(Problem::Storage),
        })
    );
    assert_eq!(session.view_and_take_outcomes().1, Outcomes::default());
    td.shutdown().await;
}

/// The key is stored before the settings are read back. When that read fails, the outcome says
/// the key was stored and the read failed, and the view shows the key as saved.
#[tokio::test]
async fn a_failed_read_after_storing_the_key_is_reported_apart_from_the_write() {
    let mut td = InProcessCompanion::start().await;
    let folder = tempfile::tempdir().unwrap();
    let (session, dirs) = session_in(&td, &folder);
    session.load().await.unwrap();
    std::fs::create_dir_all(&dirs.config).unwrap();
    std::fs::write(dirs.app_settings(), "{bad").unwrap();

    // The combined result stays an error, as callers have always seen it.
    assert!(matches!(
        session.save_key(ApiKey::from(KEY)).await,
        Err(BrandfetchError::Store(_))
    ));
    let (view, outcomes) = session.view_and_take_outcomes();
    let outcome = outcomes.key.unwrap();
    assert_eq!(outcome.operation, Operation::SaveKey);
    assert_eq!(outcome.problem, None, "the key was stored");
    assert_eq!(outcome.refresh, Some(Problem::Storage));
    assert!(view.key_set);
    assert!(td.handle.brandfetch().status(0).unwrap().key_set);
    assert!(!format!("{view:?}").contains(KEY));

    assert!(session.forget_key().await.is_err());
    let (view, outcomes) = session.view_and_take_outcomes();
    assert_eq!(outcomes.key.unwrap().problem, None);
    assert!(!view.key_set);
    td.shutdown().await;
}
