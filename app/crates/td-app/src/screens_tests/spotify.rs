//! Headless Slint tests for the Spotify Plugin catalog entry, setup, every connection phase,
//! copy feedback, safe links, ESP32 preset gating, playback preview, disabled controls,
//! keyboard interaction, and layout caps.
use super::integrations::{has_tile, pick_tab, press_tile, tile, tile_state};
use super::*;
use crate::{
    Integrations, Spotify,
    screens::spotify::{ContentLinks, FixtureSource, VOLUME_HOLD, fixtures},
};
use slint::Model;
use std::{cell::RefCell, sync::Arc};
use td_host::integrations::spotify::{
    DASHBOARD_URL, PRIVACY_URL, SpotifyError,
    model::{
        BusyAction, PlaybackControl, PlaybackIntent, PresetId, RepeatMode, RowKey, SavedState,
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

    // Opening the page emits PreviewVisible(true) and leaves Live's demand alone.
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
    assert!(source.demands().is_empty());

    // Going back emits PreviewVisible(false).
    rig.press("Back to Plugins");
    rig.until("back on Plugins list", |r| {
        r.app.ui.get_sub().is_empty() && has_tile(r, "Spotify")
    });
    assert!(
        source
            .take_intents()
            .contains(&SpotifyPageIntent::PreviewVisible(false))
    );
    assert!(source.demands().is_empty());
}

#[test]
fn a_source_that_attaches_while_the_page_is_open_hears_the_preview() {
    let rig = Rig::start(960.0);
    install_fixture(&rig, fixtures::off());
    open_spotify(&rig);
    // The Companion's source attaches after the page opened, as it does at startup.
    let late = install_fixture(&rig, fixtures::off());
    assert!(
        late.take_intents()
            .contains(&SpotifyPageIntent::PreviewVisible(true)),
        "the late source never heard that the page is showing its preview"
    );
}

#[test]
fn a_grant_without_the_like_scopes_asks_to_reconnect_with_the_reconnect_action() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::connected());
    open_spotify(&rig);
    assert!(!rig.text_containing("Reconnect Spotify to use Like."));
    let mut model = fixtures::connected();
    model.like_needs_reconnect = true;
    model.can_connect = true;
    source.set_model(model);
    rig.screens.refresh();
    settle(&rig.app);
    assert!(spotify(&rig).get_like_needs_reconnect());
    assert!(rig.text_containing("Reconnect Spotify to use Like."));
    source.take_intents();
    rig.press("Reconnect Spotify");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::Reconnect]);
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
                && d.contains(
                    "sends Spotify data only to Spotify and keeps no listening history."
                ))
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

    // Phase: Authorizing (waiting; badge appears once, Cancel enabled, no duplicate disabled button)
    source.set_model(fixtures::authorizing());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Waiting for Spotify…"));
    assert_eq!(
        rig.app
            .ui
            .root_element()
            .query_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .find_all()
            .into_iter()
            .filter(|e| e.accessible_label().as_deref() == Some("Waiting for Spotify…"))
            .count(),
        0,
        "Waiting for Spotify… must not appear twice as both badge and disabled button"
    );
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
    rig.press("Cancel Spotify sign-in");
    assert_eq!(source.take_intents(), [SpotifyPageIntent::CancelConnect]);

    // Phase: Connected (no green "Connected" dot beside title; setup fields collapse behind disclosure)
    source.set_model(fixtures::connected());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(
        !rig.has("Connected"),
        "no Connected badge beside page title"
    );
    assert!(rig.has("Playback preview"));
    assert!(
        !rig.has("Copy Redirect URI"),
        "setup fields start collapsed while connected"
    );
    rig.press("Connection details");
    rig.until("connection details expanded", |r| {
        r.has("Copy Redirect URI") && r.has("Client ID")
    });
    rig.press("Connection details");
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

    // Phase: RateLimited (Retry is disabled during the cooldown, enabled once can_retry flips true)
    source.set_model(fixtures::rate_limited());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Rate limited"));
    assert!(rig.text_containing("Spotify received too many requests. Retry in 45 s."));
    assert_eq!(
        rig.one("Retry Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "Retry must be disabled during rate-limit cooldown"
    );
    let mut after_cooldown = fixtures::rate_limited();
    after_cooldown.can_retry = true;
    source.set_model(after_cooldown);
    rig.screens.refresh();
    settle(&rig.app);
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

    // Phase: Error (403 AccessRefused and PremiumRequired without duplicating the banner)
    source.set_model(fixtures::access_error());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(rig.has("Problem"));
    assert!(rig.text_containing("Spotify refused access."));
    assert!(rig.text_containing("Spotify Developer Dashboard"));

    let mut dup_premium = fixtures::premium_error();
    dup_premium.notice = Some(td_host::integrations::spotify::model::PageNotice {
        generation: 9,
        action: Some(td_host::integrations::spotify::model::BusyAction::Playback),
        severity: td_host::integrations::spotify::model::NoticeSeverity::Error,
        message: dup_premium.status.clone(),
        details: None,
    });
    source.set_model(dup_premium);
    rig.screens.refresh();
    settle(&rig.app);
    let premium_banners = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Text)
        .find_all()
        .into_iter()
        .filter(|e| {
            e.accessible_label()
                .as_deref()
                .is_some_and(|l| l.contains("Spotify Premium is required"))
        })
        .count();
    assert_eq!(premium_banners, 1, "premium error must not render twice");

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
    // The source says the presets are eligible (connected, no Device known to it). Plugging a
    // physical Device is all it takes for the page to refuse them with the model's reason.
    let source = install_fixture(&rig, fixtures::connected());
    rig.plug("mock0001", BoardKind::Device);
    open_spotify(&rig);

    let expected_reason = UnavailableReason::PhysicalDevice.message();
    rig.until("the physical Device's reason", |r| {
        r.one("Add Now playing to Layout", AccessibleRole::Button)
            .accessible_enabled()
            == Some(false)
    });
    // Shared reason renders once under Tiles, not repeated per preset row.
    let shown_count = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Text)
        .find_all()
        .into_iter()
        .filter(|e| e.accessible_label().as_deref() == Some(expected_reason))
        .count();
    assert_eq!(shown_count, 1, "shared ESP32 reason should appear once");
    for label in ["Add Now playing to Layout", "Add Up next to Layout"] {
        let button = rig.one(label, AccessibleRole::Button);
        assert_eq!(button.accessible_enabled(), Some(false), "{label}");
        assert_eq!(
            button.accessible_description().as_deref(),
            Some(expected_reason),
            "{label}"
        );
    }
    source.take_intents();
    rig.one("Add Now playing to Layout", AccessibleRole::Button)
        .invoke_accessible_default_action();
    settle(&rig.app);
    assert!(
        !source
            .take_intents()
            .contains(&SpotifyPageIntent::AddPreset(PresetId::NowPlaying)),
        "a refused preset is never added"
    );
}

