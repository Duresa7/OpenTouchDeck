use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    fmt,
    ops::Range,
};

use gif::{ColorOutput, DecodeOptions, DisposalMethod, Encoder, Frame, Repeat};
use image::{
    Rgba, RgbaImage,
    imageops::{self, FilterType},
};

use crate::icon_pack;

const SOURCE_BYTES: usize = 16 << 20;
const SOURCE_SIDE: usize = 4096;
/// Bomb guard on the input: frames beyond this are refused, not dropped.
const SOURCE_FRAMES: usize = 2000;
/// Frames a normalized (stored) GIF may hold; store admission, not the source.
const STORED_FRAMES: usize = 300;
/// Bound on the decoded canvases kept while normalizing: the working canvas and the canvas
/// saved for disposal 3. The scratch buffer for one decoded source frame comes on top (at
/// most one more canvas), and fitted output frames are bounded by the Device budget and by
/// `SOURCE_RGBA / 4` pixels in total. A retry may briefly hold one resized frame alongside them.
const SOURCE_RGBA: usize = 64 << 20;
const MAX_DELAY_CS: u32 = u16::MAX as u32;
/// Byte-budget retries that resize the previous fit before fitting from the source again.
/// Each Lanczos pass adds blur and a darker fringe at transparent edges, so a long chain
/// towards the 32 px floor would look worse than one resize from the source.
const MAX_CHAINED_SHRINKS: u8 = 2;
const MIN_SIDE: u16 = 32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Contain,
    Cover,
}

#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub width: u16,
    pub height: u16,
    pub fit: Fit,
}

#[derive(Clone, Debug)]
pub struct AnimLimits {
    pub image: (u16, u16),
    pub min_delay_ms: u32,
    pub max_frames: usize,
    pub max_frame_pixels_total: usize,
    pub max_bytes: usize,
}

#[derive(Debug)]
pub struct NormalizedGif {
    pub bytes: Vec<u8>,
    pub width: u16,
    pub height: u16,
    pub frames: usize,
    pub delays_ms: Vec<u32>,
    pub fps_shown: f64,
    /// Most decoded RGBA bytes held at once: the source canvases plus the fitted
    /// output frames. It scales with the output, not with the source frame count.
    pub peak_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceLimit {
    Bytes,
    Width,
    Height,
    Frames,
    DecodedRgba,
}

#[derive(Debug, PartialEq, Eq)]
pub enum GifError {
    NotGif,
    Corrupt,
    SourceTooLarge {
        kind: SourceLimit,
        limit: usize,
        actual: usize,
    },
    TooLong {
        max_frames: usize,
        needed: usize,
    },
    TooLarge {
        max_bytes: usize,
        smallest: usize,
    },
    PixelLimit {
        limit: usize,
        smallest: usize,
    },
    TooShort {
        min_delay_ms: u32,
        duration_ms: u32,
    },
    InvalidLimits,
    TimedOut,
    Cancelled,
}

impl fmt::Display for GifError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotGif => "not a GIF",
            Self::Corrupt => "corrupt GIF",
            Self::SourceTooLarge { .. } => "GIF source over a limit",
            Self::TooLong { .. } => "too many frames",
            Self::TooLarge { .. } => "too many bytes",
            Self::PixelLimit { .. } => "too many pixels",
            Self::TooShort { .. } => "loop too short",
            Self::InvalidLimits => "invalid limits",
            Self::TimedOut => "timed out",
            Self::Cancelled => "cancelled",
        })
    }
}
impl std::error::Error for GifError {}

/// What a cheap first pass learns about the source without decoding pixels.
struct Scan {
    width: u32,
    height: u32,
    delays_cs: Vec<u32>,
    /// Some frame uses disposal 3, so a second canvas is kept.
    restores: bool,
}

