mod virtual_support;

use std::time::Duration;

use td_companion::{
    devices::{ControlLayout, DeviceId},
    jobs::JobState,
    testing::TestCompanion,
};
use td_core::{Layout, Orientation, live::LiveValue, settings::VirtualDisplay};
use td_host::integrations::{media::Playback, volume::Snapshot};
use td_virtual::Deck;

const MEDIA: &[u8] = include_bytes!("../../../../schema/examples/media.json");

fn use_controls(deck: &Deck) {
    let view = deck.view();
    let bar = view.tiles[0].rect;
    let track_y = bar.y + i32::from(bar.h) - 34;
    deck.pointer_down(bar.x + 100, track_y);
    deck.pointer_move(bar.x + 347, track_y);
    deck.pointer_up(bar.x + 347, track_y);

    let playing = view.tiles[2].rect;
    let play = (playing.x + 330, playing.y + i32::from(playing.h) - 48);
    deck.pointer_down(play.0, play.1);
    deck.pointer_up(play.0, play.1);
}

fn controls_are_live(deck: &Deck) -> bool {
    let view = deck.view();
    [(0, "value", 0.4), (2, "state", 2.0)]
        .into_iter()
        .all(|(index, stream, value)| {
            view.tiles.get(index).is_some_and(|tile| {
                tile.live.iter().any(|reading| {
                    reading.id == stream
                        && !reading.stale
                        && reading.value == LiveValue::Number(value)
                })
            })
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn virtual_controls_set_volume_and_toggle_playback_only_with_a_pushed_copy() {
    let companion = TestCompanion::start_with_monitors(virtual_support::primary(1024, 600)).await;
    let handle = companion.handle();
    let layout = Layout::parse(MEDIA).unwrap();
    let bytes = layout.to_canonical_json();

    // Seed the Device's slot without sending the Layout from this Companion.
    let disk = companion.data_dir().join("virtual-device");
    let service = handle.clone();
    let saved = bytes.clone();
    let config = tokio::task::spawn_blocking(move || {
        let config = service
            .virtual_devices()
            .add("Desk", VirtualDisplay::Primary)
            .unwrap();
        let slots = disk.join(&config.id);
        std::fs::create_dir_all(&slots).unwrap();
        std::fs::write(slots.join("landscape.json"), saved).unwrap();
        config
    })
    .await
    .unwrap();
    let id = DeviceId::parse(&config.id).unwrap();
    let display = virtual_support::target(handle.virtual_devices()).await;
    let service = handle.clone();
    let deck =
        tokio::task::spawn_blocking(move || service.virtual_devices().display_ready(&display))
            .await
            .unwrap()
            .unwrap();

    let (volume, media) = companion.control_fakes();
    companion.until(|_| media.running()).await;
    let generation = media.begin();
    media.metadata(generation, "Test track", "Test artist", Playback::Playing);
    volume
        .publish(Some(Snapshot {
            level: 0.4,
            muted: false,
        }))
        .unwrap();
    companion
        .until(|td| {
            controls_are_live(&deck)
                && td.device(&id).is_some_and(|d| {
                    matches!(
                        d.control_layout,
                        ControlLayout::NoPushedCopy {
                            has_controls: true,
                            ..
                        }
                    )
                })
        })
        .await;

    use_controls(&deck);
    companion
        .until(|_| {
            handle
                .actions()
                .log(Some(&id))
                .iter()
                .any(|entry| entry.tile == "playing" && entry.status == "failed")
        })
        .await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            companion.until(|_| volume.sets() != 0)
        )
        .await
        .is_err(),
        "a drag reached the volume Integration without a Pushed copy"
    );
    assert!(media.commands().is_empty());

    let job = handle
        .layout_operations()
        .push(config.id, Orientation::Landscape, bytes, None)
        .await
        .unwrap();
    assert_eq!(companion.wait(&job).await.state, JobState::Succeeded);
    companion
        .until(|td| {
            controls_are_live(&deck)
                && td.device(&id).is_some_and(|d| {
                    matches!(
                        d.control_layout,
                        ControlLayout::Matches {
                            has_controls: true,
                            ..
                        }
                    )
                })
        })
        .await;

    use_controls(&deck);
    companion
        .until(|_| {
            volume
                .snapshot()
                .is_some_and(|snapshot| snapshot.level == 0.75)
                && media
                    .commands()
                    .iter()
                    .any(|command| command == "play_pause")
        })
        .await;
    assert_eq!(media.commands(), ["play_pause"]);
}
