//! Web API seam tests. Fixture IDs and tokens only; nothing here reaches Spotify.

use super::{
    Endpoint, HttpSpotifyApi, SpotifyApi, artwork_url, authorized, content_url,
    fake::{FakeCall, FakeSpotifyApi},
    fixture::{Fixture, Reply},
    http::ARTWORK_LIMIT,
    wire,
};
use crate::integrations::spotify::{
    model::{
        Artwork, ConnectDeviceId, ConnectTarget, ConnectionPhase, ItemKind, ItemUri,
        PlaybackControl, PlaybackItem, PlaybackState, PlaylistUri, QueueItem, RepeatMode,
        SavedState, SpotifyError,
    },
    tokens::{AccessToken, TokenSource},
};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
    thread,
    time::{Duration, Instant},
};
use url::Url;

const TOKEN: &str = "fixture-token";
const TRACK: &str = "spotify:track:fixtureTrack0000000001";
const TRACK_QUERY: &str = "uris=spotify%3Atrack%3AfixtureTrack0000000001";
const EPISODE: &str = "spotify:episode:fixtureEpisode00000001";
const PLAYLIST: &str = "spotify:playlist:fixturePlaylist0000001";
const DEVICE: &str = "fixture-device-1";
const COVER: &str = "https://i.scdn.co/image/fixture-cover-300";

fn token() -> AccessToken {
    AccessToken::new(TOKEN.into())
}

fn device() -> ConnectDeviceId {
    ConnectDeviceId(DEVICE.into())
}

fn track() -> ItemUri {
    ItemUri(TRACK.into())
}

fn playlist() -> PlaylistUri {
    PlaylistUri(PLAYLIST.into())
}

fn api(fixture: &Fixture) -> HttpSpotifyApi {
    HttpSpotifyApi::fixture(&fixture.origin(), Duration::from_secs(5))
}

fn player_json() -> serde_json::Value {
    json!({
        "device": {
            "id": DEVICE,
            "is_active": true,
            "is_private_session": false,
            "is_restricted": false,
            "name": "Fixture Speaker",
            "type": "Speaker",
            "volume_percent": 35,
            "supports_volume": true
        },
        "repeat_state": "context",
        "shuffle_state": true,
        "context": {
            "type": "playlist",
            "uri": PLAYLIST,
            "external_urls": { "spotify": "https://open.spotify.com/playlist/fixturePlaylist0000001" }
        },
        "timestamp": 1,
        "progress_ms": 61000,
        "is_playing": true,
        "currently_playing_type": "track",
        "actions": { "disallows": { "skipping_prev": true } },
        "item": {
            "type": "track",
            "uri": TRACK,
            "name": "Fixture Song",
            "duration_ms": 200000,
            "is_local": false,
            "artists": [{ "name": "Fixture Artist" }, null, { "name": "" }, { "name": "Second Artist" }],
            "album": {
                "name": "Fixture Album",
                "images": [
                    { "url": "https://i.scdn.co/image/fixture-cover-640", "width": 640, "height": 640 },
                    { "url": COVER, "width": 300, "height": 300 },
                    { "url": "https://i.scdn.co/image/fixture-cover-64", "width": 64, "height": 64 }
                ]
            },
            "external_urls": { "spotify": "https://open.spotify.com/track/fixtureTrack0000000001" }
        }
    })
}

fn parse_playback(
    value: serde_json::Value,
) -> Result<crate::integrations::spotify::model::PlaybackSnapshot, SpotifyError> {
    wire::playback(value.to_string().as_bytes(), Instant::now())
}

fn wait_for_requests(fixture: &Fixture, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while fixture.requests().len() < count && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
}

// ---------- Requests: method, path, query, body and scope ----------

type Call = Box<dyn Fn(&HttpSpotifyApi) -> Result<(), SpotifyError>>;

struct Case {
    endpoint: Endpoint,
    call: Call,
    reply: Reply,
    method: &'static str,
    path: &'static str,
    query: Option<&'static str>,
    body: Option<serde_json::Value>,
    scope: &'static str,
}

fn case(
    endpoint: Endpoint,
    call: impl Fn(&HttpSpotifyApi) -> Result<(), SpotifyError> + 'static,
    method: &'static str,
    path: &'static str,
    query: Option<&'static str>,
    body: Option<serde_json::Value>,
    scope: &'static str,
) -> Case {
    let reply = match method {
        "GET" if endpoint == Endpoint::Contains => Reply::json(200, "[true]"),
        "GET" => Reply::json(200, "{}"),
        _ => Reply::status(204),
    };
    Case {
        endpoint,
        call: Box::new(call),
        reply,
        method,
        path,
        query,
        body,
        scope,
    }
}