/// Fits a GIF to a Tile and Device budget without truncating its loop.
/// It streams: each source frame is composited onto one canvas and only the frames
/// it keeps are fitted to the output size, so memory scales with the output.
/// Frames shorter than the minimum delay merge with the frames after them; if the
/// loop still has more frames than the Device allows, evenly spaced spans are kept
/// and each lasts until the next kept one, so the loop length is unchanged. A merged
/// or kept span shows the source frame that is on screen longest in it, the first on a tie.
/// Source delays below 20 ms become 100 ms, matching browser playback.
/// Contain centres on a transparent canvas; cover crops the centre. Alpha is
/// thresholded at 128 for GIF's binary transparency. Background disposal clears
/// to transparent, as in browser image playback. Output frames keep the previous
/// frame (disposal 1), so only pixels clear in every frame stay transparent; a
/// pixel clear in some frames is drawn with the background colour there. A multi-frame loop shorter
/// than the minimum delay is refused rather than lengthened; a single frame just
/// gets the minimum delay. The canvas shrinks by 7/8 steps while its longer side
/// stays at least 32 px. When the fitted frames can shrink without changing the crop or
/// padding, the byte-budget retry replaces them one at a time. All returned delays are exact
/// 10 ms units.
pub fn normalize_gif(
    bytes: &[u8],
    target: Target,
    limits: &AnimLimits,
) -> Result<NormalizedGif, GifError> {
    normalize_gif_with_background(bytes, target, limits, [0, 0, 0])
}

pub fn normalize_gif_with_background(
    bytes: &[u8],
    target: Target,
    limits: &AnimLimits,
    background: [u8; 3],
) -> Result<NormalizedGif, GifError> {
    normalize_gif_until(bytes, target, limits, background, &|| false)
}

/// [`normalize_gif_with_background`] that stops with [`GifError::Cancelled`] once `cancelled`
/// returns true. It is asked between source frames, fitted frames, encoded frames and size
/// attempts, the same points as the 30-second deadline.
pub fn normalize_gif_until(
    bytes: &[u8],
    target: Target,
    limits: &AnimLimits,
    background: [u8; 3],
    cancelled: &dyn Fn() -> bool,
) -> Result<NormalizedGif, GifError> {
    let stop = Stop {
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(30),
        cancelled,
    };
    if target.width == 0
        || target.height == 0
        || limits.image.0 == 0
        || limits.image.1 == 0
        || limits.min_delay_ms == 0
        || limits.min_delay_ms > MAX_DELAY_CS * 10
    {
        return Err(GifError::InvalidLimits);
    }
    let source = scan(bytes, &stop)?;
    let timeline = resample(&source.delays_cs, limits)?;
    let mut width = target.width.min(limits.image.0).min(SOURCE_SIDE as u16);
    let mut height = target.height.min(limits.image.1).min(SOURCE_SIDE as u16);
    let mut smallest = usize::MAX;
    let mut peak_bytes = 0;
    let mut fitted = Vec::<RgbaImage>::new();
    let mut chained = 0;
    loop {
        stop.check()?;
        let pixels = usize::from(width) * usize::from(height) * timeline.len();
        if pixels <= limits.max_frame_pixels_total && pixels <= SOURCE_RGBA / 4 {
            let (w, h) = (u32::from(width), u32::from(height));
            let can_shrink = chained < MAX_CHAINED_SHRINKS
                && fitted.first().is_some_and(|image| {
                    let (old_w, old_h) = image.dimensions();
                    // A changed aspect ratio needs a fresh crop. Contain with padding
                    // also needs a fresh fit to keep the transparent borders sharp.
                    // Reuse only downscaled fits so the retry reads fewer pixels.
                    old_w * h == old_h * w
                        && (target.fit == Fit::Cover || source.width * h == source.height * w)
                        && old_w <= source.width
                        && old_h <= source.height
                });
            if can_shrink {
                shrink_fitted(&mut fitted, w, h, &stop, &mut peak_bytes)?;
                chained += 1;
            } else {
                chained = 0;
                fitted.clear();
                let size = (width, height, target.fit);
                fitted = render(bytes, &source, &timeline, size, &stop, &mut peak_bytes)?;
            }
            let bytes = encode(&fitted, &timeline, width, height, background, &stop)?;
            stop.check()?;
            smallest = smallest.min(bytes.len());
            if bytes.len() <= limits.max_bytes {
                let delays_ms: Vec<_> = timeline.iter().map(|&(_, cs)| cs * 10).collect();
                let duration: u32 = delays_ms.iter().sum();
                return Ok(NormalizedGif {
                    bytes,
                    width,
                    height,
                    frames: timeline.len(),
                    fps_shown: timeline.len() as f64 * 1000.0 / f64::from(duration),
                    delays_ms,
                    peak_bytes,
                });
            }
        }
        let (next_w, next_h) = (
            (u32::from(width) * 7 / 8).max(1) as u16,
            (u32::from(height) * 7 / 8).max(1) as u16,
        );
        if next_w.max(next_h) < MIN_SIDE {
            return if smallest == usize::MAX {
                Err(GifError::PixelLimit {
                    limit: limits.max_frame_pixels_total,
                    smallest: pixels,
                })
            } else {
                Err(GifError::TooLarge {
                    max_bytes: limits.max_bytes,
                    smallest,
                })
            };
        }
        (width, height) = (next_w, next_h);
    }
}

