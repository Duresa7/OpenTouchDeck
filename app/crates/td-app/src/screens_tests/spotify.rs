//! Headless Slint tests for the Spotify Plugin catalog entry, setup, every connection phase,
//! copy feedback, safe links, ESP32 preset gating, playback preview, disabled controls,
//! keyboard interaction, and layout caps.
use super::integrations::{has_tile, pick_tab, press_tile, tile, tile_state};
use super::*;
use crate::{
    Integrations, Spotify,
    screens::spotify::{FixtureSource, fixtures},
};
use std::{cell::RefCell, sync::Arc};
use td_host::integrations::spotify::{
    DASHBOARD_URL, PRIVACY_URL,
    model::{
        PlaybackControl, PlaybackIntent, PresetId, RepeatMode, RowKey, SavedState,
        SpotifyPageIntent, UnavailableReason,
    },
    oauth::REDIRECT_URI,
};

fn spotify(rig: &Rig) -> Spotify<'_> {
    rig.app.ui.global::<Spotify>()
}

fn page_id(rig: &Rig) -> String {
    rig.app.ui.global::<Integrations>().get_page_id().into()
}

fn open_spotify(rig: &Rig) {
    rig.go(Page::Plugins, "");
    rig.until("the Plugins list with Spotify", |r| has_tile(r, "Spotify"));
    press_tile(rig, "Spotify");
    rig.until("the Spotify page", |r| {
        page_id(r) == "spotify" && spotify(r).get_loaded() && r.has("Connection")
    });
}

fn install_fixture(
    rig: &Rig,
    model: td_host::integrations::spotify::SpotifyPageModel,
) -> Arc<FixtureSource> {
    let source = Arc::new(FixtureSource::new(model));
    rig.screens.set_spotify_source(source.clone());
    settle(&rig.app);
    source
}

fn send_key(rig: &Rig, key: Key) {
    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    settle(&rig.app);
}

#[test]
fn spotify_appears_in_audio_category_and_manages_preview_demand() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::off());

    rig.go(Page::Plugins, "");
    rig.until("the Plugins list", |r| has_tile(r, "Spotify"));

    // Spotify is in Audio alongside Media and Volume.
    assert_eq!(
        rig.one("Audio", AccessibleRole::List)
            .accessible_item_count(),
        Some(3)
    );
    assert_eq!(tile_state(&rig, "Spotify"), "Off");

    // Switching to the Audio tab shows Spotify; Developer hides it.
    pick_tab(&rig, "Audio");
    assert!(has_tile(&rig, "Spotify"));
    assert!(has_tile(&rig, "Media"));
    assert!(has_tile(&rig, "Volume"));
    pick_tab(&rig, "Developer");
    assert!(!has_tile(&rig, "Spotify"));
    pick_tab(&rig, "All");

    // Search finds Spotify and hides unrelated plugins.
    rig.one("Search plugins", AccessibleRole::TextInput)
        .set_accessible_value("spotify");
    rig.until("search matches Spotify only", |r| {
        has_tile(r, "Spotify") && !has_tile(r, "Media") && !has_tile(r, "CLIProxyAPI")
    });
    rig.one("Search plugins", AccessibleRole::TextInput)
        .set_accessible_value("");
    rig.until("search cleared", |r| has_tile(r, "Media"));

    // Opening the page sets preview demand and emits PreviewVisible(true).
    source.take_intents();
    press_tile(&rig, "Spotify");
    rig.until("Spotify page open", |r| {
        r.app.ui.get_sub() == "plugin:spotify" && page_id(r) == "spotify"
    });
    assert!(
        source
            .take_intents()
            .contains(&SpotifyPageIntent::PreviewVisible(true))
    );
    assert!(
        source
            .demands()
            .last()
            .is_some_and(|d| d.plugin_preview && d.queue_preview)
    );

    // Going back clears preview demand and emits PreviewVisible(false).
    rig.press("Back to Plugins");
    rig.until("back on Plugins list", |r| {
        r.app.ui.get_sub().is_empty() && has_tile(r, "Spotify")
    });
    assert!(
        source
            .take_intents()
            .contains(&SpotifyPageIntent::PreviewVisible(false))
    );
    assert!(
        source
            .demands()
            .last()
            .is_some_and(|d| !d.plugin_preview && !d.queue_preview)
    );
}

