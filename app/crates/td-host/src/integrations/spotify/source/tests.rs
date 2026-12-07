//! Source behaviour on a fake clock with a fake Web API and token source. Nothing here reaches Spotify.

use super::super::model::{
    BusyAction, ConnectionPhase, NoticeSeverity, PlaybackIntent, PlaybackState, PresetId,
    RepeatMode, RowKey, SavedState, SpotifyError, SpotifyPageIntent, UnavailableReason,
};
use super::engine::{FOLLOW_UP_DELAY, RequestKind, RequestMeter, SKIP_RECHECK_DELAY};
use super::fake::{FakeClock, Rig, TARGET};
use super::*;
use std::time::{Duration, Instant};
use td_core::live::LiveValue;

const S: fn(u64) -> Duration = Duration::from_secs;
const MS: fn(u64) -> Duration = Duration::from_millis;

fn rig() -> (Rig, Spotify) {
    let rig = Rig::default();
    let spotify = Spotify::manual(rig.deps());
    (rig, spotify)
}

fn page(device: &str, surface: Surface, now_playing: bool, up_next: bool) -> VisiblePage {
    VisiblePage {
        device_id: device.into(),
        session: 1,
        page_id: "p".into(),
        surface,
        now_playing,
        up_next,
    }
}

fn show(spotify: &Spotify, pages: Vec<VisiblePage>) {
    spotify.set_demand(Demand {
        pages,
        plugin_preview: false,
        queue_preview: false,
    });
}

fn now_playing(spotify: &Spotify) {
    show(
        spotify,
        vec![page("virtual", Surface::VirtualDevice, true, false)],
    );
}

/// Steps the source through `total` of fake time, waking exactly when it asks to.
fn run_for(clock: &FakeClock, spotify: &Spotify, total: Duration) {
    let end = clock.now() + total;
    for _ in 0..10_000 {
        let next = spotify.engine().step();
        let now = clock.now();
        match next {
            Some(at) if at <= now => continue,
            Some(at) if at <= end => clock.set(at),
            _ => {
                clock.set(end);
                spotify.engine().step();
                return;
            }
        }
    }
    panic!("the source never settled");
}

fn key(spotify: &Spotify) -> RowKey {
    spotify.page().playback.key.expect("a playback row")
}

fn text(spotify: &Spotify, stream: &str) -> String {
    spotify
        .live()
        .into_iter()
        .find(|sample| sample.stream == stream)
        .and_then(|sample| match sample.value {
            LiveValue::Text(text) => Some(text),
            _ => None,
        })
        .unwrap_or_default()
}

fn number(spotify: &Spotify, stream: &str) -> Option<f64> {
    spotify
        .live()
        .into_iter()
        .find(|sample| sample.stream == stream)
        .and_then(|sample| match sample.value {
            LiveValue::Number(value) => Some(value),
            _ => None,
        })
}

/// Presses a Now playing part, or with a value drags that stream, as a Device does, and steps the
/// source until Spotify answers.
fn press(
    spotify: &std::sync::Arc<Spotify>,
    name: &'static str,
    value: Option<f64>,
) -> Result<(), crate::integrations::ControlError> {
    let pressing = spotify.clone();
    let handle = std::thread::spawn(move || match value {
        Some(value) => crate::integrations::Control::set(&*pressing, "", name, value),
        None => crate::integrations::Control::act(&*pressing, "", name, S(5)),
    });
    while !handle.is_finished() {
        spotify.engine().step();
        std::thread::yield_now();
    }
    handle.join().unwrap()
}

fn playing(rig: &Rig, spotify: &Spotify) {
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    now_playing(spotify);
    run_for(&rig.clock, spotify, S(2));
    assert_eq!(text(spotify, "title"), "Track A");
}

// ---- Demand ---------------------------------------------------------------------------------------

#[test]
fn nothing_is_requested_without_a_visible_spotify_tile() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(600));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn the_first_demand_fetches_a_sample_at_once() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    now_playing(&spotify);
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["playback"]);
    assert_eq!(text(&spotify, "title"), "Track A");
    assert_eq!(text(&spotify, "artist"), "Fixture Artist");
}

#[test]
fn two_visible_pages_share_one_poll_cadence() {
    let count = |pages: usize| {
        let (rig, spotify) = rig();
        rig.api
            .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
        show(
            &spotify,
            (0..pages)
                .map(|n| page(&format!("virtual-{n}"), Surface::VirtualDevice, true, false))
                .collect(),
        );
        run_for(&rig.clock, &spotify, S(60));
        rig.api.count("playback")
    };
    // 0, 15, 30, 45 and 60 seconds while playing.
    assert_eq!(count(1), 5);
    assert_eq!(count(2), 5);
}

#[test]
fn paused_and_idle_poll_more_slowly() {
    let count = |state: Option<PlaybackState>| {
        let (rig, spotify) = rig();
        if let Some(state) = state {
            rig.api.play("spotify:track:fixturea", "Track A", state);
        }
        now_playing(&spotify);
        run_for(&rig.clock, &spotify, S(120));
        rig.api.count("playback")
    };
    assert_eq!(count(Some(PlaybackState::Paused)), 5);
    assert_eq!(count(None), 3);
}

#[test]
fn jitter_stretches_each_interval() {
    let (rig, spotify) = rig();
    rig.clock.set_jitter(Duration::from_millis(1500));
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(32));
    // 0 and 16.5: the next falls at 33.
    assert_eq!(rig.api.count("playback"), 2);
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(rig.api.count("playback"), 3);
}

#[test]
fn a_page_change_stops_polling_and_the_data_expires() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    show(
        &spotify,
        vec![page("virtual", Surface::VirtualDevice, false, false)],
    );
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, CACHE_TTL + S(600));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
    assert_eq!(text(&spotify, "title"), "");
    assert!(!spotify.page().playback.available);
}

#[test]
fn a_disconnected_device_leaves_no_demand() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    show(&spotify, Vec::new());
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(600));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn a_page_shown_again_soon_waits_for_the_playback_floor() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    show(&spotify, Vec::new());
    spotify.engine().step();
    now_playing(&spotify);
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(rig.api.count("playback"), 0);
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("playback"), 1);
}

/// Connect comes only from the open Plugin page, so the first read goes out once sign-in finishes,
/// even when the page's PreviewVisible never reached the source and nothing was toggled.
#[test]
fn the_first_read_goes_out_when_sign_in_finishes() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.tokens.set_phase(ConnectionPhase::Setup);
    spotify.engine().step();
    spotify.dispatch(SpotifyPageIntent::Connect).unwrap();
    spotify.engine().step();
    assert_eq!(
        rig.api.calls(),
        Vec::<String>::new(),
        "nothing while authorizing"
    );
    // The browser sign-in finished.
    rig.tokens.set_phase(ConnectionPhase::Connected);
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["playback"]);
    assert_eq!(spotify.page().playback.title, "Track A");
}

/// Turning Spotify back on starts a new session, so its first read doesn't wait for the last
/// session's five-second playback floor.
#[test]
fn turning_spotify_back_on_reads_at_once() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(false))
        .unwrap();
    spotify.engine().step();
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(true))
        .unwrap();
    rig.api.take_calls();
    spotify.engine().step();
    assert_eq!(rig.api.count("playback"), 1);
    assert_eq!(text(&spotify, "title"), "Track A");
}

/// A new session also drops the last one's backoff: the read after Connect goes out at once.
#[test]
fn a_new_session_does_not_inherit_the_last_ones_backoff() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    for _ in 0..3 {
        rig.api.fail(SpotifyError::Transport);
    }
    now_playing(&spotify);
    // Reads at 0, 2 and 7 s fail, which backs off to 17 s.
    run_for(&rig.clock, &spotify, S(16));
    assert_eq!(rig.api.count("playback"), 3);
    rig.tokens.set_phase(ConnectionPhase::Reconnect);
    spotify.engine().step();
    rig.tokens.set_phase(ConnectionPhase::Connected);
    spotify.engine().step();
    assert_eq!(rig.api.count("playback"), 4);
    assert_eq!(text(&spotify, "title"), "Track A");
}

#[test]
fn a_physical_device_page_creates_no_demand() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    show(
        &spotify,
        vec![page("board", Surface::PhysicalDevice, true, true)],
    );
    run_for(&rig.clock, &spotify, S(120));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn off_or_unauthorized_makes_no_calls() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    now_playing(&spotify);
    for phase in [
        ConnectionPhase::Setup,
        ConnectionPhase::Authorizing,
        ConnectionPhase::Reconnect,
    ] {
        rig.tokens.set_phase(phase);
        run_for(&rig.clock, &spotify, S(120));
    }
    rig.tokens.set_phase(ConnectionPhase::Connected);
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(false))
        .unwrap();
    run_for(&rig.clock, &spotify, S(120));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
    assert!(spotify.live().is_empty());
}