fn bound(kind: SourceLimit, actual: usize, limit: usize) -> Result<(), GifError> {
    if actual > limit {
        Err(GifError::SourceTooLarge {
            kind,
            limit,
            actual,
        })
    } else {
        Ok(())
    }
}

fn header(bytes: &[u8], skip: bool) -> Result<gif::Decoder<&[u8]>, GifError> {
    bound(SourceLimit::Bytes, bytes.len(), SOURCE_BYTES)?;
    if !bytes.starts_with(b"GIF87a") && !bytes.starts_with(b"GIF89a") {
        return Err(GifError::NotGif);
    }
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.skip_frame_decoding(skip);
    options.read_info(bytes).map_err(|_| GifError::Corrupt)
}

/// First pass: checks every source limit and reads the delays, skipping LZW decoding,
/// so the frames to keep are known before any pixel is decoded.
fn scan(bytes: &[u8], stop: &Stop) -> Result<Scan, GifError> {
    let mut decoder = header(bytes, true)?;
    let (w, h) = (usize::from(decoder.width()), usize::from(decoder.height()));
    bound(SourceLimit::Width, w, SOURCE_SIDE)?;
    bound(SourceLimit::Height, h, SOURCE_SIDE)?;
    if w == 0 || h == 0 {
        return Err(GifError::Corrupt);
    }
    let canvas = w * h * 4;
    bound(SourceLimit::DecodedRgba, canvas, SOURCE_RGBA)?;
    let mut scan = Scan {
        width: u32::from(decoder.width()),
        height: u32::from(decoder.height()),
        delays_cs: Vec::new(),
        restores: false,
    };
    while let Some(info) = decoder.read_next_frame().map_err(|_| GifError::Corrupt)? {
        stop.check()?;
        bound(SourceLimit::Frames, scan.delays_cs.len() + 1, SOURCE_FRAMES)?;
        bound(SourceLimit::Width, usize::from(info.width), SOURCE_SIDE)?;
        bound(SourceLimit::Height, usize::from(info.height), SOURCE_SIDE)?;
        if info.dispose == DisposalMethod::Previous && !scan.restores {
            bound(SourceLimit::DecodedRgba, 2 * canvas, SOURCE_RGBA)?;
            scan.restores = true;
        }
        let (left, top) = (u32::from(info.left), u32::from(info.top));
        let (fw, fh) = (u32::from(info.width), u32::from(info.height));
        if fw == 0 || fh == 0 || left + fw > scan.width || top + fh > scan.height {
            return Err(GifError::Corrupt);
        }
        scan.delays_cs.push(if info.delay < 2 {
            10
        } else {
            u32::from(info.delay)
        });
    }
    if scan.delays_cs.is_empty() {
        return Err(GifError::Corrupt);
    }
    Ok(scan)
}

