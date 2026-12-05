mod virtual_support;

use std::{sync::Arc, time::Duration};

use td_companion::{
    companion::{Companion, Config},
    editor::{AddTarget, GifWork},
};
use td_core::{Layout, Orientation, editing::Capabilities, layout::Page, settings::VirtualDisplay};

#[tokio::test(flavor = "multi_thread")]
async fn editor_prepares_and_sends_a_gif_at_the_virtual_devices_tile_size() {
    let data = tempfile::tempdir().unwrap();
    let mut config = Config::mock(data.path().into());
    config.monitors = Arc::new(virtual_support::primary(1600, 900));
    let companion = Companion::start(config).await.unwrap();
    let handle = companion.handle();
    let devices = handle.virtual_devices();
    let config = devices.add("Desk", VirtualDisplay::Primary).unwrap();
    let display = virtual_support::target(devices).await;
    let deck = devices.display_ready(&display).unwrap();
    let mut editor = handle.open_editor(&config.id).unwrap();
    editor
        .start(Layout {
            schema: 1,
            name: "Animations".into(),
            orientation: Orientation::Landscape,
            full_screen: false,
            pages: vec![Page::Grid {
                id: "desk".into(),
                title: "Desk".into(),
                rows: 2,
                cols: 3,
                tiles: Vec::new(),
            }],
        })
        .unwrap();
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 1, 1, &[0, 0, 0, 255, 0, 0]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for color in [0, 1] {
            encoder
                .write_frame(&gif::Frame {
                    width: 1,
                    height: 1,
                    delay: 10,
                    buffer: std::borrow::Cow::Owned(vec![color]),
                    ..Default::default()
                })
                .unwrap();
        }
    }
    let tile = editor
        .add_gif("loop.gif".into(), bytes, AddTarget::Auto)
        .unwrap();
    let target = editor.gif_target(&tile).unwrap();
    assert!(target.width > 128 && target.height > 128);
    tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(work) = editor.gif_work(&tile) {
            assert!(!matches!(work, GifWork::Failed { .. }), "{work:?}");
            editor.changed().await.unwrap();
        }
    })
    .await
    .unwrap();

    editor.send(Capabilities::default()).await.unwrap();
    let view = deck.view();
    let tile = &view.tiles[0];
    assert!(tile.gif);
    assert_eq!((tile.rect.w, tile.rect.h), (target.width, target.height));
    let stored = deck.asset(tile.asset.as_deref().unwrap()).unwrap();
    let actual = td_host::gif_normalize::inspect_normalized(&stored).unwrap();
    assert_eq!((actual.width, actual.height), (tile.rect.w, tile.rect.h));
    assert_eq!(actual.frames, 2);
}