#[test]
fn without_a_device_the_models_eligibility_stands() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::connected());
    open_spotify(&rig);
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
    rig.press("Previous");
    rig.press("Pause");
    rig.press("Next");
    rig.press("Shuffle on");
    rig.press("Repeat all");
    rig.press("Volume up");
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
        .set_accessible_value("not-a-playlist");
    // When the source rejects the playlist, the draft stays populated and an error notice appears.
    source.set_next_error(Some(
        td_host::integrations::spotify::SpotifyError::InvalidPlaylist,
    ));
    rig.press("Add playlist shortcut");
    rig.until("invalid playlist error shown", |r| {
        r.text_containing("That doesn't look like a Spotify playlist URI or link.")
    });
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
    assert_eq!(spotify(&rig).get_draft_playlist_label(), "Morning Jazz");
    assert_eq!(spotify(&rig).get_draft_playlist_uri(), "not-a-playlist");
    source.take_intents();

    // The source accepting the send isn't enough: the draft clears once it lists the shortcut.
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
    assert_eq!(spotify(&rig).get_draft_playlist_label(), "Morning Jazz");
    let mut listed = fixtures::connected();
    listed
        .playlists
        .push(td_host::integrations::spotify::model::PlaylistRow {
            key: RowKey {
                generation: 7,
                index: 22,
            },
            label: "Morning Jazz".into(),
            can_start: true,
        });
    source.set_model(listed);
    rig.screens.refresh();
    settle(&rig.app);
    assert!(spotify(&rig).get_draft_playlist_label().is_empty());
    assert!(spotify(&rig).get_draft_playlist_uri().is_empty());
    source.set_model(fixtures::connected());
    rig.screens.refresh();
    settle(&rig.app);

    // Active target is computed in Rust across any number of targets (not capped at 4).
    let mut many_targets = fixtures::connected();
    many_targets.targets = (0..6u32)
        .map(
            |i| td_host::integrations::spotify::model::ConnectTargetRow {
                key: RowKey {
                    generation: 9,
                    index: 100 + i,
                },
                name: format!("Speaker {i}"),
                active: i == 5,
                restricted: false,
                supports_volume: true,
                can_transfer: true,
            },
        )
        .collect();
    source.set_model(many_targets);
    rig.screens.refresh();
    settle(&rig.app);
    source.take_intents();
    rig.press("Play Deep Focus");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::StartPlaylist {
            shortcut: playlist_key,
            target: RowKey {
                generation: 9,
                index: 105,
            },
        }]
    );

    // Idle with no targets shows the empty targets hint once (naming Refresh, not Retry).
    let mut idle_no_targets = fixtures::connected();
    idle_no_targets.playback.available = false;
    idle_no_targets.targets.clear();
    source.set_model(idle_no_targets);
    rig.screens.refresh();
    settle(&rig.app);
    let empty_target_hints = rig
        .app
        .ui
        .root_element()
        .query_descendants()
        .match_accessible_role(AccessibleRole::Text)
        .find_all()
        .into_iter()
        .filter(|e| {
            e.accessible_label()
                .as_deref()
                .is_some_and(|l| l.contains("Open Spotify on a playback device"))
        })
        .count();
    assert_eq!(
        empty_target_hints, 1,
        "empty playback device hint should appear once"
    );
    assert!(rig.text_containing("Open Spotify on a playback device, then refresh."));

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
        "Previous",
        "Next",
        "Shuffle on",
        "Repeat all",
        "Volume down",
        "Volume up",
        "Save to Liked Songs",
    ] {
        assert_eq!(
            rig.one(label, AccessibleRole::Button).accessible_enabled(),
            Some(false),
            "{label} should be disabled when disallowed"
        );
    }
    assert_eq!(
        rig.one("Volume", AccessibleRole::Slider)
            .accessible_enabled(),
        Some(false),
        "the volume slider should be disabled when disallowed"
    );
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
    // PlaceholderSource, the fallback without a Companion source: enabling, entering a Client ID,
    // and clicking Connect must show a plain error notice rather than doing nothing.
    rig.screens.use_spotify_placeholder();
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
    // Restarting brings the same placeholder back, so the message offers no restart.
    rig.until("unavailable error shown in notice", |r| {
        r.text_containing("Spotify isn't available in this build yet.")
    });
    assert!(!rig.text_containing("Restart Open TouchDeck"));
    assert_eq!(spotify(&rig).get_notice_severity(), "error");

    // A source returning another SpotifyError also surfaces it with error severity, and a
    // subsequent successful intent clears the local dispatch error.
    let source = install_fixture(&rig, fixtures::setup());
    source.set_next_error(Some(
        td_host::integrations::spotify::SpotifyError::Transport,
    ));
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
fn pending_flag_disables_interactive_controls() {
    let rig = Rig::start(960.0);
    let mut model = fixtures::connected();
    model.pending = true;
    let source = install_fixture(&rig, model);
    open_spotify(&rig);

    // Put a draft in place so Add playlist shortcut would otherwise be enabled.
    spotify(&rig).set_draft_playlist_label("Focus".into());
    spotify(&rig).set_draft_playlist_uri("spotify:playlist:abc".into());
    settle(&rig.app);

    assert_eq!(
        rig.one("Spotify on", AccessibleRole::Switch)
            .accessible_enabled(),
        Some(false),
        "switch disabled while pending"
    );
    for label in [
        "Disconnect Spotify",
        "Previous",
        "Pause",
        "Next",
        "Remove from Liked Songs",
        "Shuffle on",
        "Repeat all",
        "Volume down",
        "Volume up",
        "Refresh playback devices",
        "Switch playback to Living Room Speaker",
        "Play Deep Focus",
        "Remove Deep Focus",
        "Add playlist shortcut",
        "Add Now playing to Layout",
        "Add Up next to Layout",
    ] {
        assert_eq!(
            rig.one(label, AccessibleRole::Button).accessible_enabled(),
            Some(false),
            "{label} must be disabled while pending"
        );
    }
    for input in ["Playlist shortcut label", "Playlist URI or link"] {
        assert_eq!(
            rig.one(input, AccessibleRole::TextInput)
                .accessible_enabled(),
            Some(false),
            "{input} must be disabled while pending"
        );
    }
    assert_eq!(
        rig.one("Volume", AccessibleRole::Slider)
            .accessible_enabled(),
        Some(false),
        "the volume slider must be disabled while pending"
    );

    // In setup/error phases with pending=true, Client ID, Connect and Retry are also disabled.
    let mut setup_pending = fixtures::setup();
    setup_pending.pending = true;
    setup_pending.can_retry = true;
    source.set_model(setup_pending);
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(
        rig.one("Client ID", AccessibleRole::TextInput)
            .accessible_enabled(),
        Some(false),
        "Client ID disabled while pending"
    );
    assert_eq!(
        rig.one("Connect Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "Connect Spotify disabled while pending"
    );
    assert_eq!(
        rig.one("Retry Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false),
        "Retry Spotify disabled while pending"
    );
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
        // Connect error notice in light, dark, high contrast
        (
            "connect-error-light-1x.png",
            "plugin:spotify",
            fixtures::connect_error(),
            false,
            "light",
            1.0,
            1280,
            960,
        ),
        (
            "connect-error-dark-1x.png",
            "plugin:spotify",
            fixtures::connect_error(),
            false,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "connect-error-hc-1x.png",
            "plugin:spotify",
            fixtures::connect_error(),
            true,
            "dark",
            1.0,
            1280,
            960,
        ),
        (
            "esp32-unavailable-light-1x.png",
            "plugin:spotify",
            fixtures::esp32_unavailable(),
            false,
            "light",
            1.0,
            1280,
            1680,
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
        (
            "esp32-unavailable-hc-1x.png",
            "plugin:spotify",
            fixtures::esp32_unavailable(),
            true,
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

    // Only the states this round changed when TOUCHDECK_SPOTIFY_SNAPSHOTS=r3.
    let only_r3 = env::var("TOUCHDECK_SPOTIFY_SNAPSHOTS").is_ok_and(|v| v == "r3");
    let mut cases = cases;
    if only_r3 {
        cases.retain(|case| {
            [
                "connect-error",
                "esp32-unavailable",
                "rate-limited",
                "connected-dark-1x",
            ]
            .iter()
            .any(|name| case.0.starts_with(name))
        });
    }
    for (name, model) in [
        ("connected-problem", fixtures::connected_problem()),
        ("placeholder", fixtures::placeholder_unavailable()),
    ] {
        for (scheme, hc, label) in [
            ("light", false, "light"),
            ("dark", false, "dark"),
            ("dark", true, "hc"),
        ] {
            cases.push((
                Box::leak(format!("{name}-{label}-1x.png").into_boxed_str()),
                "plugin:spotify",
                model.clone(),
                hc,
                scheme,
                1.0,
                1280,
                960,
            ));
        }
    }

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

#[test]
fn a_failed_action_shows_over_the_last_message() {
    let rig = Rig::start(960.0);
    let mut model = fixtures::connected();
    model.notice = Some(td_host::integrations::spotify::model::PageNotice {
        generation: 3,
        action: None,
        severity: td_host::integrations::spotify::model::NoticeSeverity::Info,
        message: "Added to Liked Songs".into(),
        details: None,
    });
    let source = install_fixture(&rig, model);
    open_spotify(&rig);
    assert!(rig.text_containing("Added to Liked Songs"));
    source.set_next_error(Some(td_host::integrations::spotify::SpotifyError::Busy));
    rig.press("Next");
    rig.until("the Busy error shown", |r| {
        r.text_containing("Another Spotify action is already running.")
    });
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
}

#[test]
fn spotify_page_uses_companions_source_when_present() {
    use td_host::integrations::spotify::{model::ConnectionPhase, source::SpotifySource};

    let rig = Rig::start(960.0);
    let companion_spotify = rig
        .handle()
        .integrations()
        .spotify()
        .expect("Companion exposes Spotify source");
    assert!(!companion_spotify.page().enabled);

    open_spotify(&rig);
    // Turning Spotify on via the page must drive the Companion's real source, not PlaceholderSource.
    rig.one("Spotify on", AccessibleRole::Switch)
        .invoke_accessible_default_action();
    rig.until("Companion Spotify enabled and in setup phase", |r| {
        companion_spotify.page().enabled
            && companion_spotify.page().phase == ConnectionPhase::Setup
            && spotify(r).get_phase() == "setup"
    });

    // Editing Client ID via the page must persist into the Companion's source.
    let valid_id = "0123456789abcdef0123456789abcdef";
    rig.one("Client ID", AccessibleRole::TextInput)
        .set_accessible_value(valid_id);
    rig.until("Companion Spotify received Client ID", |r| {
        companion_spotify.page().client_id == valid_id
            && companion_spotify.page().can_connect
            && spotify(r).get_can_connect()
    });

    // Changes made directly on the Companion's source reflect on the page on refresh.
    companion_spotify
        .dispatch(SpotifyPageIntent::SetEnabled(false))
        .unwrap();
    rig.until("page reflects Companion Spotify disabled", |r| {
        !spotify(r).get_enabled() && spotify(r).get_phase() == "off"
    });
}

#[test]
fn a_connected_status_with_a_problem_is_red_and_never_green() {
    let rig = Rig::start(960.0);
    let mut model = fixtures::connected();
    model.status = "Can't reach Spotify. Check the internet connection, then retry.".into();
    model.details = Some("Transport".into());
    let source = install_fixture(&rig, model);
    open_spotify(&rig);
    assert!(rig.text_containing("Can't reach Spotify."));
    assert_eq!(spotify(&rig).get_status_severity(), "error");

    // Nothing else in the connected phase reads as an error, and nothing is ever "success".
    let mut quiet = fixtures::connected();
    quiet.status = "Spotify changed while you clicked. Retry the action.".into();
    source.set_model(quiet);
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(spotify(&rig).get_status_severity(), "info");
    for model in [
        fixtures::access_error(),
        fixtures::quota(),
        fixtures::premium_error(),
    ] {
        source.set_model(model);
        rig.screens.refresh();
        settle(&rig.app);
        assert_eq!(spotify(&rig).get_status_severity(), "error");
    }
}

#[test]
fn notice_severity_comes_from_the_model_not_its_words() {
    use td_host::integrations::spotify::model::{NoticeSeverity, PageNotice};
    let rig = Rig::start(960.0);
    // An info notice reworded in copy, shown during an error phase, stays info.
    let mut model = fixtures::access_error();
    model.notice = Some(PageNotice {
        generation: 4,
        action: Some(BusyAction::SavedState),
        severity: NoticeSeverity::Info,
        message: "Saved to your library".into(),
        details: None,
    });
    let source = install_fixture(&rig, model);
    open_spotify(&rig);
    assert!(rig.text_containing("Saved to your library"));
    assert_eq!(spotify(&rig).get_notice_severity(), "info");

    // A failure without details in a connected phase is still an error.
    let mut model = fixtures::connected();
    model.notice = Some(PageNotice {
        generation: 5,
        action: Some(BusyAction::Playback),
        severity: NoticeSeverity::Error,
        message: "Open Spotify on a playback device, then retry.".into(),
        details: None,
    });
    source.set_model(model);
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
}

#[test]
fn the_playlist_draft_waits_for_the_source_through_old_notices_and_late_errors() {
    use td_host::integrations::spotify::model::{NoticeSeverity, PageNotice, PlaylistRow};
    let rig = Rig::start(960.0);
    let playlist_error = |generation| {
        PageNotice {
        generation,
        action: Some(BusyAction::Playlist),
        severity: NoticeSeverity::Error,
        message: "That doesn't look like a Spotify playlist URI or link. Copy it from Spotify, then retry.".into(),
        details: None,
    }
    };
    // An old Playlist error is still on the model from an earlier try.
    let mut model = fixtures::connected();
    model.notice = Some(playlist_error(40));
    let source = install_fixture(&rig, model.clone());
    open_spotify(&rig);
    let fill = |label: &str, uri: &str| {
        rig.one("Playlist shortcut label", AccessibleRole::TextInput)
            .set_accessible_value(label);
        rig.one("Playlist URI or link", AccessibleRole::TextInput)
            .set_accessible_value(uri);
    };

    // A later send the source lists clears the draft despite the old notice.
    fill("Morning Jazz", "spotify:playlist:37i9dQZF1DX0SM0LYsmbMT");
    rig.press("Add playlist shortcut");
    assert_eq!(spotify(&rig).get_draft_playlist_label(), "Morning Jazz");
    model.playlists.push(PlaylistRow {
        key: RowKey {
            generation: 7,
            index: 22,
        },
        label: "Morning Jazz".into(),
        can_start: true,
    });
    source.set_model(model.clone());
    rig.screens.refresh();
    settle(&rig.app);
    assert!(spotify(&rig).get_draft_playlist_label().is_empty());
    assert!(spotify(&rig).get_draft_playlist_uri().is_empty());

    // A send the source refuses later keeps the draft, and the error shows.
    fill("Night Jazz", "spotify:playlist:fixture-night");
    rig.press("Add playlist shortcut");
    model.notice = Some(playlist_error(41));
    source.set_model(model.clone());
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(spotify(&rig).get_draft_playlist_label(), "Night Jazz");
    assert_eq!(
        spotify(&rig).get_draft_playlist_uri(),
        "spotify:playlist:fixture-night"
    );
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
}

#[test]
fn retry_follows_the_sources_rate_limit_cooldown() {
    use std::time::Duration;
    use td_host::integrations::spotify::{
        SpotifyError,
        source::{Spotify as SpotifySourceImpl, fake},
    };
    let rig = Rig::start(960.0);
    let fakes = fake::Rig::default();
    let source = Arc::new(SpotifySourceImpl::manual(fakes.deps()));
    rig.screens.set_spotify_source(source.clone());
    open_spotify(&rig);
    fakes.api.fail(SpotifyError::RateLimited {
        retry_after: Some(Duration::from_secs(60)),
    });
    for _ in 0..30 {
        if source.engine().page().phase
            == td_host::integrations::spotify::model::ConnectionPhase::RateLimited
        {
            break;
        }
        source.engine().step();
        fakes.clock.advance(Duration::from_secs(1));
    }
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(spotify(&rig).get_phase(), "rate-limited");
    let retry = rig.one("Retry Spotify", AccessibleRole::Button);
    assert_eq!(retry.accessible_enabled(), Some(false));

    // Partway through the cooldown Retry stays closed; once it ends Retry opens.
    fakes.clock.advance(Duration::from_secs(30));
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(
        rig.one("Retry Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(false)
    );
    fakes.clock.advance(Duration::from_secs(40));
    rig.screens.refresh();
    settle(&rig.app);
    assert_eq!(
        rig.one("Retry Spotify", AccessibleRole::Button)
            .accessible_enabled(),
        Some(true)
    );
}

/// The page's preview never overwrites the Pages Live reports, so opening and closing it adds
/// no playback poll on top of the 15 s cadence.
#[test]
fn opening_and_closing_the_page_adds_no_playback_poll() {
    use std::time::Duration;
    use td_host::integrations::spotify::{
        model::PlaybackState,
        source::{Demand, Spotify as SpotifySourceImpl, SpotifySource, Surface, VisiblePage, fake},
    };
    let rig = Rig::start(960.0);
    let fakes = fake::Rig::default();
    let source = Arc::new(SpotifySourceImpl::manual(fakes.deps()));
    rig.screens.set_spotify_source(source.clone());
    fakes
        .api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    // What Live's round sets each time: a Virtual Device showing Now playing.
    let live = || {
        source.set_demand(Demand {
            pages: vec![VisiblePage {
                device_id: "virtual".into(),
                session: 1,
                page_id: "p".into(),
                surface: Surface::VirtualDevice,
                now_playing: true,
                up_next: false,
            }],
            plugin_preview: false,
            queue_preview: false,
        })
    };
    let run = |seconds: u64| {
        for _ in 0..seconds {
            source.engine().step();
            fakes.clock.advance(Duration::from_secs(1));
        }
        source.engine().step();
    };
    live();
    run(2);
    assert_eq!(fakes.api.count("playback"), 1);
    fakes.api.take_calls();

    open_spotify(&rig);
    run(1);
    live();
    rig.press("Back to Plugins");
    rig.until("back on the Plugins list", |r| {
        r.app.ui.get_sub().is_empty() && has_tile(r, "Spotify")
    });
    run(1);
    live();
    run(6);
    assert_eq!(
        fakes.api.count("playback"),
        0,
        "no playback poll before the 15 s cadence: {:?}",
        fakes.api.calls()
    );
}

const TRACK: RowKey = RowKey {
    generation: 7,
    index: 0,
};

/// The connected fixture's page with the window tall enough that every control takes the pointer.
fn open_connected(rig: &Rig) -> Arc<FixtureSource> {
    rig.app
        .ui
        .window()
        .set_size(LogicalSize::new(960.0, 6000.0));
    let source = install_fixture(rig, fixtures::connected());
    open_spotify(rig);
    source.take_intents();
    source
}

fn show_model(
    rig: &Rig,
    source: &FixtureSource,
    model: td_host::integrations::spotify::SpotifyPageModel,
) {
    source.set_model(model);
    rig.screens.refresh();
    settle(&rig.app);
}

fn volume_value(rig: &Rig) -> String {
    rig.one("Volume", AccessibleRole::Slider)
        .accessible_value()
        .unwrap_or_default()
        .to_string()
}

fn rest_volume_keys(rig: &Rig) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(300));
    settle(&rig.app);
}

/// Lets the page's opening slide finish, so the slider's position stays where it was measured.
fn let_the_page_rest(rig: &Rig) {
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(1));
    settle(&rig.app);
}

/// Lets the page's hold on a level it sent run out with no new report.
fn expire_volume_hold(rig: &Rig) {
    i_slint_backend_testing::mock_elapsed_time(VOLUME_HOLD + Duration::from_millis(100));
    settle(&rig.app);
}

fn set_volume(percent: u8) -> SpotifyPageIntent {
    SpotifyPageIntent::SetVolume {
        key: TRACK,
        percent,
    }
}

fn playback(intent: PlaybackIntent) -> SpotifyPageIntent {
    SpotifyPageIntent::PlaybackAction {
        key: TRACK,
        action: intent,
    }
}

/// The flicker: a volume press made the source busy, and the page greyed out every control,
/// "Add to Layout" and the playlist fields too, until the command ended. A queued command must
/// leave the page's models, enabled controls and focus as they were.
#[test]
fn a_volume_update_keeps_the_models_the_controls_and_the_focus() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);
    let page = spotify(&rig);
    let up_next = page.get_up_next();
    let targets = page.get_targets();
    let playlists = page.get_playlists();
    let presets = page.get_presets();
    let rows = (
        up_next.row_count(),
        targets.row_count(),
        playlists.row_count(),
        presets.row_count(),
    );

    // A person types a shortcut label, then presses Volume up while the field keeps focus.
    rig.focus_and_type("Playlist shortcut label", "Foc");
    settle(&rig.app);
    rig.press("Volume up");
    assert_eq!(source.take_intents(), [set_volume(70)]);

    // The source answers with the new level while the command is still running.
    let mut model = fixtures::connected();
    model.playback.volume_percent = Some(70);
    model.pending = true;
    model.busy_action = Some(BusyAction::Playback);
    show_model(&rig, &source, model);

    let page = spotify(&rig);
    assert_eq!(page.get_playback().volume_percent, 70);
    assert!(page.get_up_next() == up_next, "Up next keeps its model");
    assert!(page.get_targets() == targets, "targets keep their model");
    assert!(
        page.get_playlists() == playlists,
        "playlists keep their model"
    );
    assert!(page.get_presets() == presets, "presets keep their model");
    assert_eq!(
        (
            up_next.row_count(),
            targets.row_count(),
            playlists.row_count(),
            presets.row_count(),
        ),
        rows
    );
    for label in [
        "Disconnect Spotify",
        "Previous",
        "Pause",
        "Next",
        "Shuffle on",
        "Repeat all",
        "Volume down",
        "Volume up",
        "Remove from Liked Songs",
        "Refresh playback devices",
        "Switch playback to Living Room Speaker",
        "Play Deep Focus",
        "Remove Deep Focus",
        "Add Now playing to Layout",
        "Add Up next to Layout",
    ] {
        assert_eq!(
            rig.one(label, AccessibleRole::Button).accessible_enabled(),
            Some(true),
            "{label} must stay enabled while a queued command runs"
        );
    }
    for input in ["Playlist shortcut label", "Playlist URI or link"] {
        assert_eq!(
            rig.one(input, AccessibleRole::TextInput)
                .accessible_enabled(),
            Some(true),
            "{input} must stay enabled while a queued command runs"
        );
    }
    assert_eq!(
        rig.one("Spotify on", AccessibleRole::Switch)
            .accessible_enabled(),
        Some(true)
    );

    // Focus never moved: the next key still lands in the label field.
    let window = rig.app.ui.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: "x".into() });
    window.dispatch_event(WindowEvent::KeyReleased { text: "x".into() });
    settle(&rig.app);
    let label = spotify(&rig).get_draft_playlist_label();
    assert!(
        label.len() == 4 && label.contains('x'),
        "the typed key reached the label field: {label:?}"
    );
}