#[test]
fn every_phase_shows_its_copy_status_details_and_connection_actions() {
    let rig = Rig::start(960.0);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    rig.app
        .ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));

    let source = install_fixture(&rig, fixtures::off());
    open_spotify(&rig);

    // Phase: Off
    assert_eq!(
        rig.one("Spotify on", AccessibleRole::Switch)
            .accessible_checked(),
        Some(false)
    );
    assert_eq!(
        rig.one("Connect Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert!(!rig.has("Playback preview"));
    source.take_intents();
    rig.one("Spotify on", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    assert_eq!(source.take_intents(), [SpotifyPageIntent::SetEnabled(true)]);

    // Phase: Setup (with setup disclosure, Client ID auto-save, Dashboard & Privacy links)
    source.set_model(fixtures::setup());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Set up Spotify"));
    assert_eq!(
        rig.one("Connect Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(true)
    );
    // Setup steps stay collapsed behind the disclosure until expanded.
    assert!(!rig.text_containing("Select Web API when prompted"));
    rig.press("How to set up Spotify");
    rig.until("setup steps expanded", |r| {
        r.text_containing("Select Web API when prompted") && r.text_containing(REDIRECT_URI)
    });

    // Editing Client ID emits EditClientId immediately.
    source.take_intents();
    rig.one("Client ID", AccessibleRole::TextInput)
        .set_accessible_value("new-fixture-client-id");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::EditClientId(
            "new-fixture-client-id".into()
        )]
    );

    // Connect emits Connect.
    rig.press("Connect Spotify");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::Connect]);

    // Safe external links: Dashboard and Privacy policy; privacy summary sits behind ⓘ, not a
    // visible paragraph.
    assert!(
        !rig.text_containing("keeps no listening history"),
        "privacy summary must sit behind ⓘ, not as a visible paragraph"
    );
    let privacy_tip = rig.one("About Spotify privacy", AccessibleRole::Button);
    assert!(
        privacy_tip
            .accessible_description()
            .as_deref()
            .is_some_and(|d| d.contains("Stores the refresh token in ")
                && d.contains("sends Spotify data only to Spotify and keeps no listening history."))
    );
    rig.press("Open Spotify Developer Dashboard");
    rig.press("Privacy policy");
    assert_eq!(*opened.borrow(), [DASHBOARD_URL, PRIVACY_URL]);
    assert_eq!(
        source.take_intents(),
        [
            SpotifyPageIntent::OpenDashboard,
            SpotifyPageIntent::OpenPrivacy,
        ]
    );

    // Phase: Authorizing (waiting; Cancel enabled; Client ID & switch disabled)
    source.set_model(fixtures::authorizing());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Waiting for Spotify…"));
    assert_eq!(
        rig.one("Spotify on", AccessibleRole::Switch)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        rig.one("Client ID", AccessibleRole::TextInput)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        rig.one("Waiting for Spotify…", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    rig.press("Cancel Spotify sign-in");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::CancelConnect]);

    // Phase: Connected
    source.set_model(fixtures::connected());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Connected"));
    assert!(rig.has("Playback preview"));
    rig.press("Disconnect Spotify");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::Disconnect]);

    // Phase: Reconnect (status + Details + Reconnect Spotify button)
    source.set_model(fixtures::reconnect());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.text_containing("Spotify needs you to sign in again. Reconnect Spotify."));
    assert!(!rig.text_containing("invalid_grant"));
    rig.press("Details");
    rig.until("details expanded", |r| r.text_containing("invalid_grant"));
    rig.press("Reconnect Spotify");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::Reconnect]);

    // Phase: RateLimited
    source.set_model(fixtures::rate_limited());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Rate limited"));
    assert!(rig.text_containing("Spotify received too many requests. Retry in 45 s."));
    rig.press("Retry Spotify");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::Retry]);

    // Phase: Quota
    source.set_model(fixtures::quota());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Request limit reached"));
    assert!(
        rig.text_containing(
            "This Spotify developer account reached its request limit. Retry later."
        )
    );

    // Phase: Error (403 AccessRefused and PremiumRequired)
    source.set_model(fixtures::access_error());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Problem"));
    assert!(rig.text_containing("Spotify refused access."));
    assert!(rig.text_containing("Spotify Developer Dashboard"));

    source.set_model(fixtures::premium_error());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.text_containing("Spotify Premium is required for playback controls."));

    // About page also links Privacy policy safely to PRIVACY_URL.
    opened.borrow_mut().clear();
    rig.go(Page::Settings, "about");
    rig.until("About page", |r| r.has("Privacy policy"));
    rig.press("Privacy policy");
    assert_eq!(*opened.borrow(), [PRIVACY_URL]);
}