/// Second pass: composites every source frame onto one canvas, honouring disposal
/// and transparency, and fits the canvas to `size` right after each frame the
/// timeline keeps. `peak` records the most decoded bytes held at once.
fn render(
    bytes: &[u8],
    source: &Scan,
    timeline: &[(usize, u32)],
    (w, h, mode): (u16, u16, Fit),
    stop: &Stop,
    peak: &mut usize,
) -> Result<Vec<RgbaImage>, GifError> {
    let mut decoder = header(bytes, false)?;
    let mut canvas = RgbaImage::new(source.width, source.height);
    let canvas_bytes = canvas.as_raw().len();
    let mut saved = source
        .restores
        .then(|| RgbaImage::new(source.width, source.height));
    let canvases = canvas_bytes * if saved.is_some() { 2 } else { 1 };
    let frame_bytes = usize::from(w) * usize::from(h) * 4;
    let mut fitted: Vec<RgbaImage> = Vec::with_capacity(timeline.len());
    let mut kept = timeline.iter().map(|&(index, _)| index).peekable();
    let mut rgba = Vec::new();
    let mut index = 0;
    *peak = (*peak).max(canvases);
    while let Some(info) = decoder.next_frame_info().map_err(|_| GifError::Corrupt)? {
        stop.check()?;
        let (left, top, fw, dispose) = (
            u32::from(info.left),
            u32::from(info.top),
            u32::from(info.width),
            info.dispose,
        );
        let fh = u32::from(info.height);
        // The scan pass checked these on the same bytes; recheck so a mismatch can't panic.
        if index >= source.delays_cs.len()
            || fw == 0
            || left + fw > source.width
            || top + fh > source.height
        {
            return Err(GifError::Corrupt);
        }
        if dispose == DisposalMethod::Previous {
            saved
                .as_mut()
                .ok_or(GifError::Corrupt)?
                .copy_from_slice(&canvas);
        }
        rgba.resize(decoder.buffer_size(), 0);
        decoder
            .read_into_buffer(&mut rgba)
            .map_err(|_| GifError::Corrupt)?;
        for (y, row) in (top..).zip(rgba.chunks_exact(fw as usize * 4)) {
            for (x, p) in (left..).zip(row.as_chunks::<4>().0) {
                if p[3] != 0 {
                    canvas.put_pixel(x, y, Rgba(*p));
                }
            }
        }
        if kept.peek() == Some(&index) {
            stop.check()?;
            let image = fit(&canvas, w, h, mode);
            // A delay longer than one GIF frame can hold repeats its frame.
            kept.next();
            while kept.next_if_eq(&index).is_some() {
                fitted.push(image.clone());
            }
            fitted.push(image);
            *peak = (*peak).max(canvases + fitted.len() * frame_bytes);
        }
        match dispose {
            DisposalMethod::Background => {
                for y in top..top + fh {
                    for x in left..left + fw {
                        canvas.put_pixel(x, y, Rgba([0; 4]));
                    }
                }
            }
            DisposalMethod::Previous => {
                canvas.copy_from_slice(saved.as_ref().ok_or(GifError::Corrupt)?);
            }
            _ => {}
        }
        index += 1;
    }
    if index != source.delays_cs.len() || fitted.len() != timeline.len() {
        return Err(GifError::Corrupt);
    }
    Ok(fitted)
}

/// Replace the frames one at a time so a retry never holds two sets of frames.
fn shrink_fitted(
    fitted: &mut [RgbaImage],
    width: u32,
    height: u32,
    stop: &Stop,
    peak: &mut usize,
) -> Result<(), GifError> {
    let mut held_bytes: usize = fitted.iter().map(|frame| frame.as_raw().len()).sum();
    for frame in fitted {
        stop.check()?;
        let smaller = imageops::resize(frame, width, height, FilterType::Lanczos3);
        *peak = (*peak).max(held_bytes + smaller.as_raw().len());
        held_bytes += smaller.as_raw().len();
        held_bytes -= frame.as_raw().len();
        *frame = smaller;
    }
    Ok(())
}

/// Merges frames shorter than the minimum delay into the frames after them, then
/// keeps evenly spaced spans if the loop has more than the Device allows. Each
/// entry is a source frame index and how long it shows, in 10 ms units.
fn resample(delays_cs: &[u32], limits: &AnimLimits) -> Result<Vec<(usize, u32)>, GifError> {
    let min_cs = limits.min_delay_ms.div_ceil(10);
    let total: u32 = delays_cs.iter().sum();
    if delays_cs.len() == 1 {
        return within_frame_budget(vec![(0, total.max(min_cs))], limits);
    }
    if total < min_cs {
        return Err(GifError::TooShort {
            min_delay_ms: limits.min_delay_ms,
            duration_ms: total * 10,
        });
    }
    // Each group is the source frames it spans and how long they last together.
    let mut groups: Vec<(Range<usize>, u32)> = Vec::new();
    let (mut first, mut elapsed) = (0, 0);
    for (index, &delay) in delays_cs.iter().enumerate() {
        elapsed += delay;
        if elapsed >= min_cs {
            groups.push((first..index + 1, elapsed));
            first = index + 1;
            elapsed = 0;
        }
    }
    if elapsed != 0 {
        let last = groups.last_mut().ok_or(GifError::Corrupt)?;
        last.0.end = delays_cs.len();
        last.1 += elapsed;
    }
    let mut keep = groups.len().min(limits.max_frames).max(1);
    loop {
        let timeline = split_long_delays(&spread(delays_cs, &groups, keep), min_cs)?;
        if timeline.len() <= limits.max_frames || keep == 1 {
            return within_frame_budget(timeline, limits);
        }
        keep -= 1;
    }
}