#[test]
fn the_plugin_preview_is_demand_and_reads_up_next() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.set_up_next(&["Track B"]);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("playback"), 1);
    assert_eq!(rig.api.count("queue"), 1);
    assert_eq!(spotify.page().up_next[0].title, "Track B");
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(false))
        .unwrap();
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(300));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn a_playback_only_preview_does_not_read_up_next() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.set_up_next(&["Track B"]);

    let mut demand = Demand {
        plugin_preview: true,
        ..Demand::default()
    };
    spotify.set_demand(demand.clone());
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(text(&spotify, "title"), "Track A");
    assert_eq!(rig.api.count("queue"), 0);

    demand.queue_preview = true;
    spotify.set_demand(demand);
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("queue"), 1);
    assert_eq!(spotify.page().up_next[0].title, "Track B");
}

#[test]
fn up_next_keeps_its_floor_while_visible() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.set_up_next(&["Track B", "Track C"]);
    show(
        &spotify,
        vec![page("virtual", Surface::VirtualDevice, false, true)],
    );
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(text(&spotify, "up_next"), "Track B · Fixture Artist");
    // A new track asks for Up next again, but not within 30 seconds of the last read.
    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(25));
    assert_eq!(rig.api.count("queue"), 1);
    run_for(&rig.clock, &spotify, S(6));
    assert_eq!(rig.api.count("queue"), 2);
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("queue"), 4);
}

#[test]
fn saved_state_is_read_once_per_track_while_a_like_control_shows() {
    let (rig, spotify) = rig();
    *rig.api.saved.lock().unwrap() = true;
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    // An Up next Tile draws no Like control.
    show(
        &spotify,
        vec![page("virtual", Surface::VirtualDevice, false, true)],
    );
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("contains"), 0);
    // A Now playing Tile does: the shown track is read once, and each new track once more.
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("contains"), 1);
    assert_eq!(spotify.page().playback.saved, SavedState::Saved);
    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(20));
    assert_eq!(rig.api.count("contains"), 2);
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("contains"), 2);
    // A track heard again keeps its answer from the cache.
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(20));
    assert_eq!(text(&spotify, "title"), "Track A");
    assert_eq!(rig.api.count("contains"), 2);
    assert_eq!(number(&spotify, "liked"), Some(1.0));
}

#[test]
fn the_plugin_preview_also_reads_saved_state() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("contains"), 1);
    assert_eq!(spotify.page().playback.saved, SavedState::Unsaved);
}

#[test]
fn targets_load_on_request_with_a_floor() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    spotify.dispatch(SpotifyPageIntent::RefreshTargets).unwrap();
    run_for(&rig.clock, &spotify, S(2));
    spotify.dispatch(SpotifyPageIntent::RefreshTargets).unwrap();
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(rig.api.count("devices"), 1);
    run_for(&rig.clock, &spotify, S(5));
    assert_eq!(rig.api.count("devices"), 2);
    assert_eq!(spotify.page().targets.len(), 2);
}

#[test]
fn cover_art_is_fetched_once_per_new_art_without_a_token() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("artwork"), 1);
    let cover = spotify
        .live()
        .into_iter()
        .find(|sample| sample.stream == "cover")
        .unwrap();
    let LiveValue::Image(Some(id)) = cover.value else {
        panic!("no cover");
    };
    assert!(spotify.picture(&id).is_some());
}

// ---- Progress -------------------------------------------------------------------------------------

#[test]
fn artwork_clears_when_the_next_track_has_no_cover() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    assert!(spotify.page().playback.cover.is_some());

    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    rig.api
        .playback
        .lock()
        .unwrap()
        .as_mut()
        .and_then(|playback| playback.item.as_mut())
        .unwrap()
        .artwork_url = None;
    run_for(&rig.clock, &spotify, S(20));
    assert_eq!(spotify.page().playback.title, "Track B");
    assert!(spotify.page().playback.cover.is_none());
    assert!(spotify.live().iter().any(|sample| {
        sample.stream == "cover" && matches!(&sample.value, LiveValue::Image(None))
    }));

    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(20));
    assert!(spotify.page().playback.cover.is_some());
}

#[test]
fn progress_extrapolates_while_playing_and_stops_at_the_duration() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.playback.lock().unwrap().as_mut().unwrap().progress = Some(S(190));
    now_playing(&spotify);
    spotify.engine().step();
    rig.clock.advance(S(4));
    assert_eq!(spotify.page().playback.progress, Some(S(194)));
    rig.clock.advance(S(30));
    assert_eq!(spotify.page().playback.progress, Some(S(200)));
}

#[test]
fn a_predicted_track_end_polls_early_but_never_within_five_seconds() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.playback.lock().unwrap().as_mut().unwrap().progress = Some(S(198));
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(4));
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("playback"), 2);
}

// ---- Rate limits and failures --------------------------------------------------------------------

#[test]
fn a_429_honours_retry_after_plus_jitter_for_reads_and_writes() {
    let (rig, spotify) = rig();
    rig.clock.set_jitter(Duration::from_millis(500));
    playing(&rig, &spotify);
    let row = key(&spotify);
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(40)),
    });
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(17));
    assert_eq!(rig.api.calls(), ["playback"]);
    assert_eq!(spotify.page().phase, ConnectionPhase::RateLimited);
    assert!(matches!(
        spotify.dispatch(SpotifyPageIntent::PlaybackAction {
            key: row,
            action: PlaybackIntent::Next,
        }),
        Err(SpotifyError::RateLimited { .. })
    ));
    // The read at 15.5 waits 40 + 0.5: until 56.
    run_for(&rig.clock, &spotify, S(36));
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("playback"), 2);
    assert_eq!(spotify.page().phase, ConnectionPhase::Connected);
}

#[test]
fn a_429_keeps_retry_closed_until_the_cooldown_ends() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(60)),
    });
    // The failing read lands within these 17 s, so the cooldown ends 60 s after it.
    run_for(&rig.clock, &spotify, S(17));
    let page = spotify.page();
    assert_eq!(page.phase, ConnectionPhase::RateLimited);
    assert!(!page.can_retry, "Retry stays closed as the cooldown starts");
    rig.clock.advance(S(40));
    let page = spotify.page();
    assert_eq!(page.phase, ConnectionPhase::RateLimited);
    assert!(!page.can_retry, "Retry stays closed during the cooldown");
    rig.clock.advance(S(25));
    assert!(
        spotify.page().can_retry,
        "Retry opens once the cooldown ends"
    );
}

#[test]
fn a_429_without_retry_after_starts_at_30_seconds_and_doubles_to_10_minutes() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    for _ in 0..7 {
        rig.api
            .fail(SpotifyError::RateLimited { retry_after: None });
    }
    rig.api.take_calls();
    let mut at = Vec::new();
    let start = rig.clock.now();
    let mut seen = 0;
    while seen < 8 {
        run_for(&rig.clock, &spotify, S(1));
        let count = rig.api.count("playback");
        if count > seen {
            seen = count;
            at.push((rig.clock.now() - start).as_secs());
        }
    }
    let gaps: Vec<u64> = at.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(gaps, [30, 60, 120, 240, 480, 600, 600]);
}

#[test]
fn quota_exceeded_suspends_polling_until_a_manual_retry() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api
        .fail(SpotifyError::QuotaExceeded { retry_after: None });
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(16));
    assert_eq!(rig.api.calls(), ["playback"]);
    assert!(
        matches!(
            spotify.dispatch(SpotifyPageIntent::Retry),
            Err(SpotifyError::QuotaExceeded {
                retry_after: Some(_)
            })
        ),
        "Retry during the quota cooldown reports the quota"
    );
    run_for(&rig.clock, &spotify, S(3600));
    assert_eq!(rig.api.calls(), ["playback"]);
    let page = spotify.page();
    assert_eq!(page.phase, ConnectionPhase::Quota);
    assert!(page.can_retry);
    spotify.dispatch(SpotifyPageIntent::Retry).unwrap();
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["playback", "playback"]);
    assert_eq!(spotify.page().phase, ConnectionPhase::Connected);
}