#[test]
fn copy_redirect_uri_writes_registered_uri_and_announces_copied() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::setup());
    let copied = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let sink = copied.clone();
    rig.screens.set_spotify_clipboard(Arc::new(move |text| {
        sink.lock().push(text.to_owned());
        Ok(())
    }));

    open_spotify(&rig);
    assert!(!rig.has("Copied"));
    source.take_intents();

    rig.press("Copy Redirect URI");
    rig.until("Copied feedback", |r| r.has("Copied"));

    assert_eq!(*copied.lock(), [REDIRECT_URI]);
    assert!(!spotify(&rig).get_copy_feedback_error());
    assert_eq!(source.take_intents(), [SpotifyPageIntent::CopyRedirectUri]);

    // The Redirect URI field is a selectable read-only text input holding the exact URI.
    let uri_field = rig.one("Redirect URI", AccessibleRole::TextInput);
    assert_eq!(uri_field.accessible_value().as_deref(), Some(REDIRECT_URI));
    assert_eq!(uri_field.accessible_read_only(), Some(true));

    // A clipboard failure surfaces a critical error (never green).
    rig.screens
        .set_spotify_clipboard(Arc::new(|_| Err("clipboard busy".into())));
    rig.press("Copy Redirect URI");
    rig.until("copy failure feedback", |r| {
        r.text_containing("Couldn't copy. Select the Redirect URI and copy it.")
    });
    assert!(spotify(&rig).get_copy_feedback_error());
}

#[test]
fn physical_esp32_device_disables_spotify_presets_with_model_reason() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::esp32_unavailable());
    open_spotify(&rig);

    let expected_reason = UnavailableReason::PhysicalDevice.message();
    assert!(rig.text_containing(expected_reason));
    for label in ["Add Now playing to Layout", "Add Up next to Layout"] {
        let button = rig.one(label, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(false), "{label}");
        assert_eq!(
            button.accessible_description().as_deref(),
            Some(expected_reason),
            "{label}"
        );
    }

    // On Virtual Device (eligible), both presets enable and emit AddPreset.
    source.set_model(fixtures::connected());
    rig.screens.refresh();
    settle(&rig.app);
    source.take_intents();
    rig.press("Add Now playing to Layout");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::AddPreset(PresetId::NowPlaying)]
    );
}