#[test]
fn each_playback_icon_sends_its_command_and_repeat_cycles() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);

    // Playing, shuffle on, repeat all, volume 65.
    rig.press("Previous");
    rig.press("Pause");
    rig.press("Next");
    rig.press("Shuffle on");
    rig.press("Repeat all");
    rig.press("Volume down");
    rig.press("Volume up");
    // Up steps from the 60 just sent, which the page shows until Spotify reports again.
    assert_eq!(
        source.take_intents(),
        [
            playback(PlaybackIntent::Previous),
            playback(PlaybackIntent::Pause),
            playback(PlaybackIntent::Next),
            playback(PlaybackIntent::Shuffle(false)),
            playback(PlaybackIntent::Repeat(RepeatMode::Track)),
            set_volume(60),
            set_volume(65),
        ]
    );

    // Paused with shuffle off: Play and Shuffle off name the other state.
    let mut paused = fixtures::connected();
    paused.playback.playing = false;
    paused.playback.shuffle = Some(false);
    show_model(&rig, &source, paused);
    rig.press("Play");
    rig.press("Shuffle off");
    assert_eq!(
        source.take_intents(),
        [
            playback(PlaybackIntent::Play),
            playback(PlaybackIntent::Shuffle(true)),
        ]
    );

    // Repeat cycles off → all → one → off, and its name says the mode it is in.
    for (mode, name, next) in [
        (RepeatMode::Off, "Repeat off", RepeatMode::Context),
        (RepeatMode::Context, "Repeat all", RepeatMode::Track),
        (RepeatMode::Track, "Repeat one", RepeatMode::Off),
    ] {
        let mut model = fixtures::connected();
        model.playback.repeat = Some(mode);
        show_model(&rig, &source, model);
        rig.press(name);
        assert_eq!(
            source.take_intents(),
            [playback(PlaybackIntent::Repeat(next))],
            "{name} moves to the next mode"
        );
    }

    // The steps are 5 % and stop at the ends.
    let mut low = fixtures::connected();
    low.playback.volume_percent = Some(3);
    show_model(&rig, &source, low);
    rig.press("Volume down");
    assert_eq!(source.take_intents(), [set_volume(0)]);
}