/// Keeps `keep` evenly spaced groups; each kept group lasts until the next kept one and
/// shows the frame on screen longest from its start to there.
fn spread(delays_cs: &[u32], groups: &[(Range<usize>, u32)], keep: usize) -> Vec<(usize, u32)> {
    let keep = keep.min(groups.len());
    let starts: Vec<usize> = (0..keep).map(|j| j * groups.len() / keep).collect();
    starts
        .iter()
        .enumerate()
        .map(|(j, &start)| {
            let span = &groups[start..starts.get(j + 1).copied().unwrap_or(groups.len())];
            let frames = span.first().map_or(0, |g| g.0.start)..span.last().map_or(0, |g| g.0.end);
            (
                shown_longest(delays_cs, frames),
                span.iter().map(|g| g.1).sum(),
            )
        })
        .collect()
}

/// The frame of `frames` that is on screen longest, the first on a tie: what a viewer
/// mostly sees over that span. A short frame that only sets up the next one gives way to
/// it. The kept canvas has every earlier frame drawn and disposed on it, so it matches
/// the source at that moment whatever the disposals. Browsers raise only delays under
/// 20 ms, as `scan` does, then show every frame, so they too show this one longest.
fn shown_longest(delays_cs: &[u32], frames: Range<usize>) -> usize {
    let start = frames.start;
    delays_cs
        .get(frames)
        .and_then(|delays| {
            (start..)
                .zip(delays)
                .max_by_key(|&(index, &delay)| (delay, Reverse(index)))
        })
        .map_or(start, |(index, _)| index)
}

fn split_long_delays(groups: &[(usize, u32)], min_cs: u32) -> Result<Vec<(usize, u32)>, GifError> {
    let mut timeline = Vec::new();
    for &(index, duration) in groups {
        let parts = duration.div_ceil(MAX_DELAY_CS);
        // Even parts without `duration * part`, which overflows for a long group.
        let (base, extra) = (duration / parts, duration % parts);
        for part in 0..parts {
            let delay = base + u32::from(part < extra);
            if delay < min_cs {
                return Err(GifError::InvalidLimits);
            }
            timeline.push((index, delay));
        }
    }
    Ok(timeline)
}

fn within_frame_budget(
    timeline: Vec<(usize, u32)>,
    limits: &AnimLimits,
) -> Result<Vec<(usize, u32)>, GifError> {
    if timeline.len() > limits.max_frames {
        return Err(GifError::TooLong {
            max_frames: limits.max_frames,
            needed: timeline.len(),
        });
    }
    Ok(timeline)
}

fn fit(source: &RgbaImage, w: u16, h: u16, mode: Fit) -> RgbaImage {
    let (w, h) = (u32::from(w), u32::from(h));
    if mode == Fit::Contain {
        return icon_pack::fit_tile(source, w, h, 0, None, None);
    }
    let scale =
        (f64::from(w) / f64::from(source.width())).max(f64::from(h) / f64::from(source.height()));
    let crop_w = (f64::from(w) / scale).round().max(1.0) as u32;
    let crop_h = (f64::from(h) / scale).round().max(1.0) as u32;
    let cropped = imageops::crop_imm(
        source,
        (source.width() - crop_w) / 2,
        (source.height() - crop_h) / 2,
        crop_w,
        crop_h,
    )
    .to_image();
    imageops::resize(&cropped, w, h, FilterType::Lanczos3)
}