#[test]
fn playback_preview_controls_like_targets_queue_playlists_and_disabled_guards() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::connected());
    open_spotify(&rig);
    source.take_intents();

    let track_key = RowKey {
        generation: 7,
        index: 0,
    };
    let queue_key = RowKey {
        generation: 7,
        index: 1,
    };
    let desk_key = RowKey {
        generation: 7,
        index: 10,
    };
    let speaker_key = RowKey {
        generation: 7,
        index: 11,
    };
    let playlist_key = RowKey {
        generation: 7,
        index: 20,
    };

    // Cover image decoded from synthetic JPEG.
    assert!(spotify(&rig).get_playback().has_cover);

    // Spotify's prescribed link wording switches between installed and absent app.
    assert!(rig.has("Listen on Spotify: Night Drive"));
    rig.press("Listen on Spotify: Night Drive");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::OpenContent(track_key)]
    );
    spotify(&rig).set_app_installed(false);
    settle(&rig.app);
    assert!(rig.has("Get Spotify Free: Night Drive"));
    spotify(&rig).set_app_installed(true);
    settle(&rig.app);

    // Full metadata disclosure shows untruncated Track, Artist and Album.
    rig.press("Show full metadata");
    rig.until("full metadata panel", |r| {
        r.has("Close full metadata")
            && r.text_containing("Track: Night Drive")
            && r.text_containing("Artist: The Midnight Signals")
            && r.text_containing("Album: Harbour Lights (Deluxe)")
    });
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::ShowFullMetadata(track_key)]
    );
    rig.press("Close full metadata");
    rig.until("full metadata closed", |r| !r.has("Close full metadata"));

    // Playback transport, shuffle, repeat, volume, and Like.
    rig.press("Previous track");
    rig.press("Pause");
    rig.press("Next track");
    rig.press("Shuffle");
    rig.press("Repeat");
    rig.press("Increase volume");
    rig.press("Remove from Liked Songs");
    assert_eq!(
        source.take_intents(),
        [
            SpotifyPageIntent::PlaybackAction {
                key: track_key,
                action: PlaybackIntent::Previous,
            },
            SpotifyPageIntent::PlaybackAction {
                key: track_key,
                action: PlaybackIntent::Pause,
            },
            SpotifyPageIntent::PlaybackAction {
                key: track_key,
                action: PlaybackIntent::Next,
            },
            SpotifyPageIntent::PlaybackAction {
                key: track_key,
                action: PlaybackIntent::Shuffle(false),
            },
            SpotifyPageIntent::PlaybackAction {
                key: track_key,
                action: PlaybackIntent::Repeat(RepeatMode::Track),
            },
            SpotifyPageIntent::SetVolume {
                key: track_key,
                percent: 70,
            },
            SpotifyPageIntent::SetSaved {
                key: track_key,
                saved: false,
            },
        ]
    );

    // Targets: Refresh, active target has no Switch, valid target switches, restricted is disabled.
    rig.press("Refresh playback devices");
    rig.press("Switch playback to Living Room Speaker");
    assert_eq!(
        rig.one("Switch playback to Car Stereo", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    assert_eq!(
        source.take_intents(),
        [
            SpotifyPageIntent::RefreshTargets,
            SpotifyPageIntent::TransferPlayback(speaker_key),
        ]
    );

    // Up next item link emits OpenContent with the queue row's key.
    rig.press("Listen on Spotify: Signal Path");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::OpenContent(queue_key)]
    );

    // Playlist shortcuts: start, remove, and add new shortcut.
    rig.press("Play Deep Focus");
    rig.press("Remove Deep Focus");
    assert_eq!(
        source.take_intents(),
        [
            SpotifyPageIntent::StartPlaylist {
                shortcut: playlist_key,
                target: desk_key,
            },
            SpotifyPageIntent::RemovePlaylist(playlist_key),
        ]
    );

    assert_eq!(
        rig.one("Add playlist shortcut", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "empty form keeps Add shortcut disabled"
    );
    rig.one("Playlist shortcut label", AccessibleRole::TextInput)
        .set_accessible_value("Morning Jazz");
    rig.one("Playlist URI or link", AccessibleRole::TextInput)
        .set_accessible_value("spotify:playlist:37i9dQZF1DX0SM0LYsmbMT");
    rig.press("Add playlist shortcut");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::SetPlaylist {
            label: "Morning Jazz".into(),
            uri: "spotify:playlist:37i9dQZF1DX0SM0LYsmbMT".into(),
        }]
    );

    // Disabling allowed controls disables transport, volume and Like buttons.
    let mut restricted = fixtures::connected();
    restricted.playback.allowed.clear();
    restricted.playback.saved = SavedState::Unknown;
    restricted.playback.allowed.insert(PlaybackControl::Play);
    restricted.playback.playing = false;
    source.set_model(restricted);
    rig.screens.refresh();
    settle(&rig.app);
    for label in [
        "Previous track",
        "Next track",
        "Shuffle",
        "Repeat",
        "Decrease volume",
        "Increase volume",
        "Save to Liked Songs",
    ] {
        assert_eq!(
            rig.one(label, AccessibleRole::Button).accessible_enabled(),
            Some(false),
            "{label} should be disabled when disallowed"
        );
    }
    assert_eq!(
        rig.one("Play", AccessibleRole::Button).accessible_enabled(),
        Some(true)
    );
}

