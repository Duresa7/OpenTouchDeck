use std::{borrow::Cow, time::Duration};

use gif::{DisposalMethod, Encoder, Frame, Repeat};
use image::Rgba;
use td_host::{
    deck_assets::{
        AssetError, GifFrames, GifLimits, GifPlayer, Rgba8Image, decode_gif, decode_stored_gif,
        decode_tdi1,
    },
    icon_pack::{SIDE, pack},
};

const LIMITS: GifLimits = GifLimits {
    max_frames: 8,
    max_decoded_bytes: 256,
};

#[test]
fn tdi1_round_trip_preserves_quantized_color_and_alpha() {
    let expected = Rgba8Image::from_fn(SIDE, SIDE, |x, y| {
        let (r, g, b) = ((x % 32) as u8, y as u8, ((x ^ y) % 32) as u8);
        Rgba([
            (r << 3) | (r >> 2),
            (g << 2) | (g >> 4),
            (b << 3) | (b >> 2),
            (x * 3 + y) as u8,
        ])
    });
    let mut encoded = pack(&expected);
    assert_eq!(decode_tdi1(&encoded).unwrap(), expected);
    encoded[10] = 1;
    assert_eq!(decode_tdi1(&encoded), Err(AssetError::InvalidTdi1));
    assert_eq!(decode_tdi1(&encoded[..3]), Err(AssetError::InvalidTdi1));
}

fn gif_bytes(frames: &[Frame<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, 2, 1, &[0, 0, 0, 255, 0, 0, 0, 255, 0]).unwrap();
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for frame in frames {
            encoder.write_frame(frame).unwrap();
        }
    }
    bytes
}

fn frame(left: u16, indices: &'static [u8], delay: u16, dispose: DisposalMethod) -> Frame<'static> {
    Frame {
        left,
        width: indices.len() as u16,
        height: 1,
        delay,
        dispose,
        transparent: Some(0),
        buffer: Cow::Borrowed(indices),
        ..Frame::default()
    }
}

fn background_gif() -> Vec<u8> {
    gif_bytes(&[
        frame(0, &[1], 10, DisposalMethod::Background),
        frame(0, &[0, 2], 15, DisposalMethod::Keep),
    ])
}

#[test]
fn gif_composites_background_disposal_and_loops_at_frame_boundaries() {
    let decoded = decode_gif(&background_gif(), LIMITS).unwrap();
    let frames = decoded.frames();
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].image.as_raw(), &[255, 0, 0, 255, 0, 0, 0, 0]);
    assert_eq!(frames[1].image.as_raw(), &[0, 0, 0, 0, 0, 255, 0, 255]);
    assert_eq!(frames[0].delay, Duration::from_millis(100));
    assert_eq!(frames[1].delay, Duration::from_millis(150));
    let player = GifPlayer::new(&decoded);
    for (elapsed, index) in [(0, 0), (99, 0), (100, 1), (249, 1), (250, 0), (1_100, 1)] {
        assert_eq!(player.frame_index(Duration::from_millis(elapsed)), index);
    }
}

#[test]
fn gif_restores_previous_canvas_and_preserves_pixels_under_transparency() {
    let bytes = gif_bytes(&[
        frame(0, &[1, 2], 10, DisposalMethod::Keep),
        frame(0, &[2, 0], 10, DisposalMethod::Previous),
        frame(0, &[0], 10, DisposalMethod::Keep),
    ]);
    let decoded = decode_gif(&bytes, LIMITS).unwrap();
    let frames = decoded.frames();
    assert_eq!(frames[1].image.as_raw(), &[0, 255, 0, 255, 0, 255, 0, 255]);
    assert_eq!(frames[2].image, frames[0].image);
}

#[test]
fn gif_rejects_invalid_files_short_delays_and_exceeded_limits() {
    assert!(matches!(
        decode_gif(b"not a GIF", LIMITS),
        Err(AssetError::InvalidGif)
    ));
    let mut truncated = background_gif();
    truncated.pop();
    assert!(matches!(
        decode_gif(&truncated, LIMITS),
        Err(AssetError::InvalidGif)
    ));
    for delay in [0, 1, 9] {
        let bytes = gif_bytes(&[frame(0, &[1], delay, DisposalMethod::Keep)]);
        assert!(matches!(
            decode_gif(&bytes, LIMITS),
            Err(AssetError::GifDelayTooShort { delay_ms }) if delay_ms == u32::from(delay) * 10
        ));
    }
    let bytes = background_gif();
    assert!(matches!(
        decode_gif(
            &bytes,
            GifLimits {
                max_frames: 1,
                ..LIMITS
            }
        ),
        Err(AssetError::GifFrameLimit { limit: 1 })
    ));
    assert!(matches!(
        decode_gif(
            &bytes,
            GifLimits {
                max_decoded_bytes: 15,
                ..LIMITS
            }
        ),
        Err(AssetError::GifDecodedBytesLimit { limit: 15 })
    ));
    assert!(
        decode_gif(
            &bytes,
            GifLimits {
                max_frames: 2,
                max_decoded_bytes: 16
            }
        )
        .is_ok()
    );
}

