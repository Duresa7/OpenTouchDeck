//! Decodes Assets into renderer pixels without window or clock dependencies.

use std::{fmt, time::Duration};

use gif::{ColorOutput, DecodeOptions, DisposalMethod};
use image::Rgba;

use crate::{
    gif_normalize::NormalizedFrames,
    icon_pack::{self, COLOR_BYTES, HEADER_BYTES, SIDE},
};

pub type Rgba8Image = image::RgbaImage;

// ui_gif.c opens Assets through td_gif_open. td_gif.c rejects delays below
// TD_GIF_MIN_DELAY_CS (td_gif.h), including zero, instead of substituting a delay.
pub const GIF_MIN_DELAY_MS: u32 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetError {
    InvalidTdi1,
    InvalidGif,
    GifDelayTooShort { delay_ms: u32 },
    GifFrameLimit { limit: usize },
    GifDecodedBytesLimit { limit: usize },
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTdi1 => f.write_str("invalid TDI1 icon"),
            Self::InvalidGif => f.write_str("invalid GIF"),
            Self::GifDelayTooShort { delay_ms } => {
                write!(
                    f,
                    "GIF frame delay {delay_ms} ms is below {GIF_MIN_DELAY_MS} ms"
                )
            }
            Self::GifFrameLimit { limit } => write!(f, "GIF exceeds {limit} frames"),
            Self::GifDecodedBytesLimit { limit } => {
                write!(f, "GIF exceeds {limit} decoded RGBA bytes")
            }
        }
    }
}

impl std::error::Error for AssetError {}

/// Expands the RGB565 and A8 planes of a TDI1 icon into straight RGBA8.
pub fn decode_tdi1(bytes: &[u8]) -> Result<Rgba8Image, AssetError> {
    if !icon_pack::is_icon(bytes) {
        return Err(AssetError::InvalidTdi1);
    }
    let (color, alpha) = bytes[HEADER_BYTES..].split_at(COLOR_BYTES);
    let mut image = Rgba8Image::new(SIDE, SIDE);
    for ((pixel, &alpha), &color) in image.pixels_mut().zip(alpha).zip(color.as_chunks::<2>().0) {
        let rgb = u16::from_le_bytes(color);
        let r = (rgb >> 11) as u8;
        let g = ((rgb >> 5) & 63) as u8;
        let b = (rgb & 31) as u8;
        *pixel = Rgba([
            (r << 3) | (r >> 2),
            (g << 2) | (g >> 4),
            (b << 3) | (b >> 2),
            alpha,
        ]);
    }
    Ok(image)
}

#[derive(Debug, Clone, Copy)]
pub struct GifLimits {
    pub max_frames: usize,
    /// Sum of the RGBA bytes of all full-canvas frames, including transparent pixels.
    pub max_decoded_bytes: usize,
}

#[derive(Debug)]
pub struct GifFrame {
    pub image: Rgba8Image,
    pub delay: Duration,
}

/// A nonempty sequence of composited frames, each with the GIF's logical screen dimensions.
#[derive(Debug)]
pub struct GifFrames(Vec<GifFrame>);

impl GifFrames {
    pub fn frames(&self) -> &[GifFrame] {
        &self.0
    }
}

/// Composites GIF frames over a transparent canvas, as GIF normalization does for Tiles.
/// The bounds are checked before allocating pixel buffers for each frame.
/// This decoder accepts more GIFs than the Firmware does; Assets are validated when stored by
/// `td_link::asset_store::AssetStore` through `inspect_normalized`, so callers must not treat
/// `decode_gif` as the validity gate; [`decode_stored_gif`] is one.
pub fn decode_gif(bytes: &[u8], limits: GifLimits) -> Result<GifFrames, AssetError> {
    count_gif_decode();
    let invalid = |_| AssetError::InvalidGif;
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.check_frame_consistency(true);
    // No `check_lzw_end_code`: gif 0.14 reports a missing end code whenever a frame's pixels
    // fill the output buffer before the decoder has read the end code, which refused most
    // GIFs the editor prepares. The Asset store validates each GIF when it is stored.
    let mut decoder = options.read_info(bytes).map_err(invalid)?;
    let (width, height) = (decoder.width(), decoder.height());
    if width == 0 || height == 0 {
        return Err(AssetError::InvalidGif);
    }
    let byte_limit = AssetError::GifDecodedBytesLimit {
        limit: limits.max_decoded_bytes,
    };
    let frame_bytes = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(byte_limit)?;
    let mut frames = Vec::new();
    let mut canvas = None;
    let mut rgba = Vec::new();
    while let Some(frame) = decoder.next_frame_info().map_err(invalid)? {
        if frames.len() >= limits.max_frames {
            return Err(AssetError::GifFrameLimit {
                limit: limits.max_frames,
            });
        }
        if frames.len() >= limits.max_decoded_bytes / frame_bytes {
            return Err(byte_limit);
        }
        if frame.width == 0 || frame.height == 0 {
            return Err(AssetError::InvalidGif);
        }
        let delay_ms = u32::from(frame.delay) * 10;
        if delay_ms < GIF_MIN_DELAY_MS {
            return Err(AssetError::GifDelayTooShort { delay_ms });
        }
        let (left, top, fw, fh) = (frame.left, frame.top, frame.width, frame.height);
        let (left, top, fw, fh) = (
            u32::from(left),
            u32::from(top),
            u32::from(fw),
            u32::from(fh),
        );
        let disposal = frame.dispose;
        rgba.resize(decoder.buffer_size(), 0);
        decoder.read_into_buffer(&mut rgba).map_err(invalid)?;

        let canvas = canvas.get_or_insert_with(|| Rgba8Image::new(width.into(), height.into()));
        let previous = (disposal == DisposalMethod::Previous).then(|| canvas.clone());
        for (y, row) in (top..top + fh).zip(rgba.chunks_exact(fw as usize * 4)) {
            for (x, &pixel) in (left..left + fw).zip(row.as_chunks::<4>().0) {
                if pixel[3] != 0 {
                    canvas.put_pixel(x, y, Rgba(pixel));
                }
            }
        }
        frames.push(GifFrame {
            image: canvas.clone(),
            delay: Duration::from_millis(delay_ms.into()),
        });
        if let Some(previous) = previous {
            *canvas = previous;
        } else if disposal == DisposalMethod::Background {
            for y in top..top + fh {
                for x in left..left + fw {
                    canvas.put_pixel(x, y, Rgba([0; 4]));
                }
            }
        }
    }
    if frames.is_empty() {
        return Err(AssetError::InvalidGif);
    }
    Ok(GifFrames(frames))
}