#[test]
fn keyboard_focus_activates_disclosure_and_copy_and_tile_reflects_phases() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::setup());
    let copied = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
    let sink = copied.clone();
    rig.screens.set_spotify_clipboard(Arc::new(move |text| {
        sink.lock().push(text.to_owned());
        Ok(())
    }));

    // Catalog tile reflects phase labels cleanly.
    rig.go(Page::Plugins, "");
    rig.until("Spotify tile", |r| has_tile(r, "Spotify"));
    assert_eq!(
        tile(&rig, "Spotify").accessible_label().as_deref(),
        Some("Spotify, Not set up")
    );

    source.set_model(fixtures::connected());
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(
        tile(&rig, "Spotify").accessible_label().as_deref(),
        Some("Spotify, Connected")
    );

    source.set_model(fixtures::access_error());
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(
        tile(&rig, "Spotify").accessible_label().as_deref(),
        Some("Spotify, Problem: needs attention")
    );

    // Open Setup and verify keyboard Tab + Enter interaction.
    source.set_model(fixtures::setup());
    rig.screens.refresh();
    open_spotify(&rig);

    // Move focus from Client ID -> selectable Redirect URI -> Copy Redirect URI -> press Space.
    rig.one("Client ID", AccessibleRole::TextInput)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    send_key(&rig, Key::Tab);
    assert!(rig.app.ui.global::<Theme>().get_via_keyboard());
    send_key(&rig, Key::Tab);
    send_key(&rig, Key::Space);
    rig.until("Copy activated by keyboard", |r| r.has("Copied"));
    assert_eq!(*copied.lock(), [REDIRECT_URI]);

    // Next Tab stop is the setup disclosure; Return expands it.
    send_key(&rig, Key::Tab);
    send_key(&rig, Key::Return);
    rig.until("setup disclosure opened by keyboard", |r| {
        r.text_containing("Select Web API when prompted")
    });
}

#[test]
fn at_the_largest_text_size_spotify_fits_the_narrowest_window() {
    let rig = Rig::start(500.0);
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
    let source = install_fixture(&rig, fixtures::setup());
    rig.go(Page::Plugins, "");
    rig.until("Audio tab", |r| has_tile(r, "Media"));
    pick_tab(&rig, "Audio");
    rig.until("Spotify in Audio tab", |r| has_tile(r, "Spotify"));
    press_tile(&rig, "Spotify");
    rig.until("Spotify page open", |r| {
        page_id(r) == "spotify" && spotify(r).get_loaded() && r.has("Connection")
    });
    rig.press("How to set up Spotify");
    settle(&rig.app);
    assert_fits(&rig, 500.0, "Spotify setup at 2.25x");

    source.set_model(fixtures::long_metadata());
    rig.screens.refresh();
    settle(&rig.app);
    assert_fits(&rig, 500.0, "Spotify connected long metadata at 2.25x");

    rig.press("Show full metadata");
    settle(&rig.app);
    assert_fits(&rig, 500.0, "Spotify full metadata open at 2.25x");
}