#[test]
fn transient_failures_retry_once_then_back_off_from_5_to_120_seconds() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    for _ in 0..7 {
        rig.api.fail(SpotifyError::Transport);
    }
    rig.api.take_calls();
    let start = rig.clock.now();
    let (mut at, mut seen) = (Vec::new(), 0);
    while seen < 8 {
        run_for(&rig.clock, &spotify, S(1));
        let count = rig.api.count("playback");
        if count > seen {
            seen = count;
            at.push((rig.clock.now() - start).as_secs());
        }
    }
    let gaps: Vec<u64> = at.windows(2).map(|pair| pair[1] - pair[0]).collect();
    assert_eq!(gaps, [2, 5, 10, 20, 40, 80, 120]);
    assert!(!spotify.page().playback.stale);
}

#[test]
fn a_single_failed_read_retries_quietly_and_keeps_the_page_fresh() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api.take_calls();
    rig.api.fail_next("playback", SpotifyError::Transport);
    // The poll at 15 s fails, as one Spotify 5xx or a dropped connection does.
    run_for(&rig.clock, &spotify, S(13));
    assert_eq!(rig.api.calls(), ["playback"]);
    let page = spotify.page();
    assert_eq!(page.status, copy::CONNECTED);
    assert_eq!(page.details, None);
    assert!(!page.playback.stale);
    assert!(!page.can_retry);
    assert_eq!(text(&spotify, "title"), "Track A");
    // One retry, 2 s later.
    run_for(&rig.clock, &spotify, READ_RETRY - MS(1));
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, MS(1));
    assert_eq!(rig.api.count("playback"), 2);
    let page = spotify.page();
    assert_eq!(page.status, copy::CONNECTED);
    assert!(!page.playback.stale);
}

#[test]
fn a_second_failure_shows_the_error_and_stale_waits_for_two_missed_polls() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    for _ in 0..10 {
        rig.api.fail_next("playback", SpotifyError::Transport);
    }
    // The poll at 15 s and its retry at 17 s fail.
    run_for(&rig.clock, &spotify, S(15));
    assert_eq!(rig.api.count("playback"), 3);
    let page = spotify.page();
    assert_eq!(page.status, copy::UNREACHABLE);
    assert!(page.can_retry);
    assert!(!page.playback.stale, "the last good read is 17 s old");
    // Polls at 15 and 30 s were missed. Stale shows 2 intervals and the jitter after 0 s.
    let stale_after = STALE_INTERVALS * PLAYING_INTERVAL + POLL_JITTER;
    assert_eq!(stale_after, MS(31_500));
    run_for(&rig.clock, &spotify, S(14));
    assert!(
        !spotify.page().playback.stale,
        "31 s after the last good read"
    );
    run_for(&rig.clock, &spotify, S(1));
    assert!(spotify.page().playback.stale, "32 s after it");
}

#[test]
fn a_failed_liked_read_retries_once_and_leaves_playback_alone() {
    let (rig, spotify) = rig();
    *rig.api.saved.lock().unwrap() = true;
    rig.api.fail_next("contains", SpotifyError::Transport);
    // The Liked Songs read at 2 s fails.
    playing(&rig, &spotify);
    assert_eq!(rig.api.count("contains"), 1);
    let page = spotify.page();
    assert_eq!(page.status, copy::CONNECTED);
    assert!(!page.playback.stale);
    assert_eq!(number(&spotify, "liked"), None);
    // Its one retry at 4 s answers.
    run_for(&rig.clock, &spotify, READ_RETRY);
    assert_eq!(rig.api.count("contains"), 2);
    assert_eq!(number(&spotify, "liked"), Some(1.0));
    // The poll keeps its 15 s cadence: no backoff held it.
    run_for(&rig.clock, &spotify, S(11) - MS(1));
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, MS(1));
    assert_eq!(rig.api.count("playback"), 2);
}

#[test]
fn a_liked_read_that_fails_twice_leaves_like_unknown_until_the_next_track() {
    let (rig, spotify) = rig();
    rig.api.fail_next("contains", SpotifyError::Transport);
    rig.api.fail_next("contains", SpotifyError::Transport);
    playing(&rig, &spotify);
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("contains"), 2);
    assert_eq!(spotify.page().status, copy::CONNECTED);
    assert_eq!(number(&spotify, "liked"), None);
    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(20));
    assert_eq!(rig.api.count("contains"), 3);
    assert_eq!(number(&spotify, "liked"), Some(0.0));
}

#[test]
fn a_failed_up_next_read_retries_once_without_a_page_error() {
    let (rig, spotify) = rig();
    rig.api.set_up_next(&["Track B"]);
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.fail_next("queue", SpotifyError::Transport);
    show(
        &spotify,
        vec![page("virtual", Surface::VirtualDevice, false, true)],
    );
    // Playback at 0 s, cover art at 1 s and the failing queue read at 2 s.
    run_for(&rig.clock, &spotify, S(3));
    assert_eq!(rig.api.count("queue"), 1);
    assert_eq!(spotify.page().status, copy::CONNECTED);
    assert!(!spotify.page().playback.stale);
    assert_eq!(text(&spotify, "up_next"), "");
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("queue"), 2);
    assert!(text(&spotify, "up_next").starts_with("Track B"));
}

#[test]
fn a_cooldown_ends_with_one_request_and_no_catch_up() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.set_up_next(&["Track B"]);
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(2));
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(300)),
    });
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(14));
    assert_eq!(rig.api.calls(), ["playback"]);
    // 20 intervals were missed. One request goes when the cooldown ends, the next one interval later.
    run_for(&rig.clock, &spotify, S(300));
    assert_eq!(rig.api.calls(), ["playback", "playback"]);
    run_for(&rig.clock, &spotify, S(13));
    assert_eq!(rig.api.count("playback"), 2);
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("playback"), 3);
}

#[test]
fn an_explicit_401_refreshes_once_and_retries_once() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    rig.api.fail(SpotifyError::Unauthorized);
    now_playing(&spotify);
    spotify.engine().step();
    assert_eq!(rig.tokens.calls(), ["set_enabled true", "on_unauthorized"]);
    assert_eq!(rig.api.calls(), ["playback", "playback"]);
    assert_eq!(text(&spotify, "title"), "Track A");
    run_for(&rig.clock, &spotify, S(2));
    rig.api.fail(SpotifyError::Unauthorized);
    rig.api.fail(SpotifyError::Unauthorized);
    run_for(&rig.clock, &spotify, S(13));
    assert_eq!(rig.api.count("playback"), 4);
    run_for(&rig.clock, &spotify, S(600));
    assert_eq!(rig.api.count("playback"), 4);
    assert_eq!(spotify.page().phase, ConnectionPhase::Error);
}

// ---- Actions --------------------------------------------------------------------------------------

/// A named page command, built for a given row.
type NamedCommand = (&'static str, fn(RowKey) -> SpotifyPageIntent);

#[test]
fn every_successful_command_reads_playback_400_ms_later() {
    let commands: [NamedCommand; 6] = [
        ("next", |key| SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Next,
        }),
        ("previous", |key| SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Previous,
        }),
        ("play/pause", |key| SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::PlayPause,
        }),
        ("shuffle", |key| SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Shuffle(true),
        }),
        ("repeat", |key| SpotifyPageIntent::PlaybackAction {
            key,
            action: PlaybackIntent::Repeat(RepeatMode::Track),
        }),
        ("volume", |key| SpotifyPageIntent::SetVolume {
            key,
            percent: 30,
        }),
    ];
    assert_eq!(FOLLOW_UP_DELAY, MS(400));
    for (name, command) in commands {
        let (rig, spotify) = rig();
        playing(&rig, &spotify);
        // Let the Like control's saved-state read and its request spacing pass first.
        run_for(&rig.clock, &spotify, S(1));
        rig.api.take_calls();
        spotify.dispatch(command(key(&spotify))).unwrap();
        spotify.engine().step();
        assert_eq!(rig.api.calls().len(), 1, "{name} goes out first");
        run_for(&rig.clock, &spotify, MS(399));
        assert_eq!(rig.api.count("playback"), 0, "{name}: not before 400 ms");
        run_for(&rig.clock, &spotify, MS(1));
        assert_eq!(rig.api.count("playback"), 1, "{name}: read at 400 ms");
    }
}