#[test]
fn a_slider_drag_sends_one_level_when_let_go() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);
    assert_eq!(volume_value(&rig), "65%");

    let slider = rig.one("Volume", AccessibleRole::Slider);
    let origin = slider.absolute_position();
    let size = slider.size();
    let y = origin.y + size.height / 2.0;
    let at = |fraction: f32| slint::LogicalPosition::new(origin.x + size.width * fraction, y);
    let window = rig.app.ui.window();
    let left = slint::platform::PointerEventButton::Left;
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at(0.2),
        button: left,
    });
    for step in 1..=12 {
        window.dispatch_event(WindowEvent::PointerMoved {
            position: at(0.2 + 0.05 * step as f32),
        });
    }
    assert!(
        source.take_intents().is_empty(),
        "a drag sends nothing while it moves"
    );
    window.dispatch_event(WindowEvent::PointerReleased {
        position: at(0.8),
        button: left,
    });
    settle(&rig.app);

    let sent = source.take_intents();
    assert_eq!(sent.len(), 1, "one request for the whole drag: {sent:?}");
    let SpotifyPageIntent::SetVolume { key, percent } = sent[0].clone() else {
        panic!("expected SetVolume, got {sent:?}");
    };
    assert_eq!(key, TRACK);
    assert!((78..=88).contains(&percent), "let go near 80 %: {percent}");
    // Nothing more follows once the drag rests.
    rest_volume_keys(&rig);
    assert!(source.take_intents().is_empty());
}

