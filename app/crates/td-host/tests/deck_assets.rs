use std::{borrow::Cow, time::Duration};

use gif::{DisposalMethod, Encoder, Frame, Repeat};
use image::Rgba;
use td_host::{
    deck_assets::{AssetError, GifLimits, GifPlayer, Rgba8Image, decode_gif, decode_tdi1},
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