fn encode(
    images: &[RgbaImage],
    timeline: &[(usize, u32)],
    w: u16,
    h: u16,
    background: [u8; 3],
    stop: &Stop,
) -> Result<Vec<u8>, GifError> {
    let mut clear = vec![true; usize::from(w) * usize::from(h)];
    for image in images {
        for (clear, p) in clear.iter_mut().zip(image.pixels()) {
            *clear &= p[3] < 128;
        }
    }
    let transparent = clear.contains(&true);
    let opaque = || {
        images
            .iter()
            .flat_map(|i| shown(i, &clear, background))
            .flatten()
    };
    let mut unique = BTreeSet::new();
    let coarse = opaque().any(|rgb| {
        unique.insert(rgb);
        unique.len() > 4096
    });
    let key = |rgb: [u8; 3]| {
        if coarse {
            rgb.map(|c| (c & 0xf8) | 4)
        } else {
            rgb
        }
    };
    let mut colors = BTreeMap::<[u8; 3], usize>::new();
    for rgb in opaque() {
        *colors.entry(key(rgb)).or_default() += 1;
    }
    let mut boxes = vec![colors.into_iter().collect::<Vec<_>>()];
    while boxes.len() < 256 - usize::from(transparent) {
        let Some(index) = boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.len() > 1)
            .max_by_key(|(i, b)| {
                (
                    b.iter().map(|(_, n)| n).sum::<usize>(),
                    std::cmp::Reverse(*i),
                )
            })
            .map(|(i, _)| i)
        else {
            break;
        };
        let b = &mut boxes[index];
        // The pick above only takes boxes with more than one colour, so `b` is never empty
        // and the min, max and max_by_key over the three channels always have a value.
        let axis = (0..3)
            .max_by_key(|&a| {
                b.iter().map(|(c, _)| c[a]).max().unwrap()
                    - b.iter().map(|(c, _)| c[a]).min().unwrap()
            })
            .unwrap();
        b.sort_by_key(|(c, _)| (c[axis], *c));
        let half = b.iter().map(|(_, n)| n).sum::<usize>() / 2;
        let mut weight = 0;
        let split = b
            .iter()
            .position(|(_, n)| {
                weight += n;
                weight >= half
            })
            .unwrap_or(0)
            + 1;
        let other = b.split_off(split.min(b.len() - 1));
        boxes.push(other);
    }
    let mut palette = Vec::new();
    let mut indices = BTreeMap::new();
    if transparent {
        palette.extend_from_slice(&[0, 0, 0]);
    }
    for b in boxes.iter().filter(|b| !b.is_empty()) {
        let index = (palette.len() / 3) as u8;
        let weight: usize = b.iter().map(|(_, n)| n).sum();
        for axis in 0..3 {
            palette.push(
                (b.iter()
                    .map(|(c, n)| usize::from(c[axis]) * n)
                    .sum::<usize>()
                    / weight) as u8,
            );
        }
        for (color, _) in b {
            indices.insert(*color, index);
        }
    }
    if palette.is_empty() {
        palette.extend_from_slice(&[0, 0, 0]);
    }
    let mut bytes = Vec::new();
    {
        let mut encoder =
            Encoder::new(&mut bytes, w, h, &palette).map_err(|_| GifError::Corrupt)?;
        encoder
            .set_repeat(Repeat::Infinite)
            .map_err(|_| GifError::Corrupt)?;
        for (image, &(_, delay)) in images.iter().zip(timeline) {
            stop.check()?;
            let buffer: Vec<_> = shown(image, &clear, background)
                .map(|rgb| rgb.map_or(0, |rgb| indices[&key(rgb)]))
                .collect();
            encoder
                .write_frame(&Frame {
                    width: w,
                    height: h,
                    delay: u16::try_from(delay).map_err(|_| GifError::Corrupt)?,
                    dispose: DisposalMethod::Keep,
                    transparent: transparent.then_some(0),
                    buffer: Cow::Owned(buffer),
                    ..Frame::default()
                })
                .map_err(|_| GifError::Corrupt)?;
        }
    }
    Ok(bytes)
}

fn shown<'a>(
    image: &'a RgbaImage,
    clear: &'a [bool],
    background: [u8; 3],
) -> impl Iterator<Item = Option<[u8; 3]>> + 'a {
    image.pixels().zip(clear).map(move |(p, &clear)| match () {
        _ if clear => None,
        _ if p[3] < 128 => Some(background),
        _ => Some([p[0], p[1], p[2]]),
    })
}

struct Stop<'a> {
    deadline: std::time::Instant,
    cancelled: &'a dyn Fn() -> bool,
}
impl Stop<'_> {
    fn check(&self) -> Result<(), GifError> {
        if (self.cancelled)() {
            Err(GifError::Cancelled)
        } else if std::time::Instant::now() >= self.deadline {
            Err(GifError::TimedOut)
        } else {
            Ok(())
        }
    }
}

#[derive(Debug)]
pub struct GifInfo {
    pub width: u16,
    pub height: u16,
    pub frames: usize,
    pub min_delay_ms: u32,
}