/// The number beside the slider. The readout is quiet to screen readers, so this reads the
/// slider's value text, which `spotify.slint` builds from the same `shown` level as the readout.
fn volume_readout(rig: &Rig) -> String {
    rig.one("Volume", AccessibleRole::Slider)
        .accessible_value()
        .unwrap_or_default()
        .to_string()
}

/// The operator saw the number stay put until the drag was let go. It follows the pointer now,
/// while the request still waits for the release.
#[test]
fn the_volume_number_follows_a_drag_before_it_is_let_go() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);
    let_the_page_rest(&rig);
    assert_eq!(volume_readout(&rig), "65%");

    let slider = rig.one("Volume", AccessibleRole::Slider);
    let origin = slider.absolute_position();
    let size = slider.size();
    let y = origin.y + size.height / 2.0;
    let at = |fraction: f32| slint::LogicalPosition::new(origin.x + size.width * fraction, y);
    let window = rig.app.ui.window();
    let left = slint::platform::PointerEventButton::Left;
    // No `settle` until the release: its pointer move to (-1, -1) would drag the thumb to 0.
    window.dispatch_event(WindowEvent::PointerMoved { position: at(0.2) });
    window.dispatch_event(WindowEvent::PointerPressed {
        position: at(0.2),
        button: left,
    });
    let pressed: u8 = volume_readout(&rig)
        .trim_end_matches('%')
        .parse()
        .expect("a number");
    assert!((8..=26).contains(&pressed), "pressed near 20 %: {pressed}");

    let mut last = pressed;
    for step in 1..=6 {
        window.dispatch_event(WindowEvent::PointerMoved {
            position: at(0.2 + 0.1 * step as f32),
        });
        let shown = volume_readout(&rig);
        assert_eq!(shown, volume_value(&rig), "the number matches the thumb");
        let level: u8 = shown.trim_end_matches('%').parse().expect("a number");
        assert!(
            level > last,
            "the number rises with the pointer: {level} after {last}"
        );
        last = level;
    }
    assert!((74..=90).contains(&last), "dragged near 80 %: {last}");
    assert!(
        source.take_intents().is_empty(),
        "nothing is sent before the drag is let go"
    );

    window.dispatch_event(WindowEvent::PointerReleased {
        position: at(0.8),
        button: left,
    });
    settle(&rig.app);
    assert_eq!(source.take_intents(), [set_volume(last)]);
    rest_volume_keys(&rig);
    assert!(source.take_intents().is_empty(), "one request for the drag");
}