fn cases() -> Vec<Case> {
    let target = Some(device());
    vec![
        case(
            Endpoint::Playback,
            |a| a.playback(&token()).map(drop),
            "GET",
            "/v1/me/player",
            Some("additional_types=track%2Cepisode"),
            None,
            "user-read-playback-state",
        ),
        case(
            Endpoint::CurrentlyPlaying,
            |a| a.currently_playing(&token()).map(drop),
            "GET",
            "/v1/me/player/currently-playing",
            Some("additional_types=track%2Cepisode"),
            None,
            "user-read-currently-playing",
        ),
        case(
            Endpoint::Queue,
            |a| a.queue(&token()).map(drop),
            "GET",
            "/v1/me/player/queue",
            None,
            None,
            "user-read-playback-state",
        ),
        case(
            Endpoint::Devices,
            |a| a.devices(&token()).map(drop),
            "GET",
            "/v1/me/player/devices",
            None,
            None,
            "user-read-playback-state",
        ),
        case(
            Endpoint::Transfer,
            |a| a.transfer(&token(), &device()),
            "PUT",
            "/v1/me/player",
            None,
            Some(json!({ "device_ids": [DEVICE], "play": false })),
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Play,
            {
                let d = target.clone();
                move |a| a.play(&token(), d.as_ref())
            },
            "PUT",
            "/v1/me/player/play",
            Some("device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Play,
            |a| a.play(&token(), None),
            "PUT",
            "/v1/me/player/play",
            None,
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Pause,
            {
                let d = target.clone();
                move |a| a.pause(&token(), d.as_ref())
            },
            "PUT",
            "/v1/me/player/pause",
            Some("device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Next,
            |a| a.next(&token(), None),
            "POST",
            "/v1/me/player/next",
            None,
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Previous,
            {
                let d = target.clone();
                move |a| a.previous(&token(), d.as_ref())
            },
            "POST",
            "/v1/me/player/previous",
            Some("device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Shuffle,
            {
                let d = target.clone();
                move |a| a.shuffle(&token(), d.as_ref(), true)
            },
            "PUT",
            "/v1/me/player/shuffle",
            Some("state=true&device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Shuffle,
            |a| a.shuffle(&token(), None, false),
            "PUT",
            "/v1/me/player/shuffle",
            Some("state=false"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Repeat,
            |a| a.repeat(&token(), None, RepeatMode::Context),
            "PUT",
            "/v1/me/player/repeat",
            Some("state=context"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Repeat,
            |a| a.repeat(&token(), None, RepeatMode::Track),
            "PUT",
            "/v1/me/player/repeat",
            Some("state=track"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Repeat,
            |a| a.repeat(&token(), None, RepeatMode::Off),
            "PUT",
            "/v1/me/player/repeat",
            Some("state=off"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Volume,
            {
                let d = target.clone();
                move |a| a.volume(&token(), d.as_ref(), 40)
            },
            "PUT",
            "/v1/me/player/volume",
            Some("volume_percent=40&device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Volume,
            |a| a.volume(&token(), None, 150),
            "PUT",
            "/v1/me/player/volume",
            Some("volume_percent=100"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Seek,
            {
                let d = target.clone();
                move |a| a.seek(&token(), d.as_ref(), Duration::from_millis(61_500))
            },
            "PUT",
            "/v1/me/player/seek",
            Some("position_ms=61500&device_id=fixture-device-1"),
            None,
            "user-modify-playback-state",
        ),
        case(
            Endpoint::StartContext,
            |a| a.start_context(&token(), &device(), &playlist()),
            "PUT",
            "/v1/me/player/play",
            Some("device_id=fixture-device-1"),
            Some(json!({ "context_uri": PLAYLIST })),
            "user-modify-playback-state",
        ),
        case(
            Endpoint::Save,
            |a| a.save(&token(), &track()),
            "PUT",
            "/v1/me/library",
            Some(TRACK_QUERY),
            None,
            "user-library-modify",
        ),
        case(
            Endpoint::Remove,
            |a| a.remove(&token(), &track()),
            "DELETE",
            "/v1/me/library",
            Some(TRACK_QUERY),
            None,
            "user-library-modify",
        ),
        case(
            Endpoint::Contains,
            |a| a.contains(&token(), &track()).map(drop),
            "GET",
            "/v1/me/library/contains",
            Some(TRACK_QUERY),
            None,
            "user-library-read",
        ),
    ]
}

#[test]
fn every_endpoint_sends_its_documented_method_path_query_body_and_bearer() {
    let cases = cases();
    let covered: BTreeSet<Endpoint> = cases.iter().map(|c| c.endpoint).collect();
    assert_eq!(
        covered,
        Endpoint::ALL.into_iter().collect(),
        "every endpoint has a case"
    );
    for case in cases {
        let fixture = Fixture::start();
        fixture.reply(case.reply.clone());
        let label = format!("{:?} {} {}", case.endpoint, case.method, case.path);
        assert_eq!((case.call)(&api(&fixture)), Ok(()), "{label}");
        let request = fixture.only();
        assert_eq!(request.method, case.method, "{label}");
        assert_eq!(request.path, case.path, "{label}");
        assert_eq!(request.query.as_deref(), case.query, "{label}");
        assert_eq!(
            request.header("authorization"),
            Some("Bearer fixture-token"),
            "{label}"
        );
        assert_eq!(format!("/v1{}", case.endpoint.path()), case.path, "{label}");
        assert_eq!(case.endpoint.method(), case.method, "{label}");
        assert_eq!(case.endpoint.scope(), case.scope, "{label}");
        assert_eq!(case.endpoint.is_write(), case.method != "GET", "{label}");
        match case.body {
            Some(body) => {
                assert_eq!(request.json(), body, "{label}");
                assert_eq!(
                    request.header("content-type"),
                    Some("application/json"),
                    "{label}"
                );
            }
            None if case.method == "PUT" || case.method == "POST" => {
                assert!(request.body.is_empty(), "{label}");
                assert_eq!(request.header("content-length"), Some("0"), "{label}");
            }
            None => assert!(request.body.is_empty(), "{label}"),
        }
    }
}

#[test]
fn scopes_match_the_research_table_and_the_default_grant() {
    let expected = [
        (Endpoint::Playback, "user-read-playback-state"),
        (Endpoint::CurrentlyPlaying, "user-read-currently-playing"),
        (Endpoint::Queue, "user-read-playback-state"),
        (Endpoint::Devices, "user-read-playback-state"),
        (Endpoint::Transfer, "user-modify-playback-state"),
        (Endpoint::Play, "user-modify-playback-state"),
        (Endpoint::Pause, "user-modify-playback-state"),
        (Endpoint::Next, "user-modify-playback-state"),
        (Endpoint::Previous, "user-modify-playback-state"),
        (Endpoint::Shuffle, "user-modify-playback-state"),
        (Endpoint::Repeat, "user-modify-playback-state"),
        (Endpoint::Volume, "user-modify-playback-state"),
        (Endpoint::StartContext, "user-modify-playback-state"),
        (Endpoint::Save, "user-library-modify"),
        (Endpoint::Remove, "user-library-modify"),
        (Endpoint::Contains, "user-library-read"),
        (Endpoint::Seek, "user-modify-playback-state"),
    ];
    assert_eq!(expected.len(), Endpoint::ALL.len());
    for (endpoint, scope) in expected {
        assert_eq!(endpoint.scope(), scope, "{endpoint:?}");
    }
    // Only the narrower Now playing read needs a scope the default grant leaves out.
    let granted = crate::integrations::spotify::oauth::SCOPES;
    let missing: Vec<Endpoint> = Endpoint::ALL
        .into_iter()
        .filter(|e| !granted.contains(&e.scope()))
        .collect();
    assert_eq!(missing, [Endpoint::CurrentlyPlaying]);
}

#[test]
fn query_values_are_form_encoded() {
    let fixture = Fixture::start();
    fixture.reply(Reply::status(204));
    let odd = ConnectDeviceId("a b&c=d".into());
    assert_eq!(api(&fixture).pause(&token(), Some(&odd)), Ok(()));
    assert_eq!(
        fixture.only().query.as_deref(),
        Some("device_id=a+b%26c%3Dd")
    );
}

#[test]
fn invalid_inputs_are_refused_before_any_request() {
    let fixture = Fixture::start();
    let api = api(&fixture);
    let bad_playlists = [
        "spotify:track:fixtureTrack0000000001",
        "spotify:playlist:",
        "spotify:playlist:abc/../def",
        "spotify:playlist:abc:def",
        "https://open.spotify.com/playlist/fixturePlaylist0000001",
    ];
    for raw in bad_playlists {
        let result = api.start_context(&token(), &device(), &PlaylistUri(raw.into()));
        assert_eq!(result, Err(SpotifyError::InvalidPlaylist), "{raw}");
    }
    for raw in [
        "spotify:local:Artist:Album:Song:200",
        "spotify:track:a b",
        "track:abc",
        "",
    ] {
        let item = ItemUri(raw.into());
        assert_eq!(
            api.save(&token(), &item),
            Err(SpotifyError::Unavailable),
            "{raw}"
        );
        assert_eq!(
            api.remove(&token(), &item),
            Err(SpotifyError::Unavailable),
            "{raw}"
        );
        assert_eq!(
            api.contains(&token(), &item),
            Err(SpotifyError::Unavailable),
            "{raw}"
        );
    }
    let empty = ConnectDeviceId(String::new());
    assert_eq!(api.play(&token(), Some(&empty)), Err(SpotifyError::Stale));
    assert_eq!(api.transfer(&token(), &empty), Err(SpotifyError::Stale));
    assert_eq!(
        api.start_context(&token(), &ConnectDeviceId("a\nb".into()), &playlist()),
        Err(SpotifyError::Stale)
    );
    assert!(fixture.requests().is_empty());
}

#[test]
fn production_adapter_uses_the_fixed_https_root_with_deadlines_and_no_redirects() {
    let api = HttpSpotifyApi::new();
    let (api_agent, image_agent, base) = api.agents();
    assert_eq!(base.as_str(), "https://api.spotify.com/v1/");
    for agent in [api_agent, image_agent] {
        let config = agent.config();
        assert!(config.https_only());
        assert_eq!(config.max_redirects(), 0);
        assert!(!config.http_status_as_error());
        assert_eq!(config.timeouts().global, Some(Duration::from_secs(10)));
        assert!(matches!(
            config.tls_config().root_certs(),
            ureq::tls::RootCerts::PlatformVerifier
        ));
    }
}

// ---------- Response mapping ----------

#[test]
fn a_full_track_maps_to_typed_playback() {
    let snapshot = parse_playback(player_json()).unwrap();
    assert_eq!(snapshot.state, PlaybackState::Playing);
    let item = snapshot.item.clone().unwrap();
    assert_eq!(item.kind, ItemKind::Track);
    assert_eq!(item.uri, Some(track()));
    assert_eq!(item.title.as_deref(), Some("Fixture Song"));
    assert_eq!(item.artists, ["Fixture Artist", "Second Artist"]);
    assert_eq!(item.collection.as_deref(), Some("Fixture Album"));
    assert_eq!(item.duration, Some(Duration::from_millis(200_000)));
    assert!(!item.local);
    assert_eq!(
        item.content_url.unwrap().as_str(),
        "https://open.spotify.com/track/fixtureTrack0000000001"
    );
    assert_eq!(item.artwork_url.unwrap().as_str(), COVER);
    assert_eq!(snapshot.progress, Some(Duration::from_millis(61_000)));
    assert_eq!(snapshot.duration, Some(Duration::from_millis(200_000)));
    assert_eq!(snapshot.shuffle, Some(true));
    assert_eq!(snapshot.repeat, Some(RepeatMode::Context));
    assert_eq!(snapshot.volume_percent, Some(35));
    assert_eq!(snapshot.saved, SavedState::Unknown);
    let context = snapshot.context.unwrap();
    assert_eq!(
        (context.kind.as_str(), context.uri.as_str()),
        ("playlist", PLAYLIST)
    );
    assert!(context.content_url.is_some());
    let target = snapshot.target.unwrap();
    assert_eq!(target.id, Some(device()));
    assert_eq!(
        (target.name.as_str(), target.kind.as_str()),
        ("Fixture Speaker", "Speaker")
    );
    assert!(target.active && target.supports_volume && !target.restricted);
    let expected: BTreeSet<_> = [
        PlaybackControl::Play,
        PlaybackControl::Pause,
        PlaybackControl::Next,
        PlaybackControl::Shuffle,
        PlaybackControl::Repeat,
        PlaybackControl::Volume,
        PlaybackControl::Transfer,
        PlaybackControl::StartContext,
        PlaybackControl::Seek,
    ]
    .into();
    assert_eq!(snapshot.allowed, expected, "Previous is disallowed");
}

#[test]
fn disallows_are_read_from_either_documented_place_and_restricted_targets_get_no_controls() {
    let mut direct = player_json();
    direct["actions"] = json!({ "pausing": true, "toggling_shuffle": true });
    let allowed = parse_playback(direct).unwrap().allowed;
    assert!(!allowed.contains(&PlaybackControl::Pause));
    assert!(!allowed.contains(&PlaybackControl::Shuffle));
    assert!(allowed.contains(&PlaybackControl::Previous));

    let mut repeat = player_json();
    repeat["actions"] = json!({ "disallows": { "toggling_repeat_context": true } });
    assert!(
        parse_playback(repeat)
            .unwrap()
            .allowed
            .contains(&PlaybackControl::Repeat)
    );

    let mut restricted = player_json();
    restricted["device"]["is_restricted"] = json!(true);
    let allowed = parse_playback(restricted).unwrap().allowed;
    assert_eq!(
        allowed,
        [PlaybackControl::Transfer, PlaybackControl::StartContext].into()
    );

    let mut fixed = player_json();
    fixed["actions"] = json!({ "disallows": { "seeking": true } });
    let allowed = parse_playback(fixed).unwrap().allowed;
    assert!(
        !allowed.contains(&PlaybackControl::Seek),
        "seeking disallowed"
    );
    assert!(allowed.contains(&PlaybackControl::Pause));

    let mut fixed_volume = player_json();
    fixed_volume["device"]["supports_volume"] = json!(false);
    let snapshot = parse_playback(fixed_volume).unwrap();
    assert!(!snapshot.allowed.contains(&PlaybackControl::Volume));
    assert_eq!(snapshot.volume_percent, None);
}

#[test]
fn an_episode_uses_the_episode_and_show_names() {
    let value = json!({
        "is_playing": false,
        "currently_playing_type": "episode",
        "item": {
            "type": "episode",
            "uri": EPISODE,
            "name": "Fixture Episode",
            "duration_ms": 1_800_000,
            "images": [],
            "show": {
                "name": "Fixture Show",
                "publisher": "Fixture Publisher",
                "images": [{ "url": COVER, "width": 300 }]
            },
            "external_urls": { "spotify": "https://open.spotify.com/episode/fixtureEpisode00000001" }
        }
    });
    let snapshot = parse_playback(value).unwrap();
    assert_eq!(snapshot.state, PlaybackState::Paused);
    let item = snapshot.item.unwrap();
    assert_eq!(item.kind, ItemKind::Episode);
    assert_eq!(item.uri, Some(ItemUri(EPISODE.into())));
    assert_eq!(item.title.as_deref(), Some("Fixture Episode"));
    assert_eq!(item.collection.as_deref(), Some("Fixture Show"));
    assert!(
        item.artists.is_empty(),
        "no artist is invented for an episode"
    );
    assert_eq!(item.artwork_url.unwrap().as_str(), COVER);
    assert!(item.content_url.is_some());
}

#[test]
fn a_local_track_keeps_its_supplied_text_and_gets_no_uri_link_or_art() {
    let value = json!({
        "is_playing": true,
        "item": {
            "type": "track",
            "uri": "spotify:local:Fixture+Artist:Fixture+Album:Local+Song:180",
            "name": "Local Song",
            "is_local": true,
            "artists": [{ "name": "Fixture Artist" }],
            "album": { "name": "Fixture Album", "images": [{ "url": COVER, "width": 300 }] },
            "external_urls": { "spotify": "https://open.spotify.com/track/fixtureTrack0000000001" }
        }
    });
    let item = parse_playback(value).unwrap().item.unwrap();
    assert!(item.local);
    assert_eq!(item.title.as_deref(), Some("Local Song"));
    assert_eq!(item.uri, None);
    assert_eq!(item.content_url, None);
    assert_eq!(item.artwork_url, None);
}

#[test]
fn unknown_items_and_ads_get_no_invented_text_or_links() {
    let value = json!({
        "is_playing": true,
        "currently_playing_type": "unknown",
        "device": { "id": DEVICE, "name": "Fixture Speaker" },
        "item": {
            "type": "chapter",
            "uri": "spotify:chapter:fixtureChapter00000001",
            "name": "Fixture Chapter",
            "external_urls": { "spotify": "https://open.spotify.com/chapter/x" }
        }
    });
    let item = parse_playback(value).unwrap().item.unwrap();
    assert_eq!(
        item,
        PlaybackItem {
            kind: ItemKind::Unknown,
            uri: None,
            title: None,
            artists: vec![],
            collection: None,
            duration: None,
            local: false,
            content_url: None,
            artwork_url: None,
        }
    );

    let mut ad = player_json();
    ad["currently_playing_type"] = json!("ad");
    let snapshot = parse_playback(ad).unwrap();
    assert_eq!(snapshot.item, None);
    assert_eq!(snapshot.state, PlaybackState::Playing);
}

#[test]
fn null_and_missing_fields_keep_a_healthy_session() {
    let idle_bodies = [
        json!({}),
        json!({
            "device": null, "item": null, "context": null, "actions": null,
            "is_playing": null, "progress_ms": null, "shuffle_state": null,
            "repeat_state": null, "currently_playing_type": null
        }),
        json!({ "is_playing": false, "item": null }),
    ];
    for body in idle_bodies {
        let snapshot = parse_playback(body.clone()).unwrap();
        assert_eq!(snapshot.state, PlaybackState::Idle, "{body}");
        assert_eq!(snapshot.item, None, "{body}");
    }
    let sparse = parse_playback(json!({
        "is_playing": true,
        "repeat_state": "sometimes",
        "item": {
            "type": "track", "name": null, "artists": null, "album": null,
            "external_urls": null, "uri": null, "duration_ms": null
        },
        "device": { "id": null, "name": null, "volume_percent": null }
    }))
    .unwrap();
    assert_eq!(sparse.state, PlaybackState::Playing);
    assert_eq!(sparse.repeat, None);
    let item = sparse.item.unwrap();
    assert_eq!(
        (item.kind, item.title, item.uri),
        (ItemKind::Track, None, None)
    );
    let target = sparse.target.unwrap();
    assert_eq!(target.id, None, "a target without an ID is display-only");
    assert_eq!(target.name, "");
}

#[test]
fn only_spotify_https_links_and_artwork_hosts_survive_mapping() {
    for raw in [
        "http://open.spotify.com/track/x",
        "https://open.spotify.com.evil.example/track/x",
        "https://user@open.spotify.com/track/x",
        "https://open.spotify.com:444/track/x",
        "https://evil.example/track/x",
        "javascript:alert(1)",
        "",
    ] {
        assert_eq!(content_url(raw), None, "{raw}");
    }
    assert!(content_url("https://open.spotify.com/track/x").is_some());

    for raw in [
        "http://i.scdn.co/image/x",
        "https://i.scdn.co.evil.example/image/x",
        "https://user:pass@i.scdn.co/image/x",
        "https://i.scdn.co:8443/image/x",
        "https://api.spotify.com/v1/me",
        "https://accounts.spotify.com/x",
        "https://open.spotify.com/image/x",
        "http://127.0.0.1/image/x",
    ] {
        assert_eq!(artwork_url(raw), None, "{raw}");
    }
    for raw in [
        "https://i.scdn.co/image/x",
        "https://mosaic.scdn.co/640/x",
        "https://image-cdn-ak.spotifycdn.com/image/x",
        "https://image-cdn-fa.spotifycdn.com/image/x",
    ] {
        assert!(artwork_url(raw).is_some(), "{raw}");
    }

    let mut hostile = player_json();
    hostile["item"]["external_urls"]["spotify"] = json!("https://evil.example/track/x");
    hostile["item"]["album"]["images"] =
        json!([{ "url": "https://evil.example/cover.jpg", "width": 640 }]);
    let item = parse_playback(hostile).unwrap().item.unwrap();
    assert_eq!((item.content_url, item.artwork_url), (None, None));
}

#[test]
fn malformed_bodies_are_invalid_responses() {
    for body in [
        "not json",
        "[]",
        r#"{"is_playing":"yes"}"#,
        r#"{"item":{"type":"track","name":42}}"#,
        r#"{"item":{"type":"episode","show":"x"}}"#,
        r#"{"item":7}"#,
        r#"{"device":{"volume_percent":"loud"}}"#,
    ] {
        assert_eq!(
            wire::playback(body.as_bytes(), Instant::now()),
            Err(SpotifyError::InvalidResponse),
            "{body}"
        );
    }
    for body in ["[]", "[true,false]", r#"{"saved":true}"#, "true", ""] {
        assert_eq!(
            wire::contains(body.as_bytes()),
            Err(SpotifyError::InvalidResponse),
            "{body}"
        );
    }
    assert_eq!(
        wire::queue(b"{\"queue\":7}"),
        Err(SpotifyError::InvalidResponse)
    );
    assert_eq!(
        wire::devices(b"{\"devices\":{}}"),
        Err(SpotifyError::InvalidResponse)
    );
}

#[test]
fn queue_and_devices_map_sparse_rows() {
    let queue = wire::queue(
        json!({
            "currently_playing": player_json()["item"],
            "queue": [null, { "type": "episode", "uri": EPISODE, "name": "Next Episode" }, { "type": "chapter" }]
        })
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(queue.current.unwrap().uri, Some(track()));
    let kinds: Vec<ItemKind> = queue.up_next.iter().map(|q| q.item.kind).collect();
    assert_eq!(kinds, [ItemKind::Episode, ItemKind::Unknown]);
    assert_eq!(queue.up_next[0].item.title.as_deref(), Some("Next Episode"));

    let devices = wire::devices(
        json!({ "devices": [
            { "id": DEVICE, "name": "Fixture Speaker", "type": "Speaker", "is_active": true,
              "supports_volume": true, "volume_percent": 120 },
            { "id": null, "name": "Hidden", "type": "Computer", "is_restricted": true,
              "is_private_session": true, "supports_volume": false, "volume_percent": 50 },
            null
        ]})
        .to_string()
        .as_bytes(),
    )
    .unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(
        devices[0].volume_percent, None,
        "out of range volume is dropped"
    );
    assert!(devices[0].active);
    assert_eq!(devices[1].id, None);
    assert!(devices[1].restricted && devices[1].private_session);
    assert_eq!(devices[1].volume_percent, None);
}

// ---------- Statuses over HTTP ----------

#[test]
fn no_content_and_empty_reads_are_idle_or_empty() {
    let fixture = Fixture::start();
    fixture
        .reply(Reply::status(204))
        .reply(Reply::status(200))
        .reply(Reply::status(204))
        .reply(Reply::status(204))
        .reply(Reply::status(204));
    let api = api(&fixture);
    for snapshot in [
        api.playback(&token()).unwrap(),
        api.playback(&token()).unwrap(),
    ] {
        assert_eq!(snapshot.state, PlaybackState::Idle);
        assert_eq!((snapshot.item, snapshot.target), (None, None));
    }
    assert_eq!(
        api.currently_playing(&token()).unwrap().state,
        PlaybackState::Idle
    );
    assert_eq!(api.queue(&token()).unwrap(), Default::default());
    assert_eq!(api.devices(&token()).unwrap(), Vec::<ConnectTarget>::new());
}

#[test]
fn a_parsed_player_response_reaches_the_caller() {
    let fixture = Fixture::start();
    fixture.reply(Reply::json(200, &player_json().to_string()));
    let snapshot = api(&fixture).playback(&token()).unwrap();
    assert_eq!(snapshot.item.unwrap().uri, Some(track()));
}

fn error_body(status: u16, message: &str, reason: Option<&str>) -> String {
    let mut error = json!({ "status": status, "message": message });
    if let Some(reason) = reason {
        error["reason"] = json!(reason);
    }
    json!({ "error": error }).to_string()
}

/// One adapter call under test, with its result reduced to success or the error.
type StatusCall = fn(&HttpSpotifyApi) -> Result<(), SpotifyError>;

#[test]
fn statuses_map_to_typed_errors() {
    let play: StatusCall = |a| a.play(&token(), None);
    let next: StatusCall = |a| a.next(&token(), None);
    let read: StatusCall = |a| a.playback(&token()).map(drop);
    let save: StatusCall = |a| a.save(&token(), &track());
    let start: StatusCall = |a| a.start_context(&token(), &device(), &playlist());
    let secs = |s| Some(Duration::from_secs(s));
    let cases: Vec<(&str, Reply, StatusCall, SpotifyError)> = vec![
        (
            "401 expired",
            Reply::json(401, &error_body(401, "The access token expired", None)),
            read,
            SpotifyError::Unauthorized,
        ),
        (
            "401 bare",
            Reply::status(401),
            play,
            SpotifyError::Unauthorized,
        ),
        (
            "401 scope",
            Reply::json(401, &error_body(401, "Insufficient client scope", None)),
            save,
            SpotifyError::InsufficientScope,
        ),
        (
            "403 scope",
            Reply::json(403, &error_body(403, "Insufficient client scope", None)),
            save,
            SpotifyError::InsufficientScope,
        ),
        (
            "403 generic",
            Reply::json(403, &error_body(403, "Forbidden", None)),
            play,
            SpotifyError::AccessRefused,
        ),
        (
            "403 html",
            Reply::status(403).body(b"<html>denied</html>"),
            play,
            SpotifyError::AccessRefused,
        ),
        (
            "403 unknown reason",
            Reply::json(403, &error_body(403, "Restricted", Some("UNKNOWN"))),
            play,
            SpotifyError::AccessRefused,
        ),
        (
            "403 premium (provisional)",
            Reply::json(
                403,
                &error_body(
                    403,
                    "Player command failed: Premium required",
                    Some("PREMIUM_REQUIRED"),
                ),
            ),
            play,
            SpotifyError::PremiumRequired,
        ),
        (
            "404 no device",
            Reply::json(
                404,
                &error_body(
                    404,
                    "Player command failed: No active device found",
                    Some("NO_ACTIVE_DEVICE"),
                ),
            ),
            next,
            SpotifyError::NoActiveTarget,
        ),
        (
            "404 player",
            Reply::status(404),
            next,
            SpotifyError::NoActiveTarget,
        ),
        (
            "404 library",
            Reply::status(404),
            save,
            SpotifyError::Unavailable,
        ),
        (
            "429 retry-after",
            Reply::status(429).header("Retry-After", "7"),
            read,
            SpotifyError::RateLimited {
                retry_after: secs(7),
            },
        ),
        (
            "429 bare",
            Reply::status(429),
            next,
            SpotifyError::RateLimited { retry_after: None },
        ),
        (
            "429 malformed",
            Reply::status(429).header("Retry-After", "soon"),
            read,
            SpotifyError::RateLimited { retry_after: None },
        ),
        (
            "429 http-date",
            Reply::status(429).header("Retry-After", "Wed, 21 Oct 2026 07:28:00 GMT"),
            read,
            SpotifyError::RateLimited { retry_after: None },
        ),
        (
            "429 quota",
            Reply::json(
                429,
                &error_body(429, "Quota exceeded", Some("QUOTA_EXCEEDED")),
            )
            .header("Retry-After", "30"),
            read,
            SpotifyError::QuotaExceeded {
                retry_after: secs(30),
            },
        ),
        (
            "429 quota bare",
            Reply::json(
                429,
                &error_body(429, "Quota exceeded", Some("QUOTA_EXCEEDED")),
            ),
            play,
            SpotifyError::QuotaExceeded { retry_after: None },
        ),
        (
            "400 start",
            Reply::json(400, &error_body(400, "Invalid context uri", None)),
            start,
            SpotifyError::InvalidPlaylist,
        ),
        (
            "400 other",
            Reply::json(400, &error_body(400, "Bad request", None)),
            play,
            SpotifyError::InvalidResponse,
        ),
        ("502", Reply::status(502), read, SpotifyError::Transport),
        (
            "503",
            Reply::status(503).header("Retry-After", "5"),
            play,
            SpotifyError::Transport,
        ),
        (
            "302 not followed",
            Reply::status(302).header("Location", "/v1/me/player"),
            read,
            SpotifyError::InvalidResponse,
        ),
        (
            "200 malformed",
            Reply::json(200, "{\"is_playing\":"),
            read,
            SpotifyError::InvalidResponse,
        ),
    ];
    for (label, reply, call, expected) in cases {
        let fixture = Fixture::start();
        fixture.reply(reply);
        assert_eq!(call(&api(&fixture)), Err(expected), "{label}");
        fixture.only();
    }
}

#[test]
fn errors_carry_no_server_text_or_bearer() {
    let fixture = Fixture::start();
    fixture.reply(Reply::json(
        403,
        &error_body(
            403,
            "fixture-secret-detail fixture-token",
            Some("PREMIUM_REQUIRED"),
        ),
    ));
    let error = api(&fixture).play(&token(), None).unwrap_err();
    let shown = format!("{error:?}");
    assert!(
        !shown.contains("fixture-secret-detail") && !shown.contains(TOKEN),
        "{shown}"
    );
}

#[test]
fn writes_accept_any_success_status_and_ignore_the_body() {
    for reply in [
        Reply::status(200).body(b"not json"),
        Reply::status(202),
        Reply::status(204),
    ] {
        let fixture = Fixture::start();
        fixture.reply(reply);
        assert_eq!(api(&fixture).next(&token(), None), Ok(()));
    }
}

#[test]
fn oversized_reads_are_refused() {
    let fixture = Fixture::start();
    let padding = "x".repeat(2 * 1024 * 1024);
    fixture.reply(Reply::json(200, &format!("{{\"padding\":\"{padding}\"}}")));
    assert_eq!(
        api(&fixture).playback(&token()),
        Err(SpotifyError::InvalidResponse)
    );
}

// ---------- 401: one refresh, then one retry ----------

#[derive(Default)]
struct FixtureTokens {
    unauthorized: Mutex<Vec<String>>,
}

impl FixtureTokens {
    fn rejected(&self) -> Vec<String> {
        self.unauthorized.lock().unwrap().clone()
    }
}

impl TokenSource for FixtureTokens {
    fn access_token(&self) -> Result<AccessToken, SpotifyError> {
        Ok(AccessToken::new("fixture-token-1".into()))
    }
    fn on_unauthorized(&self, rejected: &AccessToken) -> Result<AccessToken, SpotifyError> {
        self.unauthorized
            .lock()
            .unwrap()
            .push(rejected.expose().to_owned());
        Ok(AccessToken::new("fixture-token-2".into()))
    }
    fn connect(&self, _: &str) -> Result<(), SpotifyError> {
        Ok(())
    }
    fn cancel(&self) {}
    fn disconnect(&self) -> Result<(), SpotifyError> {
        Ok(())
    }
    fn set_enabled(&self, _: bool) {}
    fn phase(&self) -> ConnectionPhase {
        ConnectionPhase::Connected
    }
    fn granted_scopes(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }
}

fn bearers(fixture: &Fixture) -> Vec<String> {
    fixture
        .requests()
        .iter()
        .map(|r| r.header("authorization").unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn a_401_refreshes_once_and_retries_once_with_the_replacement() {
    let fixture = Fixture::start();
    fixture.reply(Reply::status(401)).reply(Reply::status(204));
    let tokens = FixtureTokens::default();
    let api = api(&fixture);
    assert_eq!(
        authorized(&tokens, |t| api.next(t, Some(&device()))),
        Ok(())
    );
    assert_eq!(tokens.rejected(), ["fixture-token-1"]);
    assert_eq!(
        bearers(&fixture),
        ["Bearer fixture-token-1", "Bearer fixture-token-2"]
    );
}

#[test]
fn a_second_401_is_returned_without_another_refresh_or_request() {
    let fixture = Fixture::start();
    fixture
        .reply(Reply::status(401))
        .reply(Reply::status(401))
        .reply(Reply::status(204));
    let tokens = FixtureTokens::default();
    let api = api(&fixture);
    let result = authorized(&tokens, |t| api.playback(t).map(drop));
    assert_eq!(result, Err(SpotifyError::Unauthorized));
    assert_eq!(tokens.rejected().len(), 1);
    assert_eq!(fixture.requests().len(), 2);
}

#[test]
fn other_errors_never_refresh_or_retry() {
    let replies = [
        Reply::status(403),
        Reply::status(429).header("Retry-After", "3"),
        Reply::json(401, &error_body(401, "Insufficient client scope", None)),
        Reply::status(500),
    ];
    for reply in replies {
        let fixture = Fixture::start();
        fixture.reply(reply.clone()).reply(Reply::status(204));
        let tokens = FixtureTokens::default();
        let api = api(&fixture);
        assert!(
            authorized(&tokens, |t| api.next(t, None)).is_err(),
            "{reply:?}"
        );
        assert!(tokens.rejected().is_empty(), "{reply:?}");
        assert_eq!(fixture.requests().len(), 1, "{reply:?}");
    }
}

// ---------- Ambiguous writes ----------

#[test]
fn a_timed_out_write_is_never_replayed() {
    type Write = fn(&HttpSpotifyApi, &AccessToken) -> Result<(), SpotifyError>;
    let writes: [(&str, Write); 6] = [
        ("next", |a, t| a.next(t, Some(&device()))),
        ("previous", |a, t| a.previous(t, None)),
        ("start", |a, t| a.start_context(t, &device(), &playlist())),
        ("transfer", |a, t| a.transfer(t, &device())),
        ("play", |a, t| a.play(t, None)),
        ("save", |a, t| a.save(t, &track())),
    ];
    for (label, write) in writes {
        let fixture = Fixture::start();
        fixture
            .reply(Reply::status(204).delay(Duration::from_millis(1500)))
            .reply(Reply::status(204))
            .reply(Reply::status(204));
        let api = HttpSpotifyApi::fixture(&fixture.origin(), Duration::from_millis(300));
        let tokens = FixtureTokens::default();
        let result = authorized(&tokens, |t| write(&api, t));
        assert_eq!(result, Err(SpotifyError::Transport), "{label}");
        wait_for_requests(&fixture, 1);
        thread::sleep(Duration::from_millis(400));
        assert_eq!(fixture.requests().len(), 1, "{label} was replayed");
        assert!(tokens.rejected().is_empty(), "{label}");
    }
}

// ---------- Artwork ----------

fn image(body: &[u8]) -> Reply {
    Reply::status(200)
        .header("Content-Type", "image/jpeg")
        .body(body)
}

#[test]
fn the_bearer_never_reaches_the_artwork_host() {
    let fixture = Fixture::start();
    fixture
        .reply(Reply::json(200, &player_json().to_string()))
        .reply(Reply::status(302).header("Location", "/image/final"))
        .reply(image(b"fixture-jpeg"));
    let api = api(&fixture);
    api.playback(&token()).unwrap();
    let artwork = api.artwork(&fixture.url("/image/start")).unwrap();
    assert_eq!(
        artwork,
        Artwork {
            content_type: "image/jpeg".into(),
            bytes: Arc::from(&b"fixture-jpeg"[..]),
        }
    );
    let requests = fixture.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer fixture-token")
    );
    for request in &requests[1..] {
        assert!(request.path.starts_with("/image/"), "{request:?}");
        assert_eq!(request.header("authorization"), None, "{request:?}");
        assert!(
            request.headers.iter().all(|(_, v)| !v.contains(TOKEN)),
            "{request:?}"
        );
    }
}

#[test]
fn production_artwork_refuses_other_origins_without_connecting() {
    let fixture = Fixture::start();
    let api = HttpSpotifyApi::new();
    for url in [
        fixture.url("/image/x"),
        Url::parse("https://api.spotify.com/v1/me/player").unwrap(),
        Url::parse("https://evil.example/image/x").unwrap(),
        Url::parse("http://i.scdn.co/image/x").unwrap(),
    ] {
        assert_eq!(
            api.artwork(&url),
            Err(SpotifyError::InvalidResponse),
            "{url}"
        );
    }
    assert!(fixture.requests().is_empty());
}

#[test]
fn artwork_redirects_to_another_origin_are_refused() {
    let fixture = Fixture::start();
    let elsewhere = format!(
        "http://127.0.0.2:{}/image/x",
        fixture.origin().port().unwrap()
    );
    for location in [
        elsewhere.as_str(),
        "https://i.scdn.co/image/x",
        "//evil.example/x",
    ] {
        let fixture = Fixture::start();
        fixture.reply(Reply::status(302).header("Location", location));
        let result = api(&fixture).artwork(&fixture.url("/image/x"));
        assert_eq!(result, Err(SpotifyError::InvalidResponse), "{location}");
        fixture.only();
    }
}

#[test]
fn artwork_bounds_type_size_and_redirects() {
    let fetch = |reply: Vec<Reply>| {
        let fixture = Fixture::start();
        for reply in reply {
            fixture.reply(reply);
        }
        let result = api(&fixture).artwork(&fixture.url("/image/x"));
        (result, fixture.requests().len())
    };
    let html = Reply::status(200)
        .header("Content-Type", "text/html")
        .body(b"<html>");
    assert_eq!(fetch(vec![html]).0, Err(SpotifyError::InvalidResponse));
    assert_eq!(
        fetch(vec![Reply::status(200).body(b"x")]).0,
        Err(SpotifyError::InvalidResponse)
    );
    assert_eq!(
        fetch(vec![image(b"")]).0,
        Err(SpotifyError::InvalidResponse)
    );
    let oversized = vec![0u8; ARTWORK_LIMIT as usize + 1];
    assert_eq!(
        fetch(vec![image(&oversized)]).0,
        Err(SpotifyError::InvalidResponse)
    );
    assert_eq!(
        fetch(vec![Reply::status(404)]).0,
        Err(SpotifyError::Unavailable)
    );
    assert_eq!(
        fetch(vec![Reply::status(429).header("Retry-After", "4")]).0,
        Err(SpotifyError::RateLimited {
            retry_after: Some(Duration::from_secs(4))
        })
    );
    let png = Reply::status(200)
        .header("Content-Type", "image/PNG; charset=binary")
        .body(b"png");
    assert_eq!(fetch(vec![png]).0.unwrap().content_type, "image/png");
    let hop = || Reply::status(301).header("Location", "/image/next");
    let (result, requests) = fetch(vec![hop(), hop(), hop(), hop(), image(b"x")]);
    assert_eq!(result, Err(SpotifyError::InvalidResponse));
    assert_eq!(requests, 4, "three redirects at most");
}

// ---------- The in-memory fake ----------

fn fake_with_device() -> FakeSpotifyApi {
    let fake = FakeSpotifyApi::new();
    let target = ConnectTarget {
        id: Some(device()),
        name: "Fixture Speaker".into(),
        kind: "Speaker".into(),
        active: false,
        restricted: false,
        private_session: false,
        supports_volume: true,
        volume_percent: Some(20),
    };
    fake.state().devices.push(target);
    fake
}

fn queued(uri: &str) -> QueueItem {
    QueueItem {
        item: PlaybackItem {
            kind: ItemKind::Track,
            uri: Some(ItemUri(uri.into())),
            title: Some("Queued".into()),
            artists: vec![],
            collection: None,
            duration: Some(Duration::from_secs(90)),
            local: false,
            content_url: None,
            artwork_url: None,
        },
    }
}

#[test]
fn the_fake_tracks_player_state_and_logs_calls() {
    let fake = fake_with_device();
    assert_eq!(fake.playback(&token()).unwrap().state, PlaybackState::Idle);
    assert_eq!(fake.play(&token(), None), Err(SpotifyError::NoActiveTarget));
    let unknown = ConnectDeviceId("fixture-device-2".into());
    assert_eq!(
        fake.transfer(&token(), &unknown),
        Err(SpotifyError::NoActiveTarget)
    );

    fake.transfer(&token(), &device()).unwrap();
    fake.play(&token(), None).unwrap();
    fake.shuffle(&token(), None, true).unwrap();
    fake.repeat(&token(), None, RepeatMode::Track).unwrap();
    fake.volume(&token(), None, 120).unwrap();
    let snapshot = fake.playback(&token()).unwrap();
    assert_eq!(snapshot.state, PlaybackState::Playing);
    assert_eq!(snapshot.target.unwrap().id, Some(device()));
    assert_eq!(snapshot.shuffle, Some(true));
    assert_eq!(snapshot.repeat, Some(RepeatMode::Track));
    assert_eq!(snapshot.volume_percent, Some(100));
    fake.seek(&token(), None, Duration::from_secs(30)).unwrap();
    assert_eq!(
        fake.playback(&token()).unwrap().progress,
        Some(Duration::from_secs(30))
    );

    fake.state().queue.up_next.push(queued(TRACK));
    fake.next(&token(), None).unwrap();
    assert_eq!(
        fake.playback(&token()).unwrap().item.unwrap().uri,
        Some(track())
    );
    assert_eq!(fake.contains(&token(), &track()), Ok(false));
    fake.save(&token(), &track()).unwrap();
    assert_eq!(fake.contains(&token(), &track()), Ok(true));
    assert_eq!(fake.playback(&token()).unwrap().saved, SavedState::Saved);
    fake.remove(&token(), &track()).unwrap();
    assert_eq!(fake.playback(&token()).unwrap().saved, SavedState::Unsaved);

    fake.start_context(&token(), &device(), &playlist())
        .unwrap();
    assert_eq!(
        fake.playback(&token()).unwrap().context.unwrap().uri,
        PLAYLIST
    );
    assert_eq!(
        fake.start_context(&token(), &device(), &PlaylistUri("x".into())),
        Err(SpotifyError::InvalidPlaylist)
    );

    let shuffle = fake
        .calls()
        .into_iter()
        .find(|c| c.endpoint() == Some(Endpoint::Shuffle))
        .unwrap();
    assert_eq!(
        shuffle,
        FakeCall::Api {
            endpoint: Endpoint::Shuffle,
            bearer: TOKEN.into(),
            target: None,
            argument: Some("true".into()),
        }
    );
    assert_eq!(fake.count(Endpoint::StartContext), 2);
}

#[test]
fn the_fake_fails_on_request_and_rejects_stale_bearers() {
    let fake = fake_with_device();
    fake.fail_next(
        Endpoint::Next,
        SpotifyError::RateLimited { retry_after: None },
    );
    fake.transfer(&token(), &device()).unwrap();
    assert_eq!(
        fake.next(&token(), None),
        Err(SpotifyError::RateLimited { retry_after: None })
    );
    assert_eq!(fake.next(&token(), None), Ok(()), "a failure applies once");

    fake.state().accepted_bearer = Some("fixture-token-2".into());
    let tokens = FixtureTokens::default();
    assert_eq!(authorized(&tokens, |t| fake.pause(t, None)), Ok(()));
    assert_eq!(tokens.rejected(), ["fixture-token-1"]);
    let bearers: Vec<String> = fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Api {
                endpoint: Endpoint::Pause,
                bearer,
                ..
            } => Some(bearer),
            _ => None,
        })
        .collect();
    assert_eq!(bearers, ["fixture-token-1", "fixture-token-2"]);
}

#[test]
fn the_fake_serves_only_spotify_artwork() {
    let fake = FakeSpotifyApi::new();
    let cover = Url::parse(COVER).unwrap();
    let art = Artwork {
        content_type: "image/jpeg".into(),
        bytes: Arc::from(&b"fixture-jpeg"[..]),
    };
    fake.state().artwork.insert(cover.clone(), art.clone());
    assert_eq!(fake.artwork(&cover), Ok(art));
    let elsewhere = Url::parse("https://evil.example/cover.jpg").unwrap();
    assert_eq!(fake.artwork(&elsewhere), Err(SpotifyError::InvalidResponse));
    fake.fail_next_artwork(SpotifyError::Transport);
    assert_eq!(fake.artwork(&cover), Err(SpotifyError::Transport));
    let missing = Url::parse("https://i.scdn.co/image/missing").unwrap();
    assert_eq!(fake.artwork(&missing), Err(SpotifyError::Unavailable));
}