#[test]
fn a_skip_that_has_not_landed_is_read_once_more_at_1_5_s() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    rig.api.take_calls();
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: key(&spotify),
            action: PlaybackIntent::Next,
        })
        .unwrap();
    spotify.engine().step();
    // Spotify still reports Track A at the follow-up read.
    run_for(&rig.clock, &spotify, FOLLOW_UP_DELAY);
    assert_eq!(rig.api.count("playback"), 1);
    let before_recheck = SKIP_RECHECK_DELAY - FOLLOW_UP_DELAY - MS(1);
    run_for(&rig.clock, &spotify, before_recheck);
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, MS(1));
    assert_eq!(rig.api.count("playback"), 2, "the recheck at 1.5 s");
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(rig.api.count("playback"), 2, "only one recheck");
}

#[test]
fn a_skip_that_landed_needs_no_recheck() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    rig.api.take_calls();
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: key(&spotify),
            action: PlaybackIntent::Previous,
        })
        .unwrap();
    spotify.engine().step();
    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, FOLLOW_UP_DELAY);
    assert_eq!(rig.api.count("playback"), 1);
    assert_eq!(text(&spotify, "title"), "Track B");
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(rig.api.count("playback"), 1);
}

#[test]
fn quick_commands_share_one_follow_up_read() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    rig.api.take_calls();
    for percent in [10, 20, 30] {
        spotify
            .dispatch(SpotifyPageIntent::SetVolume {
                key: key(&spotify),
                percent,
            })
            .unwrap();
        spotify.engine().step();
        rig.clock.advance(MS(200));
    }
    assert_eq!(rig.api.calls(), ["volume 10", "volume 20", "volume 30"]);
    // The last volume went out at 400 ms, so the one read waits until 800 ms.
    run_for(&rig.clock, &spotify, MS(199));
    assert_eq!(rig.api.count("playback"), 0);
    run_for(&rig.clock, &spotify, MS(1));
    assert_eq!(rig.api.count("playback"), 1);
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(rig.api.count("playback"), 1);
}

#[test]
fn follow_up_reads_wait_out_a_rate_limit() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    rig.api.take_calls();
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: key(&spotify),
            action: PlaybackIntent::Next,
        })
        .unwrap();
    spotify.engine().step();
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(30)),
    });
    run_for(&rig.clock, &spotify, FOLLOW_UP_DELAY);
    assert_eq!(rig.api.count("playback"), 1);
    assert_eq!(spotify.page().phase, ConnectionPhase::RateLimited);
    // Neither the skip's recheck nor a retry goes out during the cooldown.
    run_for(&rig.clock, &spotify, S(29));
    assert_eq!(rig.api.count("playback"), 1);
    // One read when it ends, and no recheck piled up behind it.
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(rig.api.count("playback"), 2);
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(rig.api.count("playback"), 2);
}

#[test]
fn an_action_goes_to_the_shown_target_and_reconciles_once() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api.take_calls();
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: key(&spotify),
            action: PlaybackIntent::PlayPause,
        })
        .unwrap();
    assert_eq!(spotify.page().busy_action, Some(BusyAction::Playback));
    run_for(&rig.clock, &spotify, S(10));
    assert_eq!(
        rig.api.calls(),
        [format!("pause {TARGET}"), "playback".into()]
    );
    assert!(!spotify.page().playback.playing);
}

#[test]
fn a_tap_on_a_track_that_already_changed_is_refused() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    rig.api
        .play("spotify:track:fixtureb", "Track B", PlaybackState::Playing);
    run_for(&rig.clock, &spotify, S(15));
    rig.api.take_calls();
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Next,
        }),
        Err(SpotifyError::Stale)
    );
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::SetSaved {
            key: shown,
            saved: true,
        }),
        Err(SpotifyError::Stale)
    );
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("next"), 0);
    assert_eq!(rig.api.count("save"), 0);
}

#[test]
fn a_second_skip_on_the_same_track_is_superseded() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    for _ in 0..2 {
        spotify
            .dispatch(SpotifyPageIntent::PlaybackAction {
                key: shown,
                action: PlaybackIntent::Next,
            })
            .unwrap();
    }
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("next"), 1);
    let notice = spotify.page().notice.unwrap();
    assert_eq!(notice.message, copy::STALE);
}

#[test]
fn volume_changes_coalesce_into_the_newest_level() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    for percent in [10, 20, 30, 140] {
        spotify
            .dispatch(SpotifyPageIntent::SetVolume {
                key: shown,
                percent,
            })
            .unwrap();
    }
    assert_eq!(spotify.page().playback.volume_percent, Some(100));
    rig.api.take_calls();
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["volume 100"]);
}

#[test]
fn commands_run_one_at_a_time_in_order() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Shuffle(true),
        })
        .unwrap();
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Repeat(super::super::model::RepeatMode::Track),
        })
        .unwrap();
    rig.api.take_calls();
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["shuffle true"]);
    spotify.engine().step();
    assert_eq!(rig.api.calls(), ["shuffle true", "repeat track"]);
}

#[test]
fn a_failed_write_is_never_replayed() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api.fail(SpotifyError::Transport);
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: key(&spotify),
            action: PlaybackIntent::Next,
        })
        .unwrap();
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(rig.api.count("next"), 1);
    let notice = spotify.page().notice.unwrap();
    assert_eq!(notice.message, copy::UNREACHABLE);
    assert_eq!(notice.severity, NoticeSeverity::Error);
}

#[test]
fn transfer_and_playlists_resolve_rows_against_the_current_view() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    spotify.dispatch(SpotifyPageIntent::RefreshTargets).unwrap();
    run_for(&rig.clock, &spotify, S(2));
    let page = spotify.page();
    let speaker = page.targets[1].key;
    assert!(page.targets[1].can_transfer);
    spotify
        .dispatch(SpotifyPageIntent::SetPlaylist {
            label: "Focus".into(),
            uri: "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=fixture".into(),
        })
        .unwrap();
    let shortcut = spotify.page().playlists[0].key;
    spotify
        .dispatch(SpotifyPageIntent::StartPlaylist {
            shortcut,
            target: speaker,
        })
        .unwrap();
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(
        rig.api.calls()[0],
        "start fixture-speaker spotify:playlist:37i9dQZF1DXcBWIGoYBM5M"
    );
    // A changed target list makes the old row stale.
    rig.api.targets.lock().unwrap().pop();
    run_for(&rig.clock, &spotify, S(20));
    spotify.dispatch(SpotifyPageIntent::RefreshTargets).unwrap();
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::TransferPlayback(speaker)),
        Err(SpotifyError::Stale)
    );
    assert_eq!(
        spotify
            .settings_for_test()
            .playlists
            .first()
            .map(|p| p.uri.0.clone()),
        Some("spotify:playlist:37i9dQZF1DXcBWIGoYBM5M".into())
    );
}

#[test]
fn likes_need_the_library_scope_and_confirm_with_a_notice() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .remove("user-library-modify");
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::SetSaved {
            key: key(&spotify),
            saved: true,
        }),
        Err(SpotifyError::InsufficientScope)
    );
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .insert("user-library-modify".into());
    spotify
        .dispatch(SpotifyPageIntent::SetSaved {
            key: key(&spotify),
            saved: true,
        })
        .unwrap();
    run_for(&rig.clock, &spotify, S(1));
    assert_eq!(rig.api.count("save"), 1);
    let page = spotify.page();
    assert_eq!(page.playback.saved, SavedState::Saved);
    let notice = page.notice.unwrap();
    assert_eq!(notice.message, copy::SAVED);
    assert_eq!(notice.severity, NoticeSeverity::Info);
}

#[test]
fn a_device_press_waits_for_spotify() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let spotify = std::sync::Arc::new(spotify);
    let pressing = spotify.clone();
    let press =
        std::thread::spawn(move || crate::integrations::Control::act(&*pressing, "", "next", S(5)));
    let deadline = Instant::now() + S(5);
    while rig.api.count("next") == 0 && Instant::now() < deadline {
        spotify.engine().step();
        std::thread::yield_now();
    }
    assert_eq!(press.join().unwrap(), Ok(()));
    assert_eq!(
        crate::integrations::Control::act(&*spotify, "", "mute", S(1)),
        Err(crate::integrations::ControlError::UnknownAction)
    );
}

/// Records the links a Tile's cover or title asks to open, instead of starting a browser.
#[derive(Default)]
struct Links(std::sync::Mutex<Vec<String>>);

impl super::super::oauth::Browser for Links {
    fn open(&self, url: &url::Url) -> Result<(), SpotifyError> {
        self.0.lock().unwrap().push(url.to_string());
        Ok(())
    }
}