/// After a release the thumb and the number jumped back to the old level until Spotify's next
/// report. They keep the level sent until a report arrives or the hold ends.
#[test]
fn the_volume_sent_stays_shown_until_spotify_reports_or_the_hold_ends() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);
    let mut quiet = fixtures::connected();
    quiet.playback.volume_percent = Some(20);
    show_model(&rig, &source, quiet.clone());
    let_the_page_rest(&rig);
    assert_eq!(volume_readout(&rig), "20%");

    let window = rig.app.ui.window();
    let left = slint::platform::PointerEventButton::Left;
    let drag_to_80 = || {
        let slider = rig.one("Volume", AccessibleRole::Slider);
        let origin = slider.absolute_position();
        let size = slider.size();
        let y = origin.y + size.height / 2.0;
        let at = |fraction: f32| slint::LogicalPosition::new(origin.x + size.width * fraction, y);
        window.dispatch_event(WindowEvent::PointerMoved { position: at(0.5) });
        window.dispatch_event(WindowEvent::PointerPressed {
            position: at(0.5),
            button: left,
        });
        window.dispatch_event(WindowEvent::PointerMoved { position: at(0.8) });
        window.dispatch_event(WindowEvent::PointerReleased {
            position: at(0.8),
            button: left,
        });
        settle(&rig.app);
        let sent = source.take_intents();
        let [SpotifyPageIntent::SetVolume { percent, .. }] = sent.as_slice() else {
            panic!("expected one SetVolume, got {sent:?}");
        };
        let percent = *percent;
        assert!((74..=90).contains(&percent), "let go near 80 %: {percent}");
        format!("{percent}%")
    };

    // Released: both stay at the level sent while the model still says 20, through refreshes.
    let sent = drag_to_80();
    assert_eq!(volume_readout(&rig), sent);
    assert_eq!(volume_value(&rig), sent);
    show_model(&rig, &source, quiet.clone());
    i_slint_backend_testing::mock_elapsed_time(Duration::from_secs(2));
    settle(&rig.app);
    assert_eq!(volume_readout(&rig), sent, "held while no report arrives");
    assert_eq!(volume_value(&rig), sent);

    // A report arrives: the page shows what Spotify says, even though it differs.
    let mut answered = fixtures::connected();
    answered.playback.volume_percent = Some(37);
    show_model(&rig, &source, answered.clone());
    assert_eq!(volume_readout(&rig), "37%");
    assert_eq!(volume_value(&rig), "37%");

    // No report at all: the reported level comes back once the hold ends.
    let sent = drag_to_80();
    assert_eq!(volume_readout(&rig), sent);
    show_model(&rig, &source, answered);
    assert_eq!(volume_value(&rig), sent);
    expire_volume_hold(&rig);
    assert_eq!(volume_readout(&rig), "37%");
    assert_eq!(volume_value(&rig), "37%");
}