/// A moving dot on a dark field, like a small animated GIF someone would pick for a Tile.
fn moving_dot(side: u16, frames: u16) -> Vec<u8> {
    let palette: Vec<u8> = (0..=255u8)
        .flat_map(|i| [i, i.wrapping_mul(7), 255 - i])
        .collect();
    let mut bytes = Vec::new();
    {
        let mut encoder = Encoder::new(&mut bytes, side, side, &palette).unwrap();
        encoder.set_repeat(Repeat::Infinite).unwrap();
        for n in 0..frames {
            let (cx, cy) = (
                i32::from(side / 4 + n * side / 2 / frames),
                i32::from(side / 2),
            );
            let buffer = (0..i32::from(side) * i32::from(side))
                .map(|i| {
                    let (x, y) = (i % i32::from(side), i / i32::from(side));
                    let d = (x - cx).pow(2) + (y - cy).pow(2);
                    if d < i32::from(side * side / 36) {
                        200 + (n % 50) as u8
                    } else {
                        ((x + y) % 40) as u8
                    }
                })
                .collect::<Vec<_>>();
            encoder
                .write_frame(&Frame {
                    width: side,
                    height: side,
                    delay: 12,
                    buffer: Cow::Owned(buffer),
                    ..Frame::default()
                })
                .unwrap();
        }
    }
    bytes
}

#[test]
fn the_deck_plays_every_gif_the_editor_prepares() {
    use td_host::gif_normalize::{AnimLimits, Fit, Target, normalize_gif};
    // The Virtual Device's GIF limits (td-virtual `assets`), and Tile sizes from its screens.
    let limits = AnimLimits {
        image: (4096, 4096),
        min_delay_ms: 100,
        max_frames: 300,
        max_frame_pixels_total: 8 << 20,
        max_bytes: 1 << 20,
    };
    let deck = GifLimits {
        max_frames: 300,
        max_decoded_bytes: (8 << 20) * 4,
    };
    for (side, frames) in [(64, 8), (96, 12), (120, 10)] {
        for (width, height) in [(380, 300), (430, 256), (200, 200)] {
            for fit in [Fit::Contain, Fit::Cover] {
                let prepared = normalize_gif(
                    &moving_dot(side, frames),
                    Target { width, height, fit },
                    &limits,
                )
                .unwrap();
                let decoded = decode_gif(&prepared.bytes, deck).unwrap_or_else(|error| {
                    panic!(
                        "{side} px, {frames} frames fitted to {width} x {height} ({fit:?}): {error}"
                    )
                });
                assert_eq!(decoded.frames().len(), prepared.frames);
                assert_same_frames(&decode_stored_gif(&prepared.bytes, deck).unwrap(), &decoded);
            }
        }
    }
}

fn assert_same_frames(actual: &GifFrames, expected: &GifFrames) {
    assert_eq!(actual.frames().len(), expected.frames().len());
    for (actual, expected) in actual.frames().iter().zip(expected.frames()) {
        assert_eq!(actual.image, expected.image);
        assert_eq!(actual.delay, expected.delay);
    }
}

/// Two frames over the whole canvas that keep the previous one, on a loop: a GIF the
/// normalizer could have written.
fn stored_gif(delay: u16) -> Vec<u8> {
    gif_bytes(&[
        frame(0, &[1, 2], delay, DisposalMethod::Keep),
        frame(0, &[0, 1], delay, DisposalMethod::Keep),
    ])
}

#[test]
fn a_stored_gif_decodes_as_the_deck_decodes_it() {
    let bytes = stored_gif(10);
    let stored = decode_stored_gif(&bytes, LIMITS).unwrap();
    assert_same_frames(&stored, &decode_gif(&bytes, LIMITS).unwrap());
    assert_eq!(
        stored.frames()[1].image.as_raw(),
        &[255, 0, 0, 255, 255, 0, 0, 255],
        "the transparent index keeps the frame before"
    );
}

#[test]
fn a_stored_gif_decode_refuses_what_the_asset_store_refuses() {
    // Frames smaller than the canvas, which the plain decode composites.
    let bytes = background_gif();
    assert!(decode_gif(&bytes, LIMITS).is_ok());
    assert!(td_host::gif_normalize::inspect_normalized(&bytes).is_err());
    assert_eq!(
        decode_stored_gif(&bytes, LIMITS).unwrap_err(),
        AssetError::InvalidGif
    );
    // A GIF that plays once.
    let mut once = Vec::new();
    {
        let mut encoder = Encoder::new(&mut once, 2, 1, &[0, 0, 0, 255, 0, 0]).unwrap();
        encoder
            .write_frame(&frame(0, &[1, 1], 10, DisposalMethod::Keep))
            .unwrap();
    }
    assert!(decode_gif(&once, LIMITS).is_ok());
    assert_eq!(
        decode_stored_gif(&once, LIMITS).unwrap_err(),
        AssetError::InvalidGif
    );
}

#[test]
fn a_stored_gif_decode_keeps_the_deck_limits() {
    assert_eq!(
        decode_stored_gif(&stored_gif(9), LIMITS).unwrap_err(),
        AssetError::GifDelayTooShort { delay_ms: 90 }
    );
    let one = GifLimits {
        max_frames: 1,
        ..LIMITS
    };
    assert_eq!(
        decode_stored_gif(&stored_gif(10), one).unwrap_err(),
        AssetError::GifFrameLimit { limit: 1 }
    );
    let bytes = GifLimits {
        max_decoded_bytes: 15,
        ..LIMITS
    };
    assert_eq!(
        decode_stored_gif(&stored_gif(10), bytes).unwrap_err(),
        AssetError::GifDecodedBytesLimit { limit: 15 }
    );
}