#[test]
fn the_open_part_opens_what_is_playing_without_the_web_api() {
    let rig = Rig::default();
    let links = std::sync::Arc::new(Links::default());
    let spotify = Spotify::manual(rig.deps()).with_links(links.clone());
    let open = |spotify: &Spotify| crate::integrations::Control::act(spotify, "", OPEN, S(1));
    assert_eq!(
        open(&spotify),
        Err(crate::integrations::ControlError::Unavailable(
            copy::IDLE.into()
        )),
        "nothing is playing yet"
    );
    playing(&rig, &spotify);
    rig.api.take_calls();
    assert_eq!(open(&spotify), Ok(()));
    assert_eq!(
        *links.0.lock().unwrap(),
        ["https://open.spotify.com/track/fixturea"]
    );
    assert_eq!(
        rig.api.take_calls(),
        Vec::<String>::new(),
        "no Web API call"
    );
    // The header pill is gone: its old part name opens nothing.
    for part in ["metadata", "open_spotify"] {
        assert_eq!(
            crate::integrations::Control::act(&spotify, "", part, S(1)),
            Err(crate::integrations::ControlError::UnknownAction),
            "{part}"
        );
    }
}

/// Presses `part` on a Device's Now playing Tile, steps the source until Spotify answers, and
/// expects success.
fn press_part(spotify: &std::sync::Arc<Spotify>, part: &'static str) {
    let pressing = spotify.clone();
    let press =
        std::thread::spawn(move || crate::integrations::Control::act(&*pressing, "", part, S(5)));
    let deadline = Instant::now() + S(5);
    while !press.is_finished() && Instant::now() < deadline {
        spotify.engine().step();
        std::thread::yield_now();
    }
    assert_eq!(press.join().unwrap(), Ok(()), "{part}");
}

#[test]
fn a_tile_toggles_shuffle_and_cycles_repeat_through_act() {
    let (rig, spotify) = rig();
    for part in ["shuffle", "repeat"] {
        assert_eq!(
            crate::integrations::Control::act(&spotify, "", part, S(1)),
            Err(crate::integrations::ControlError::Unavailable(
                copy::IDLE.into()
            )),
            "{part} while nothing is playing"
        );
    }
    playing(&rig, &spotify);
    let spotify = std::sync::Arc::new(spotify);
    rig.api.take_calls();
    // The fixture starts with shuffle off and repeat off.
    press_part(&spotify, "shuffle");
    assert_eq!(spotify.page().playback.shuffle, Some(true));
    press_part(&spotify, "shuffle");
    assert_eq!(spotify.page().playback.shuffle, Some(false));
    for mode in [RepeatMode::Context, RepeatMode::Track, RepeatMode::Off] {
        press_part(&spotify, "repeat");
        assert_eq!(spotify.page().playback.repeat, Some(mode));
    }
    let writes: Vec<String> = rig
        .api
        .take_calls()
        .into_iter()
        .filter(|call| call.starts_with("shuffle") || call.starts_with("repeat"))
        .collect();
    assert_eq!(
        writes,
        [
            "shuffle true",
            "shuffle false",
            "repeat context",
            "repeat track",
            "repeat off",
        ]
    );
}

#[test]
fn a_device_press_that_times_out_in_the_queue_never_runs() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    rig.api.take_calls();
    // Nothing steps the source while the Device waits, so the press is still queued.
    assert_eq!(
        crate::integrations::Control::act(&spotify, "", "next", Duration::from_millis(50)),
        Err(crate::integrations::ControlError::Unavailable(
            copy::BUSY.into()
        ))
    );
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(rig.api.count("next"), 0, "the late press never fires");
    assert_eq!(spotify.page().busy_action, None);
}

#[test]
fn actions_are_refused_while_off_disconnected_or_cooling_down() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    rig.tokens.set_phase(ConnectionPhase::Reconnect);
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Next,
        }),
        Err(SpotifyError::Reconnect)
    );
    rig.tokens.set_phase(ConnectionPhase::Connected);
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(30)),
    });
    run_for(&rig.clock, &spotify, S(17));
    assert_eq!(spotify.page().phase, ConnectionPhase::RateLimited);
    assert!(matches!(
        spotify.dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Next,
        }),
        Err(SpotifyError::RateLimited { .. })
    ));
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(false))
        .unwrap();
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::RefreshTargets),
        Err(SpotifyError::Disabled)
    );
}

// ---- Now playing Tile streams and parts -----------------------------------------------------------

#[test]
fn now_playing_publishes_its_numbers_with_each_sample() {
    let (rig, spotify) = rig();
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    {
        let mut playback = rig.api.playback.lock().unwrap();
        let playback = playback.as_mut().unwrap();
        playback.progress = Some(S(30));
        playback.shuffle = Some(true);
        playback.repeat = Some(RepeatMode::Track);
        playback.volume_percent = Some(35);
    }
    *rig.api.saved.lock().unwrap() = true;
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(2));
    assert_eq!(number(&spotify, "shuffle"), Some(1.0));
    assert_eq!(number(&spotify, "repeat"), Some(2.0));
    assert_eq!(number(&spotify, "volume"), Some(35.0));
    // Read at 0 s at 30 s in, and run forward to now.
    assert_eq!(number(&spotify, "progress"), Some(32_000.0));
    assert_eq!(number(&spotify, "duration"), Some(200_000.0));
    assert_eq!(number(&spotify, "liked"), Some(1.0));
    // Asked again with nothing new, every stream keeps its sample.
    assert_eq!(spotify.live(), spotify.live());

    {
        let mut playback = rig.api.playback.lock().unwrap();
        let playback = playback.as_mut().unwrap();
        playback.shuffle = Some(false);
        playback.repeat = Some(RepeatMode::Context);
        playback.state = PlaybackState::Paused;
        playback.progress = Some(S(45));
    }
    run_for(&rig.clock, &spotify, S(14));
    assert_eq!(number(&spotify, "shuffle"), Some(0.0));
    assert_eq!(number(&spotify, "repeat"), Some(1.0));
    // Paused at the read at 15 s, so progress holds.
    assert_eq!(number(&spotify, "progress"), Some(45_000.0));
    rig.clock.advance(S(5));
    assert_eq!(number(&spotify, "progress"), Some(45_000.0));
}

#[test]
fn numbers_are_left_out_while_nothing_reports_them() {
    let (rig, spotify) = rig();
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(2));
    for stream in [
        "shuffle", "repeat", "volume", "progress", "duration", "liked",
    ] {
        assert_eq!(number(&spotify, stream), None, "idle sends no {stream}");
    }
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    {
        let mut playback = rig.api.playback.lock().unwrap();
        let playback = playback.as_mut().unwrap();
        playback.target.as_mut().unwrap().supports_volume = false;
        playback
            .allowed
            .remove(&super::super::model::PlaybackControl::Volume);
    }
    run_for(&rig.clock, &spotify, S(60));
    assert_eq!(text(&spotify, "title"), "Track A");
    assert_eq!(number(&spotify, "volume"), None, "a fixed-volume device");
    assert_eq!(number(&spotify, "shuffle"), Some(0.0));
    assert_eq!(
        press(&std::sync::Arc::new(spotify), "volume_up", None),
        Err(crate::integrations::ControlError::Unavailable(
            copy::UNAVAILABLE.into()
        ))
    );
}

/// A Now playing and an Up next Tile on the Virtual Device, settled after the reads at 0 to 3 s:
/// playback, cover art, up next and Liked Songs. The heartbeat is due at 20 s.
fn tiles_settled() -> (Rig, Spotify) {
    let (rig, spotify) = rig();
    rig.api.set_up_next(&["Track B"]);
    rig.api
        .play("spotify:track:fixturea", "Track A", PlaybackState::Playing);
    show(
        &spotify,
        vec![page("virtual", Surface::VirtualDevice, true, true)],
    );
    run_for(&rig.clock, &spotify, S(4));
    assert_eq!(
        rig.api.take_calls().len(),
        4,
        "playback, artwork, queue, contains"
    );
    (rig, spotify)
}

fn sample_of(samples: &[crate::integrations::LiveSample], stream: &str) -> u64 {
    samples
        .iter()
        .find(|sample| sample.stream == stream)
        .unwrap_or_else(|| panic!("no {stream}"))
        .sample
}