/// The Like button was shorter than the playback icons beside it. It shares their box now.
#[test]
fn the_like_button_is_the_size_of_the_other_playback_buttons() {
    // The one Button carrying any of these labels (a toggle's label follows its state).
    let button = |rig: &Rig, labels: &[&str]| {
        let found: Vec<_> = labels
            .iter()
            .flat_map(|label| rig.labelled(label))
            .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
            .collect();
        assert_eq!(found.len(), 1, "one Button labelled one of {labels:?}");
        found.into_iter().next().unwrap()
    };
    let check = |rig: &Rig, scale: &str| {
        let like = button(rig, &["Remove from Liked Songs", "Save to Liked Songs"]);
        let like = like.size();
        let others: [&[&str]; 4] = [
            &["Previous"],
            &["Shuffle on", "Shuffle off"],
            &["Repeat off", "Repeat all", "Repeat one"],
            &["Volume down"],
        ];
        for labels in others {
            let size = button(rig, labels).size();
            assert_eq!(
                (like.width, like.height),
                (size.width, size.height),
                "Like matches {labels:?} at {scale}"
            );
        }
        assert_eq!(like.width, like.height, "Like is square at {scale}");
    };

    let rig = Rig::start(960.0);
    open_connected(&rig);
    check(&rig, "1x");

    look::apply(
        &rig.app.ui,
        &look::Look {
            text_scale: 2.25,
            ..Default::default()
        },
    );
    settle(&rig.app);
    check(&rig, "2.25x");
}