/// Decodes a stored GIF Asset in the same pass that checks it: it refuses what
/// [`crate::gif_normalize::inspect_normalized`] refuses, as the Asset store does, then what
/// [`decode_gif`] refuses under `limits`, and gives the same frames as [`decode_gif`].
pub fn decode_stored_gif(bytes: &[u8], limits: GifLimits) -> Result<GifFrames, AssetError> {
    count_gif_decode();
    let invalid = |_| AssetError::InvalidGif;
    let mut reader = NormalizedFrames::open(bytes).map_err(invalid)?;
    let (width, height) = (reader.info().width, reader.info().height);
    let byte_limit = AssetError::GifDecodedBytesLimit {
        limit: limits.max_decoded_bytes,
    };
    let frame_bytes = usize::from(width)
        .checked_mul(usize::from(height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or(byte_limit)?;
    // Made once a frame is known to fit the limits, so an oversized GIF allocates nothing.
    let mut canvas = None;
    let mut frames = Vec::new();
    while let Some(frame) = reader.next().map_err(invalid)? {
        if frames.len() >= limits.max_frames {
            return Err(AssetError::GifFrameLimit {
                limit: limits.max_frames,
            });
        }
        if frames.len() >= limits.max_decoded_bytes / frame_bytes {
            return Err(byte_limit);
        }
        let canvas = canvas.get_or_insert_with(|| Rgba8Image::new(width.into(), height.into()));
        let delay_ms = u32::from(frame.delay_cs) * 10;
        if delay_ms < GIF_MIN_DELAY_MS {
            return Err(AssetError::GifDelayTooShort { delay_ms });
        }
        // Every frame covers the canvas and keeps the previous one (disposal 1), so a
        // transparent index leaves what was drawn before.
        for (pixel, &index) in canvas.pixels_mut().zip(frame.indices) {
            let color = usize::from(index) * 3;
            if frame.transparent != Some(index)
                && let Some(&[r, g, b]) = frame.palette.get(color..color + 3)
            {
                *pixel = Rgba([r, g, b, 255]);
            }
        }
        frames.push(GifFrame {
            image: canvas.clone(),
            delay: Duration::from_millis(delay_ms.into()),
        });
    }
    reader.finish().map_err(invalid)?;
    Ok(GifFrames(frames))
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    /// Full GIF decodes on this thread, for tests that check a GIF isn't decoded twice.
    pub(crate) static GIF_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts a full decode of a GIF's frames when the `testing` feature is on.
pub(crate) fn count_gif_decode() {
    #[cfg(any(test, feature = "testing"))]
    GIF_DECODES.with(|count| count.set(count.get() + 1));
}

/// Playback timing for a decoded GIF. The caller supplies elapsed time from its playback epoch.
#[derive(Debug)]
pub struct GifPlayer {
    frame_ends_ms: Vec<u128>,
    cycle_ms: u128,
}

impl GifPlayer {
    pub fn new(frames: &GifFrames) -> Self {
        let mut cycle_ms = 0;
        let frame_ends_ms = frames
            .frames()
            .iter()
            .map(|frame| {
                cycle_ms += frame.delay.as_millis();
                cycle_ms
            })
            .collect();
        Self {
            frame_ends_ms,
            cycle_ms,
        }
    }

    /// Selects a frame by elapsed time modulo the cycle, as Firmware's ui_gif_player_tick does.
    /// Frame zero is the poster. Pass elapsed time from a fresh epoch when restarting playback.
    pub fn frame_index(&self, elapsed: Duration) -> usize {
        self.frame_with_remaining(elapsed).0
    }

    /// Returns the current frame and the wait until the next frame boundary.
    pub fn frame_with_remaining(&self, elapsed: Duration) -> (usize, Duration) {
        let within_cycle = elapsed.as_millis() % self.cycle_ms;
        let index = self
            .frame_ends_ms
            .partition_point(|&end| end <= within_cycle);
        let remaining = self.frame_ends_ms[index] - within_cycle;
        (index, Duration::from_millis(remaining as u64))
    }
}