#[test]
fn a_shuffle_change_alone_gives_only_shuffle_a_new_sample() {
    let (rig, spotify) = tiles_settled();
    let before = spotify.live();
    assert_eq!(before.len(), 11, "every Now playing stream and up next");
    rig.api.playback.lock().unwrap().as_mut().unwrap().shuffle = Some(true);
    run_for(&rig.clock, &spotify, S(11));
    assert_eq!(rig.api.calls(), ["playback"], "the poll at 15 s");
    let after = spotify.live();
    assert_eq!(after.len(), before.len());
    for sample in &after {
        let old = before
            .iter()
            .find(|old| old.stream == sample.stream)
            .unwrap();
        if sample.stream == "shuffle" {
            assert_ne!(sample.sample, old.sample);
            assert_eq!(sample.value, LiveValue::Number(1.0));
        } else {
            // Cover, title and the rest keep their samples, so no Device gets them again.
            assert_eq!(sample, old, "{}", sample.stream);
        }
    }
}

#[test]
fn an_unchanged_read_gives_no_stream_a_new_sample_until_the_heartbeat() {
    let (rig, spotify) = tiles_settled();
    let before = spotify.live();
    run_for(&rig.clock, &spotify, S(11));
    assert_eq!(rig.api.calls(), ["playback"], "the poll at 15 s");
    // Progress ran on 11 s but didn't jump: the Tile ticks it, so it keeps its sample and value.
    assert_eq!(spotify.live(), before);
    // The heartbeat at 20 s sends every value again before its TTL runs out.
    run_for(&rig.clock, &spotify, S(5));
    let beat = spotify.live();
    for sample in &before {
        assert_ne!(
            sample_of(&beat, &sample.stream),
            sample.sample,
            "{}",
            sample.stream
        );
    }
    assert_eq!(number(&spotify, "progress"), Some(20_000.0));
    assert_eq!(spotify.live(), beat);
}

#[test]
fn progress_gets_a_new_sample_when_it_jumps() {
    let (rig, spotify) = tiles_settled();
    let steady = spotify.live();
    // Another Spotify app seeks to 2:00. The poll at 15 s finds 2:15 where 0:15 was due.
    {
        let mut playback = rig.api.playback.lock().unwrap();
        playback.as_mut().unwrap().progress = Some(S(120));
    }
    run_for(&rig.clock, &spotify, S(11));
    let jumped = spotify.live();
    assert_ne!(
        sample_of(&jumped, "progress"),
        sample_of(&steady, "progress")
    );
    assert_eq!(number(&spotify, "progress"), Some(135_000.0));
    assert_eq!(sample_of(&jumped, "title"), sample_of(&steady, "title"));
    assert_eq!(sample_of(&jumped, "cover"), sample_of(&steady, "cover"));
}

#[test]
fn volume_parts_step_by_five_and_stop_at_0_and_100() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let spotify = std::sync::Arc::new(spotify);
    rig.api.take_calls();
    assert_eq!(number(&spotify, "volume"), Some(50.0));
    assert_eq!(press(&spotify, "volume_up", None), Ok(()));
    assert_eq!(number(&spotify, "volume"), Some(55.0));
    assert_eq!(press(&spotify, "volume_down", None), Ok(()));
    assert_eq!(press(&spotify, "volume_down", None), Ok(()));
    assert_eq!(number(&spotify, "volume"), Some(45.0));
    assert_eq!(press(&spotify, "volume", Some(98.0)), Ok(()));
    assert_eq!(press(&spotify, "volume_up", None), Ok(()));
    assert_eq!(press(&spotify, "volume_up", None), Ok(()));
    assert_eq!(number(&spotify, "volume"), Some(100.0));
    assert_eq!(press(&spotify, "volume", Some(3.0)), Ok(()));
    assert_eq!(press(&spotify, "volume_down", None), Ok(()));
    assert_eq!(number(&spotify, "volume"), Some(0.0));
    assert_eq!(press(&spotify, "volume_down", None), Ok(()));
    assert_eq!(
        rig.api.calls(),
        [
            "volume 55",
            "volume 50",
            "volume 45",
            "volume 98",
            "volume 100",
            "volume 100",
            "volume 3",
            "volume 0",
            "volume 0",
        ]
    );
}

#[test]
fn a_slider_value_sets_the_volume() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let spotify = std::sync::Arc::new(spotify);
    rig.api.take_calls();
    assert_eq!(press(&spotify, "volume", Some(72.4)), Ok(()));
    assert_eq!(number(&spotify, "volume"), Some(72.0));
    assert_eq!(press(&spotify, "volume", Some(150.0)), Ok(()));
    assert_eq!(press(&spotify, "volume", Some(-3.0)), Ok(()));
    assert_eq!(rig.api.calls(), ["volume 72", "volume 100", "volume 0"]);
    use crate::integrations::{Control, ControlError};
    assert_eq!(
        spotify.set("", "volume", f64::NAN),
        Err(ControlError::OutOfRange)
    );
    for stream in ["title", "state", "shuffle", "liked", "seek", "value"] {
        assert_eq!(
            spotify.set("", stream, 1.0),
            Err(ControlError::NotSettable),
            "{stream}"
        );
    }
    assert_eq!(
        spotify.set("other", "volume", 1.0),
        Err(ControlError::UnknownAccount)
    );
    assert_eq!(rig.api.calls().len(), 3, "a refused value sends nothing");
}

#[test]
fn a_drag_is_refused_while_nothing_plays() {
    use crate::integrations::{Control, ControlError};
    let (rig, spotify) = rig();
    now_playing(&spotify);
    run_for(&rig.clock, &spotify, S(2));
    rig.api.take_calls();
    for stream in ["volume", "progress"] {
        assert_eq!(
            spotify.set("", stream, 10.0),
            Err(ControlError::Unavailable(copy::IDLE.into())),
            "{stream}"
        );
    }
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn a_progress_drag_seeks_within_the_track_through_the_guard() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    // Let the Like control's saved-state read and its request spacing pass first.
    run_for(&rig.clock, &spotify, S(1));
    let spotify = std::sync::Arc::new(spotify);
    rig.api.take_calls();
    assert_eq!(press(&spotify, "progress", Some(61_500.0)), Ok(()));
    assert_eq!(rig.api.calls(), ["seek 61500"]);
    assert_eq!(number(&spotify, "progress"), Some(61_500.0));
    assert_eq!(spotify.page().playback.progress, Some(MS(61_500)));
    // Like every command, it reads playback 400 ms later.
    run_for(&rig.clock, &spotify, MS(399));
    assert_eq!(rig.api.count("playback"), 0);
    run_for(&rig.clock, &spotify, MS(1));
    assert_eq!(rig.api.count("playback"), 1);
    // The read agrees with the seek, so progress keeps the sample the Tile already ticks from.
    assert_eq!(number(&spotify, "progress"), Some(61_500.0));

    assert_eq!(press(&spotify, "progress", Some(999_999.0)), Ok(()));
    assert_eq!(press(&spotify, "progress", Some(-5.0)), Ok(()));
    assert_eq!(rig.api.count("seek"), 3);
    assert!(rig.api.calls().contains(&"seek 200000".to_owned()));
    assert!(rig.api.calls().contains(&"seek 0".to_owned()));

    // Without the playback scope nothing is sent.
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .remove("user-modify-playback-state");
    assert_eq!(
        press(&spotify, "progress", Some(1_000.0)),
        Err(crate::integrations::ControlError::Unavailable(
            copy::SCOPE.into()
        ))
    );
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .insert("user-modify-playback-state".into());
    // A 429 on the seek starts the shared cooldown, and the next seek waits it out unsent.
    rig.api.fail(SpotifyError::RateLimited {
        retry_after: Some(S(30)),
    });
    assert!(press(&spotify, "progress", Some(2_000.0)).is_err());
    assert_eq!(spotify.page().phase, ConnectionPhase::RateLimited);
    assert!(press(&spotify, "progress", Some(3_000.0)).is_err());
    assert_eq!(rig.api.count("seek"), 4);
}

#[test]
fn like_toggles_both_ways_and_updates_the_stream() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let spotify = std::sync::Arc::new(spotify);
    assert_eq!(number(&spotify, "liked"), Some(0.0));
    rig.api.take_calls();
    assert_eq!(press(&spotify, "like", None), Ok(()));
    assert_eq!(number(&spotify, "liked"), Some(1.0));
    assert_eq!(spotify.page().playback.saved, SavedState::Saved);
    assert_eq!(press(&spotify, "like", None), Ok(()));
    assert_eq!(number(&spotify, "liked"), Some(0.0));
    assert_eq!(
        rig.api.calls(),
        [
            "save spotify:track:fixturea",
            "remove spotify:track:fixturea",
        ]
    );
    // A failed toggle leaves the answer as it was.
    rig.api.fail(SpotifyError::Transport);
    assert!(press(&spotify, "like", None).is_err());
    assert_eq!(number(&spotify, "liked"), Some(0.0));
}