#[test]
fn volume_keys_step_one_and_ten_percent_and_send_once_they_rest() {
    let rig = Rig::start(960.0);
    let source = open_connected(&rig);
    // A click gives the slider the keys (and sends the level clicked).
    rig.one("Volume", AccessibleRole::Slider)
        .mock_single_click(slint::platform::PointerEventButton::Left);
    settle(&rig.app);
    source.take_intents();
    // Spotify reports nothing new, so the level clicked gives way to its 65 once the hold ends.
    expire_volume_hold(&rig);
    assert_eq!(volume_value(&rig), "65%");

    // Arrows step 1 %: the slider shows each step and sends nothing until the keys rest.
    send_key(&rig, Key::RightArrow);
    send_key(&rig, Key::RightArrow);
    send_key(&rig, Key::UpArrow);
    assert_eq!(volume_value(&rig), "68%");
    assert!(source.take_intents().is_empty(), "held keys don't flood");
    rest_volume_keys(&rig);
    assert_eq!(source.take_intents(), [set_volume(68)]);
    assert_eq!(volume_value(&rig), "68%", "the level sent stays shown");

    // Page Up and Page Down step 10 %, from the 68 just sent.
    send_key(&rig, Key::PageUp);
    assert_eq!(volume_value(&rig), "78%");
    send_key(&rig, Key::PageDown);
    send_key(&rig, Key::PageDown);
    assert_eq!(volume_value(&rig), "58%");
    rest_volume_keys(&rig);
    assert_eq!(source.take_intents(), [set_volume(58)]);

    send_key(&rig, Key::LeftArrow);
    send_key(&rig, Key::DownArrow);
    rest_volume_keys(&rig);
    assert_eq!(source.take_intents(), [set_volume(56)]);
}

#[test]
fn unreadable_settings_say_so_and_never_show_the_save_message() {
    let rig = Rig::start(960.0);
    let source = install_fixture(&rig, fixtures::setup());
    open_spotify(&rig);
    // lane-1 variant
    source.set_next_error(Some(SpotifyError::SettingsUnreadable));
    rig.press("Connect Spotify");
    rig.until("the read message", |r| {
        r.text_containing("Spotify's settings on this PC couldn't be read.")
    });
    assert!(rig.text_containing("Paste your Client ID again, then reconnect."));
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
    assert!(!rig.text_containing("Couldn't save"));
}

#[test]
fn listen_on_spotify_opens_the_checked_link_and_nothing_else() {
    let rig = Rig::start(960.0);
    let opened = Rc::new(RefCell::new(Vec::<String>::new()));
    let record = opened.clone();
    rig.app
        .ui
        .on_open_url(move |url| record.borrow_mut().push(url.into()));
    let source = open_connected(&rig);
    let queue_key = RowKey {
        generation: 7,
        index: 1,
    };
    let track_url = "https://open.spotify.com/track/fixtureTrack0000000001";
    let links: ContentLinks = Rc::new(move |key: RowKey| {
        if key == TRACK {
            Ok(track_url.to_owned())
        } else if key == queue_key {
            // A link that only looks like Spotify's.
            Ok("https://open.spotify.com.evil.example/track/x".to_owned())
        } else {
            Err(SpotifyError::Stale)
        }
    });
    rig.screens.set_spotify_links(links);

    rig.press("Listen on Spotify: Night Drive");
    assert_eq!(*opened.borrow(), [track_url]);
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::OpenContent(TRACK)]
    );

    rig.press("Listen on Spotify: Signal Path");
    assert_eq!(opened.borrow().len(), 1, "an unchecked link opens nothing");
    assert_eq!(
        source.take_intents(),
        [SpotifyPageIntent::OpenContent(queue_key)]
    );
    assert_eq!(spotify(&rig).get_notice_severity(), "error");
}