/// Checks that `bytes` is a GIF the normalizer could have written: the Asset store's admission.
pub fn inspect_normalized(bytes: &[u8]) -> Result<GifInfo, GifError> {
    crate::deck_assets::count_gif_decode();
    let mut frames = NormalizedFrames::open(bytes)?;
    while frames.next()?.is_some() {}
    frames.finish()
}

/// One frame of a normalized GIF: global palette indices over the whole canvas.
pub(crate) struct IndexedFrame<'a> {
    pub(crate) delay_cs: u16,
    pub(crate) transparent: Option<u8>,
    pub(crate) indices: &'a [u8],
    /// The global palette, three bytes a colour.
    pub(crate) palette: &'a [u8],
}

/// Reads a normalized GIF a frame at a time and refuses it at the first frame
/// [`inspect_normalized`] would refuse, so a decode can check it in the same pass.
pub(crate) struct NormalizedFrames<'a> {
    decoder: gif::Decoder<&'a [u8]>,
    palette: Vec<u8>,
    info: GifInfo,
    transparent: Option<u8>,
    pixels: Vec<u8>,
}

impl<'a> NormalizedFrames<'a> {
    pub(crate) fn open(bytes: &'a [u8]) -> Result<Self, GifError> {
        bound(SourceLimit::Bytes, bytes.len(), 1 << 20)?;
        if !bytes.starts_with(b"GIF89a") {
            return Err(GifError::NotGif);
        }
        let decoder = DecodeOptions::new()
            .read_info(bytes)
            .map_err(|_| GifError::Corrupt)?;
        let (width, height) = (decoder.width(), decoder.height());
        bound(SourceLimit::Width, width.into(), SOURCE_SIDE)?;
        bound(SourceLimit::Height, height.into(), SOURCE_SIDE)?;
        let palette = decoder.global_palette().ok_or(GifError::Corrupt)?.to_vec();
        if width == 0 || height == 0 {
            return Err(GifError::Corrupt);
        }
        Ok(Self {
            decoder,
            palette,
            info: GifInfo {
                width,
                height,
                frames: 0,
                min_delay_ms: u32::MAX,
            },
            transparent: None,
            pixels: Vec::new(),
        })
    }

    pub(crate) fn info(&self) -> &GifInfo {
        &self.info
    }

    pub(crate) fn next(&mut self) -> Result<Option<IndexedFrame<'_>>, GifError> {
        let Some(frame) = self
            .decoder
            .next_frame_info()
            .map_err(|_| GifError::Corrupt)?
        else {
            return Ok(None);
        };
        let (width, height) = (self.info.width, self.info.height);
        let palette_colors = self.palette.len() / 3;
        self.info.frames += 1;
        bound(SourceLimit::Frames, self.info.frames, STORED_FRAMES)?;
        bound(
            SourceLimit::DecodedRgba,
            self.info.frames * usize::from(width) * usize::from(height) * 4,
            SOURCE_RGBA,
        )?;
        if frame.left != 0
            || frame.top != 0
            || frame.width != width
            || frame.height != height
            || frame.interlaced
            || frame.palette.is_some()
            || frame.delay == 0
            || !matches!(frame.dispose, DisposalMethod::Any | DisposalMethod::Keep)
        {
            return Err(GifError::Corrupt);
        }
        let (delay_cs, transparent) = (frame.delay, frame.transparent);
        if let Some(index) = transparent {
            if usize::from(index) >= palette_colors
                || self.transparent.is_some_and(|previous| previous != index)
            {
                return Err(GifError::Corrupt);
            }
            self.transparent = Some(index);
        }
        self.info.min_delay_ms = self.info.min_delay_ms.min(u32::from(delay_cs) * 10);
        self.pixels.resize(self.decoder.buffer_size(), 0);
        self.decoder
            .read_into_buffer(&mut self.pixels)
            .map_err(|_| GifError::Corrupt)?;
        if self
            .pixels
            .iter()
            .any(|index| usize::from(*index) >= palette_colors)
        {
            return Err(GifError::Corrupt);
        }
        Ok(Some(IndexedFrame {
            delay_cs,
            transparent,
            indices: &self.pixels,
            palette: &self.palette,
        }))
    }

    /// Call once [`Self::next`] returns `None`.
    pub(crate) fn finish(self) -> Result<GifInfo, GifError> {
        if self.info.frames == 0 || self.decoder.repeat() != Repeat::Infinite {
            return Err(GifError::Corrupt);
        }
        Ok(self.info)
    }
}