#[test]
fn a_grant_without_the_like_scopes_hides_liked_and_asks_to_reconnect() {
    for missing in ["user-library-read", "user-library-modify"] {
        let (rig, spotify) = rig();
        rig.tokens.scopes.lock().unwrap().remove(missing);
        playing(&rig, &spotify);
        run_for(&rig.clock, &spotify, S(60));
        assert_eq!(number(&spotify, "liked"), None, "{missing}");
        let page = spotify.page();
        assert!(page.like_needs_reconnect, "{missing}");
        assert!(page.can_connect, "{missing}: Reconnect Spotify is open");
        assert_eq!(page.phase, ConnectionPhase::Connected, "{missing}");
        let spotify = std::sync::Arc::new(spotify);
        assert_eq!(
            press(&spotify, "like", None),
            Err(crate::integrations::ControlError::Unavailable(
                copy::LIKE_SCOPE.into()
            )),
            "{missing}"
        );
        assert_eq!(rig.api.count("save") + rig.api.count("remove"), 0);
    }
    let (rig, spotify) = rig();
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .remove("user-library-read");
    playing(&rig, &spotify);
    assert_eq!(rig.api.count("contains"), 0, "no read without the scope");
    rig.tokens
        .scopes
        .lock()
        .unwrap()
        .insert("user-library-read".into());
    let page = spotify.page();
    assert!(!page.like_needs_reconnect);
    assert!(!page.can_connect);
}

#[test]
fn the_now_playing_preset_binds_the_tile_numbers() {
    assert_eq!(TILE_PARTS, ["volume_down", "volume_up", "like"]);
    let mut summary = Registered {
        spotify: std::sync::Arc::new(rig().1),
        delivery: Default::default(),
    }
    .summary();
    let streams = summary.presets.remove(0).streams.unwrap();
    for stream in [
        "shuffle", "repeat", "volume", "progress", "duration", "liked",
    ] {
        assert_eq!(streams.get(stream), Some(&StreamType::Number), "{stream}");
        let data = summary.streams.iter().find(|data| data.id == stream);
        assert_eq!(data.map(|data| data.kind.as_str()), Some("numeric"));
    }
    // Only a drag on volume or progress reaches set.
    let settable: Vec<&str> = summary
        .streams
        .iter()
        .filter(|data| data.settable)
        .map(|data| data.id.as_str())
        .collect();
    assert_eq!(settable, ["volume", "progress"]);
}

#[test]
fn an_old_now_playing_tile_gains_the_preset_numbers_once() {
    let preset = Registered {
        spotify: std::sync::Arc::new(rig().1),
        delivery: Default::default(),
    }
    .summary()
    .presets
    .remove(0)
    .streams
    .unwrap();
    let old = super::fake::old_now_playing_layout();
    let tile = |layout: &td_core::Layout, id: &str| {
        let td_core::layout::Page::Grid { tiles, .. } = &layout.pages[0] else {
            panic!("a grid page");
        };
        tiles.iter().find(|tile| tile.id == id).unwrap().clone()
    };
    assert_eq!(tile(&old, "np").streams.unwrap().len(), 4);
    let mut layout = old.clone();
    assert!(upgrade_now_playing(&mut layout));
    assert_eq!(tile(&layout, "np").streams, Some(preset));
    // The Media Now playing Tile is left as it was, as is everything else of the Spotify one.
    assert_eq!(tile(&layout, "media"), tile(&old, "media"));
    let mut streams_only = tile(&layout, "np");
    streams_only.streams = tile(&old, "np").streams;
    assert_eq!(streams_only, tile(&old, "np"));
    // Again, it changes nothing.
    let upgraded = layout.clone();
    assert!(!upgrade_now_playing(&mut layout));
    assert_eq!(layout, upgraded);
}

// ---- Request budget -------------------------------------------------------------------------------

#[test]
fn the_request_counter_counts_kinds_only_and_writes_once_a_minute() {
    let start = Instant::now();
    let mut meter = RequestMeter::default();
    for (kind, at) in [
        (RequestKind::Playback, 0),
        (RequestKind::Queue, 10),
        (RequestKind::Liked, 20),
        (RequestKind::Command, 30),
        (RequestKind::Playback, 45),
        (RequestKind::Artwork, 50),
    ] {
        assert_eq!(meter.record(kind, start + S(at)), None);
    }
    const LINE: &str = "td-spotify Web API requests/min 5.0 (5 in 60 s): playback 2, up next 1, \
                        liked 1, devices 0, commands 1; artwork 1";
    let line = meter.record(RequestKind::Playback, start + S(60));
    assert_eq!(line.as_deref(), Some(LINE));
    // The request that closed a window opens the next one.
    assert_eq!(meter.record(RequestKind::Queue, start + S(119)), None);
    let line = meter.record(RequestKind::Targets, start + S(120)).unwrap();
    assert!(line.contains("(2 in 60 s): playback 1, up next 1,"));
}

/// Ten minutes of normal listening with a Now playing Tile and the Plugin page open: a skip every
/// 3 minutes, two quick volume presses twice and a shuffle press.
///
/// The budget, per minute: at most 7 playback reads (4 polls, one more at the minute's edge and
/// up to 2 follow-ups after presses), 2 up next reads and 12 Web API requests in all. Liked Songs
/// is read once per track. Over the ten minutes: at most 41 polls plus one follow-up per burst of
/// presses, and 90 Web API requests in all.
#[test]
fn ten_minutes_of_normal_playback_stay_within_the_request_budget() {
    const PLAYBACK_PER_MINUTE: usize = 7;
    const UP_NEXT_PER_MINUTE: usize = 2;
    const WEB_API_PER_MINUTE: usize = 12;
    const WEB_API_IN_TEN_MINUTES: usize = 90;
    let (rig, spotify) = rig();
    rig.api.set_up_next(&["Track B"]);
    rig.api
        .play("spotify:track:fixture0", "Track 0", PlaybackState::Playing);
    now_playing(&spotify);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    let mut tracks = 1;
    let mut bursts = 0;
    let mut minutes = Vec::new();
    for minute in 0..10 {
        run_for(&rig.clock, &spotify, S(30));
        match minute {
            1 | 7 => {
                bursts += 1;
                for percent in [40, 45] {
                    spotify
                        .dispatch(SpotifyPageIntent::SetVolume {
                            key: key(&spotify),
                            percent,
                        })
                        .unwrap();
                    spotify.engine().step();
                    rig.clock.advance(MS(200));
                }
            }
            4 => {
                bursts += 1;
                spotify
                    .dispatch(SpotifyPageIntent::PlaybackAction {
                        key: key(&spotify),
                        action: PlaybackIntent::Shuffle(true),
                    })
                    .unwrap();
            }
            2 | 5 | 8 => {
                bursts += 1;
                spotify
                    .dispatch(SpotifyPageIntent::PlaybackAction {
                        key: key(&spotify),
                        action: PlaybackIntent::Next,
                    })
                    .unwrap();
                // Spotify moves on to the next track.
                let uri = format!("spotify:track:fixture{tracks}");
                let title = format!("Track {tracks}");
                rig.api.play(&uri, &title, PlaybackState::Playing);
                tracks += 1;
            }
            _ => {}
        }
        run_for(&rig.clock, &spotify, S(30));
        let page = spotify.page();
        assert_eq!(page.status, copy::CONNECTED, "minute {minute}");
        assert!(!page.playback.stale, "minute {minute}");
        minutes.push(rig.api.take_calls());
    }
    assert_eq!(text(&spotify, "title"), "Track 3");
    let count = |calls: &[String], name: &str| {
        calls
            .iter()
            .filter(|call| call.split(' ').next() == Some(name))
            .count()
    };
    let web_api = |calls: &[String]| calls.len() - count(calls, "artwork");
    for (minute, calls) in minutes.iter().enumerate() {
        assert!(
            count(calls, "playback") <= PLAYBACK_PER_MINUTE,
            "minute {minute}: {calls:?}"
        );
        assert!(
            count(calls, "queue") <= UP_NEXT_PER_MINUTE,
            "minute {minute}: {calls:?}"
        );
        assert!(
            web_api(calls) <= WEB_API_PER_MINUTE,
            "minute {minute}: {calls:?}"
        );
        // Liked Songs only in the first minute and the minutes with a skip.
        let liked = usize::from(matches!(minute, 0 | 2 | 5 | 8));
        assert_eq!(
            count(calls, "contains"),
            liked,
            "minute {minute}: {calls:?}"
        );
    }
    let all: Vec<String> = minutes.concat();
    let polls = 600 / PLAYING_INTERVAL.as_secs() as usize + 1;
    assert!(count(&all, "playback") <= polls + bursts, "{all:?}");
    assert_eq!(count(&all, "contains"), tracks);
    assert_eq!(count(&all, "artwork"), tracks);
    assert!(
        web_api(&all) <= WEB_API_IN_TEN_MINUTES,
        "{}",
        web_api(&all)
    );
}