#[test]
fn connect_and_dispatch_errors_show_critical_notice_instead_of_failing_silently() {
    let rig = Rig::start(960.0);
    // Default PlaceholderSource: enabling, entering a Client ID, and clicking Connect must show
    // a plain error notice rather than doing nothing.
    open_spotify(&rig);
    rig.one("Spotify on", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    rig.until("setup phase on PlaceholderSource", |r| {
        spotify(r).get_phase() == "setup"
    });
    rig.one("Client ID", AccessibleRole::TextInput)
        .set_accessible_value("placeholder-client-id");
    rig.until("Connect enabled", |r| {
        r.one("Connect Spotify", AccessibleRole::Button)
            .accessible_enabled()
            == Some(true)
    });
    rig.press("Connect Spotify");
    rig.until("unavailable error shown in notice", |r| {
        r.text_containing("Spotify isn't available right now. Restart Open TouchDeck, then retry.")
    });
    assert_eq!(spotify(&rig).get_notice_severity(), "error");

    // A source returning another SpotifyError also surfaces it with error severity, and a
    // subsequent successful intent clears the local dispatch error.
    let source = install_fixture(&rig, fixtures::setup());
    source.set_next_error(Some(td_host::integrations::spotify::SpotifyError::Transport));
    rig.press("Connect Spotify");
    rig.until("transport error shown in notice", |r| {
        r.text_containing("Can't reach Spotify. Check the internet connection, then retry.")
    });
    assert_eq!(spotify(&rig).get_notice_severity(), "error");

    rig.press("Connect Spotify");
    rig.until("notice cleared on success", |r| {
        spotify(r).get_notice().is_empty()
    });
}

#[test]
fn mock_startup_opens_plugin_spotify() {
    let rig = Rig::start_at(960.0, Some("plugin:spotify"), |_| {});
    assert_eq!(rig.app.ui.get_page(), Page::Plugins);
    rig.until("plugin:spotify opened", |r| {
        page_id(r) == "spotify" && r.has("Spotify on")
    });
}

/// Renders native Windows software snapshots of every required Spotify UI state across light,
/// dark and High contrast themes and 1x / 2.25x text scales into `TOUCHDECK_SNAPSHOT_DIR`.
#[cfg(all(windows, feature = "mock"))]
#[test]
#[ignore = "renders native Windows snapshots into TOUCHDECK_SNAPSHOT_DIR"]
fn spotify_ui_snapshots() {
    use crate::look::{Look, apply};
    use slint::{
        PhysicalSize,
        winit_030::{
            SlintEvent,
            winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows},
        },
    };
    use std::{env, fs, path::PathBuf};

    let dir = PathBuf::from(env::var_os("TOUCHDECK_SNAPSHOT_DIR").expect("TOUCHDECK_SNAPSHOT_DIR"));
    fs::create_dir_all(&dir).unwrap();

    let mut builder = EventLoop::<SlintEvent>::with_user_event();
    builder.with_any_thread(true);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("software".into())
        .with_winit_event_loop_builder(builder)
        .select()
        .unwrap();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let temp = tempfile::tempdir().unwrap();
    let mut config = Config::mock(temp.path().join("data"));
    config.devices = td_companion::devices::Config::mock(None);
    let companion = runtime.block_on(Companion::start(config)).unwrap();
    let handle = companion.handle();

    let app = App::new(Options {
        data_dir: temp.path().join("data"),
        config: td_core::app_dirs::Dirs {
            config: temp.path().join("config"),
        },
        close_to_tray: false,
    })
    .unwrap();
    let screens = app.connect(&handle, runtime.handle());
    let source = Arc::new(FixtureSource::new(fixtures::setup()));
    screens.set_spotify_source(source.clone());

    let cases: Vec<(
        &str,
        &str,
        td_host::integrations::spotify::SpotifyPageModel,
        bool,
        &str,
        f32,
        u32,
        u32,
    )> = vec![
        // Catalog in Audio (light, dark, high contrast)
        (
            "catalog-light-1x.png",
            "plugins",
            fixtures::setup(),
            false,
            "light",
            1.0,
            1280,
            900,
        ),
        (
            "catalog-dark-1x.png",
            "plugins",
            fixtures::connected(),
            false,
            "dark",
            1.0,
            1280,
            900,
        ),
        (
            "catalog-hc-1x.png",
            "plugins",
            fixtures::connected(),
            true,
            "dark",
            1.0,
            1280,
            900,
        ),
        // Setup in light, dark, high contrast, 1x and 2.25x
        (
            "setup-light-1x.png",
            "plugin:spotify",
            fixtures::setup(),
            false,
            "light",
            1.0,
            1280,
            960,
        ),
        (
            "setup-dark-1x.png",
            "plugin:spotify",
            fixtures::setup(),
            false,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "setup-hc-1x.png",
            "plugin:spotify",
            fixtures::setup(),
            true,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "setup-light-2.25x.png",
            "plugin:spotify",
            fixtures::setup(),
            false,
            "light",
            2.25,
            1920,
            1200,
        ),
        // Connected in light, dark, high contrast, 1x and 2.25x
        (
            "connected-light-1x.png",
            "plugin:spotify",
            fixtures::connected(),
            false,
            "light",
            1.0,
            1280,
            1680,
        ),
        (
            "connected-dark-1x.png",
            "plugin:spotify",
            fixtures::connected(),
            false,
            "dark",
            1.0,
            1280,
            1680,
        ),
        (
            "connected-hc-1x.png",
            "plugin:spotify",
            fixtures::connected(),
            true,
            "dark",
            1.0,
            1280,
            1680,
        ),
        (
            "connected-dark-2.25x.png",
            "plugin:spotify",
            fixtures::connected(),
            false,
            "dark",
            2.25,
            1920,
            2400,
        ),
        // Waiting (authorizing) in light, dark, high contrast
        (
            "waiting-light-1x.png",
            "plugin:spotify",
            fixtures::authorizing(),
            false,
            "light",
            1.0,
            1280,
            900,
        ),
        (
            "waiting-dark-1x.png",
            "plugin:spotify",
            fixtures::authorizing(),
            false,
            "dark",
            1.0,
            1280,
            900,
        ),
        (
            "waiting-hc-1x.png",
            "plugin:spotify",
            fixtures::authorizing(),
            true,
            "dark",
            1.0,
            1280,
            900,
        ),
        // Rate-limited in light, dark, high contrast
        (
            "rate-limited-light-1x.png",
            "plugin:spotify",
            fixtures::rate_limited(),
            false,
            "light",
            1.0,
            1280,
            900,
        ),
        (
            "rate-limited-dark-1x.png",
            "plugin:spotify",
            fixtures::rate_limited(),
            false,
            "dark",
            1.0,
            1280,
            900,
        ),
        (
            "rate-limited-hc-1x.png",
            "plugin:spotify",
            fixtures::rate_limited(),
            true,
            "dark",
            1.0,
            1280,
            900,
        ),
        // Access error (403) in light, dark, high contrast + ESP32 preset reason
        (
            "access-error-light-1x.png",
            "plugin:spotify",
            fixtures::access_error(),
            false,
            "light",
            1.0,
            1280,
            960,
        ),
        (
            "access-error-dark-1x.png",
            "plugin:spotify",
            fixtures::access_error(),
            false,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "access-error-hc-1x.png",
            "plugin:spotify",
            fixtures::access_error(),
            true,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "esp32-unavailable-dark-1x.png",
            "plugin:spotify",
            fixtures::esp32_unavailable(),
            false,
            "dark",
            1.0,
            1280,
            1680,
        ),
        // Long metadata at 1x and 2.25x in light, dark, high contrast (including 2560px width check)
        (
            "long-metadata-light-1x.png",
            "plugin:spotify",
            fixtures::long_metadata(),
            false,
            "light",
            1.0,
            1280,
            1680,
        ),
        (
            "long-metadata-dark-1x.png",
            "plugin:spotify",
            fixtures::long_metadata(),
            false,
            "dark",
            1.0,
            1280,
            1680,
        ),
        (
            "long-metadata-hc-2.25x.png",
            "plugin:spotify",
            fixtures::long_metadata(),
            true,
            "dark",
            2.25,
            1920,
            2400,
        ),
        (
            "long-metadata-light-2.25x.png",
            "plugin:spotify",
            fixtures::long_metadata(),
            false,
            "light",
            2.25,
            2560,
            2400,
        ),
    ];

    app.open_page("plugins");
    app.ui.show().unwrap();

    let index = std::cell::Cell::new(0usize);
    let phase_ready = std::cell::Cell::new(false);
    let ui_weak = app.ui.as_weak();
    let screens_rc = screens.clone();
    let source_arc = source.clone();
    let out_dir = dir.clone();

    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(120),
        move || {
            let Some(ui) = ui_weak.upgrade() else {
                return;
            };
            let i = index.get();
            if i >= cases.len() {
                let _ = slint::quit_event_loop();
                return;
            }
            let (filename, page_name, ref model, hc, scheme_name, scale, w, h) = cases[i];
            if !phase_ready.get() {
                if slint::Model::row_count(&ui.global::<Integrations>().get_rows()) == 0 {
                    screens_rc.refresh();
                    return;
                }
                if page_name == "plugins" {
                    screens_rc.navigate(crate::nav::Tab::Plugins, "");
                } else {
                    screens_rc.navigate(crate::nav::Tab::Plugins, "plugin:spotify");
                }
                ui.window().set_size(PhysicalSize::new(w, h));
                ui.set_appearance(if scheme_name == "dark" {
                    slint::language::ColorScheme::Dark
                } else {
                    slint::language::ColorScheme::Light
                });
                apply(
                    &ui,
                    &Look {
                        text_scale: scale,
                        high_contrast: hc,
                        ..Default::default()
                    },
                );
                source_arc.set_model(model.clone());
                screens_rc.refresh();
                phase_ready.set(true);
            } else {
                let shot = ui.window().take_snapshot().expect("snapshot renders");
                crate::write_png(
                    &out_dir.join(filename),
                    shot.as_bytes(),
                    shot.width(),
                    shot.height(),
                )
                .expect("snapshot writes");
                phase_ready.set(false);
                index.set(i + 1);
            }
        },
    );

    slint::run_event_loop().unwrap();
    app.ui.hide().unwrap();
    runtime.block_on(companion.shutdown());
}