// ---- Account lifecycle ----------------------------------------------------------------------------

#[test]
fn disconnect_clears_every_value_and_stops_traffic() {
    let (rig, spotify) = rig();
    rig.api.set_up_next(&["Track B"]);
    spotify
        .dispatch(SpotifyPageIntent::PreviewVisible(true))
        .unwrap();
    playing(&rig, &spotify);
    spotify.dispatch(SpotifyPageIntent::RefreshTargets).unwrap();
    run_for(&rig.clock, &spotify, S(5));
    let before = spotify.live()[0].sample;
    spotify.dispatch(SpotifyPageIntent::Disconnect).unwrap();
    assert!(rig.tokens.calls().contains(&"disconnect".to_owned()));
    let page = spotify.page();
    assert!(!page.playback.available);
    assert!(page.up_next.is_empty() && page.targets.is_empty());
    assert_eq!(page.playback.cover, None);
    let live = spotify.live();
    assert!(live[0].sample > before);
    assert_eq!(text(&spotify, "title"), "");
    assert_eq!(text(&spotify, "up_next"), "");
    rig.api.take_calls();
    run_for(&rig.clock, &spotify, S(600));
    assert_eq!(rig.api.calls(), Vec::<String>::new());
}

#[test]
fn a_result_that_lands_after_disconnect_is_dropped() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    let shown = key(&spotify);
    spotify
        .dispatch(SpotifyPageIntent::PlaybackAction {
            key: shown,
            action: PlaybackIntent::Next,
        })
        .unwrap();
    spotify.dispatch(SpotifyPageIntent::Disconnect).unwrap();
    rig.tokens.set_phase(ConnectionPhase::Connected);
    rig.api.take_calls();
    spotify.engine().step();
    assert_eq!(rig.api.count("next"), 0);
}

#[test]
fn a_new_client_id_drops_the_old_grant_and_an_invalid_one_is_kept_as_a_draft() {
    let (rig, spotify) = rig();
    playing(&rig, &spotify);
    assert_eq!(
        spotify.dispatch(SpotifyPageIntent::EditClientId("not an id".into())),
        Err(SpotifyError::InvalidClientId)
    );
    let page = spotify.page();
    assert_eq!(page.client_id, "not an id");
    assert_eq!(page.client_id_error.as_deref(), Some(copy::CLIENT_ID));
    assert_eq!(
        rig.settings.0.lock().unwrap().client_id,
        fake::CLIENT_ID,
        "an invalid edit is not saved"
    );
    spotify
        .dispatch(SpotifyPageIntent::EditClientId(
            "fedcba9876543210fedcba9876543210".into(),
        ))
        .unwrap();
    assert!(
        rig.tokens
            .calls()
            .contains(&"set_client_id fedcba9876543210fedcba9876543210".to_owned())
    );
    assert!(rig.tokens.calls().contains(&"disconnect".to_owned()));
    assert!(!spotify.page().playback.available);
    spotify.dispatch(SpotifyPageIntent::Connect).unwrap();
    assert!(
        rig.tokens
            .calls()
            .contains(&"connect fedcba9876543210fedcba9876543210".to_owned())
    );
}

#[test]
fn the_page_reports_setup_phases_and_presets() {
    let (rig, spotify) = rig();
    rig.tokens.set_phase(ConnectionPhase::Setup);
    let page = spotify.page();
    assert_eq!(page.status, copy::SETUP);
    assert!(page.can_connect && !page.can_disconnect);
    assert_eq!(page.presets[0].id, PresetId::NowPlaying);
    assert_eq!(
        page.presets[1].reason,
        Some(UnavailableReason::UntilConnected)
    );
    rig.tokens.set_phase(ConnectionPhase::Authorizing);
    assert_eq!(spotify.page().status, copy::AUTHORIZING);
    rig.tokens.set_phase(ConnectionPhase::Connected);
    let page = spotify.page();
    assert_eq!(page.status, copy::CONNECTED);
    assert!(page.presets.iter().all(|preset| preset.eligible));
    spotify
        .dispatch(SpotifyPageIntent::SetEnabled(false))
        .unwrap();
    assert_eq!(spotify.page().phase, ConnectionPhase::Off);
    assert!(!rig.settings.0.lock().unwrap().enabled);
}

// ---- Device gating and inputs ---------------------------------------------------------------------

#[test]
fn spotify_tiles_are_only_eligible_on_the_pc_and_virtual_device() {
    let tile = |source: &str| -> Tile {
        serde_json::from_value(serde_json::json!({
            "id": "t", "label": "", "row": 0, "col": 0, "rowSpan": 1, "colSpan": 1, "icon": null,
            "action": {"type": "widget", "source": source, "account": "", "field": "title"},
        }))
        .unwrap()
    };
    assert_eq!(
        tile_eligibility(&tile(ID), Surface::PhysicalDevice),
        Err(UnavailableReason::PhysicalDevice)
    );
    assert_eq!(tile_eligibility(&tile(ID), Surface::VirtualDevice), Ok(()));
    assert_eq!(tile_eligibility(&tile(ID), Surface::Pc), Ok(()));
    assert_eq!(
        tile_eligibility(&tile("media"), Surface::PhysicalDevice),
        Ok(())
    );
    assert_eq!(tile_demand(&tile(ID)), Some((true, false)));
    assert_eq!(tile_demand(&tile("media")), None);
}

#[test]
fn playlist_links_and_client_ids_are_validated() {
    let id = "37i9dQZF1DXcBWIGoYBM5M";
    for input in [
        format!("spotify:playlist:{id}"),
        format!("https://open.spotify.com/playlist/{id}"),
        format!("https://open.spotify.com/intl-de/playlist/{id}?si=fixture"),
    ] {
        assert_eq!(
            normalize_playlist(&input).map(|uri| uri.0),
            Some(format!("spotify:playlist:{id}")),
            "{input}"
        );
    }
    for input in [
        format!("http://open.spotify.com/playlist/{id}"),
        format!("https://example.com/playlist/{id}"),
        format!("https://open.spotify.com/album/{id}"),
        "spotify:playlist:short".into(),
    ] {
        assert_eq!(normalize_playlist(&input), None, "{input}");
    }
    assert!(valid_client_id(fake::CLIENT_ID));
    assert!(!valid_client_id("0123"));
    assert!(!valid_client_id("0123456789abcdef0123456789abcdeg"));
}

/// A `spotify.json` that can't be parsed at load is its own read failure with its own words,
/// never the save failure's advice about disk space.
#[test]
fn a_settings_file_that_does_not_parse_is_unreadable_not_unsaved() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("spotify.json");
    std::fs::write(&file, r#"{"broken": tru"#).unwrap();
    assert_eq!(
        FileSettings(file.clone()).load(),
        Err(SpotifyError::SettingsUnreadable)
    );
    assert_eq!(
        copy::error(SpotifyError::SettingsUnreadable),
        copy::SETTINGS_UNREADABLE
    );
    assert_ne!(copy::SETTINGS_UNREADABLE, copy::STORAGE);

    let rig = Rig::default();
    let mut deps = rig.deps();
    deps.settings = std::sync::Arc::new(FileSettings(file));
    let spotify = Spotify::manual(deps);
    let page = spotify.page();
    assert_eq!(page.phase, ConnectionPhase::Error);
    assert_eq!(page.status, copy::SETTINGS_UNREADABLE);
    assert_eq!(page.details.as_deref(), Some("SettingsUnreadable"));
}

impl Spotify {
    fn settings_for_test(&self) -> SpotifySettings {
        self.engine.settings()
    }
}

#[test]
fn the_switch_is_applied_when_the_client_id_change_fails() {
    let (rig, spotify) = rig();
    *rig.tokens.client_id_error.lock().unwrap() = Some(SpotifyError::Credentials);
    let other = "fedcba9876543210fedcba9876543210";
    assert_eq!(
        spotify.engine().configure(false, other),
        Err(SpotifyError::Credentials)
    );
    let settings = spotify.engine().settings();
    assert!(!settings.enabled, "the switch change is kept");
    assert_eq!(settings.client_id, other);
}
