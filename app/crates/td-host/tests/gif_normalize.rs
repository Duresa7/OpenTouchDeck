use std::borrow::Cow;
use td_host::gif_normalize::{
    AnimLimits, Fit, GifError, SourceLimit, Target, normalize_gif, normalize_gif_with_background,
};

fn limits() -> AnimLimits {
    AnimLimits {
        image: (128, 128),
        min_delay_ms: 100,
        max_frames: 60,
        max_frame_pixels_total: 983040,
        max_bytes: 262144,
    }
}

fn target() -> Target {
    Target {
        width: 4,
        height: 4,
        fit: Fit::Contain,
    }
}

fn source(width: u16, height: u16, frames: &[gif::Frame<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(
            &mut bytes,
            width,
            height,
            &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
        )
        .unwrap();
        for frame in frames {
            encoder.write_frame(frame).unwrap();
        }
    }
    bytes
}

fn frame(width: u16, height: u16, color: u8, delay: u16) -> gif::Frame<'static> {
    gif::Frame {
        width,
        height,
        delay,
        dispose: gif::DisposalMethod::Keep,
        buffer: Cow::Owned(vec![color; usize::from(width) * usize::from(height)]),
        ..Default::default()
    }
}

#[test]
fn normalizes_time_and_wire_contract() {
    let input = source(
        4,
        4,
        &(0..40)
            .map(|i| frame(4, 4, 1 + i % 3, 3))
            .collect::<Vec<_>>(),
    );
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 1200);
    assert!(output.delays_ms.iter().all(|d| *d >= 100));
    assert_eq!(&output.bytes[..6], b"GIF89a");
    let mut decoder = gif::DecodeOptions::new()
        .read_info(output.bytes.as_slice())
        .unwrap();
    assert!(decoder.global_palette().is_some());
    let mut count = 0;
    while let Some(f) = decoder.read_next_frame().unwrap() {
        assert_eq!((f.left, f.top, f.width, f.height), (0, 0, 4, 4));
        assert_eq!(f.dispose, gif::DisposalMethod::Keep);
        assert!(!f.interlaced);
        assert!(f.palette.is_none());
        count += 1;
    }
    assert_eq!(count, output.frames);
    assert_eq!(decoder.repeat(), gif::Repeat::Infinite);
}

#[test]
fn preserves_long_pauses_and_merges_a_short_tail() {
    let input = source(
        4,
        4,
        &[frame(4, 4, 1, 10), frame(4, 4, 2, 90), frame(4, 4, 3, 3)],
    );
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [100, 930]);
}

fn pixels(bytes: &[u8]) -> Vec<image::RgbaImage> {
    let mut options = gif::DecodeOptions::new();
    options.set_color_output(gif::ColorOutput::RGBA);
    let mut decoder = options.read_info(bytes).unwrap();
    let mut images = Vec::new();
    while let Some(f) = decoder.read_next_frame().unwrap() {
        images.push(
            image::RgbaImage::from_raw(f.width.into(), f.height.into(), f.buffer.to_vec()).unwrap(),
        );
    }
    images
}

fn played(bytes: &[u8]) -> Vec<image::RgbaImage> {
    play(pixels(bytes))
}

fn play(frames: Vec<image::RgbaImage>) -> Vec<image::RgbaImage> {
    let mut screen = image::RgbaImage::new(frames[0].width(), frames[0].height());
    frames
        .iter()
        .map(|frame| {
            for (x, y, p) in frame.enumerate_pixels() {
                if p[3] != 0 {
                    screen.put_pixel(x, y, *p);
                }
            }
            screen.clone()
        })
        .collect()
}

#[test]
fn composes_disposal_transparency_local_palettes_and_offsets() {
    for disposal in [
        gif::DisposalMethod::Any,
        gif::DisposalMethod::Keep,
        gif::DisposalMethod::Background,
        gif::DisposalMethod::Previous,
    ] {
        let mut patch = frame(2, 2, 1, 10);
        patch.left = 1;
        patch.top = 1;
        patch.dispose = disposal;
        patch.palette = Some(vec![0, 0, 0, 0, 255, 0]);
        patch.transparent = Some(0);
        patch.buffer = Cow::Owned(vec![1, 0, 0, 1]);
        let mut last = frame(1, 1, 3, 10);
        last.left = 3;
        let input = source(4, 4, &[frame(4, 4, 1, 10), patch, last]);
        let result = normalize_gif(&input, target(), &limits()).unwrap();
        let images = played(&result.bytes);
        assert_eq!(images[1].get_pixel(1, 1).0, [0, 255, 0, 255]);
        assert_eq!(images[1].get_pixel(2, 1).0, [255, 0, 0, 255]);
        let expected = match disposal {
            gif::DisposalMethod::Background => [0, 0, 0, 255],
            gif::DisposalMethod::Previous => [255, 0, 0, 255],
            _ => [0, 255, 0, 255],
        };
        assert_eq!(images[2].get_pixel(1, 1).0, expected);
        assert_eq!(images[2].get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(images[2].get_pixel(3, 0).0, [0, 0, 255, 255]);
    }
}

#[test]
fn deinterlaces_four_pass_rows() {
    let mut f = frame(4, 8, 0, 10);
    f.interlaced = true;
    f.buffer = Cow::Owned(
        [1, 2, 3, 1, 2, 3, 1, 2]
            .into_iter()
            .flat_map(|i| [i; 4])
            .collect(),
    );
    let input = source(4, 8, &[f]);
    let output = normalize_gif(
        &input,
        Target {
            width: 4,
            height: 8,
            fit: Fit::Contain,
        },
        &limits(),
    )
    .unwrap();
    let image = &pixels(&output.bytes)[0];
    for (y, color) in [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [0, 0, 255, 255],
        [0, 255, 0, 255],
        [255, 0, 0, 255],
        [255, 0, 0, 255],
        [0, 255, 0, 255],
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(&image.get_pixel(0, y as u32).0, color);
    }
}

#[test]
fn fitting_matches_static_contain_and_centered_cover() {
    let input = source(8, 4, &[frame(8, 4, 1, 10)]);
    let mut t = Target {
        width: 64,
        height: 64,
        fit: Fit::Contain,
    };
    let output = normalize_gif(&input, t, &limits()).unwrap();
    let expected = td_host::icon_pack::fit(&image::RgbaImage::from_pixel(
        8,
        4,
        image::Rgba([255, 0, 0, 255]),
    ));
    assert_eq!(pixels(&output.bytes)[0], expected);
    t.fit = Fit::Cover;
    let output = normalize_gif(&input, t, &limits()).unwrap();
    assert!(
        pixels(&output.bytes)[0]
            .pixels()
            .all(|p| p.0 == [255, 0, 0, 255])
    );
    let mut striped = frame(8, 4, 1, 10);
    for y in 0..4 {
        for x in 2..6 {
            striped.buffer.to_mut()[y * 8 + x] = 2;
        }
    }
    let output = normalize_gif(
        &source(8, 4, &[striped]),
        Target {
            width: 4,
            height: 4,
            fit: Fit::Cover,
        },
        &limits(),
    )
    .unwrap();
    assert!(
        pixels(&output.bytes)[0]
            .pixels()
            .all(|p| p.0 == [0, 255, 0, 255])
    );
}

#[test]
fn zero_and_tiny_delays_follow_browser_timing_without_rounding_drift() {
    let input = source(
        4,
        4,
        &[frame(4, 4, 1, 0), frame(4, 4, 2, 1), frame(4, 4, 3, 2)],
    );
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [100, 120]);
    let mut caps = limits();
    caps.min_delay_ms = 101;
    let output = normalize_gif(&input, target(), &caps).unwrap();
    assert_eq!(output.delays_ms, [220]);
    let still = normalize_gif(&source(4, 4, &[frame(4, 4, 1, 2)]), target(), &caps).unwrap();
    assert_eq!(still.delays_ms, [110]);
    assert!(matches!(
        normalize_gif(
            &source(4, 4, &[frame(4, 4, 1, 2), frame(4, 4, 2, 2)]),
            target(),
            &caps
        ),
        Err(GifError::TooShort {
            duration_ms: 40,
            ..
        })
    ));
}

#[test]
fn a_loop_longer_than_the_frame_budget_drops_frames_instead_of_truncating() {
    let input = source(4, 4, &vec![frame(4, 4, 1, 10); 61]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.frames, 60);
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 6100);
    assert!(output.delays_ms.iter().all(|d| *d >= 100));
}

/// One frame per source index, each a distinct colour, so the output shows which
/// source frames were kept.
fn numbered(count: u16, delay: u16) -> Vec<u8> {
    numbered_delays(&vec![delay; usize::from(count)])
}

/// [`numbered`] with its own delay for each frame.
fn numbered_delays(delays: &[u16]) -> Vec<u8> {
    let frames: Vec<_> = (0..)
        .zip(delays)
        .map(|(i, &delay)| {
            let mut f = frame(4, 4, 0, delay);
            f.palette = Some(numbered_color(i).to_vec());
            f
        })
        .collect();
    source(4, 4, &frames)
}

/// The source frame each output frame shows, by its [`numbered_color`].
fn shown_frames(bytes: &[u8]) -> Vec<u16> {
    pixels(bytes)
        .iter()
        .map(|f| {
            let p = f.get_pixel(0, 0).0;
            (0..=255)
                .find(|&i| numbered_color(i) == [p[0], p[1], p[2]])
                .expect("a numbered colour")
        })
        .collect()
}

fn numbered_color(i: u16) -> [u8; 3] {
    let i = i as u8;
    [i, 255 - i, i / 2]
}

#[test]
fn a_long_loop_keeps_evenly_spaced_frames_and_its_length() {
    let input = numbered(200, 10);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.frames, 60);
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 20_000);
    assert!(output.delays_ms.iter().all(|d| (100..=400).contains(d)));
    let shown: Vec<[u8; 3]> = pixels(&output.bytes)
        .iter()
        .map(|f| {
            let p = f.get_pixel(0, 0).0;
            [p[0], p[1], p[2]]
        })
        .collect();
    let expected: Vec<[u8; 3]> = (0..60u16).map(|j| numbered_color(j * 200 / 60)).collect();
    assert_eq!(shown, expected);
    // Each kept frame lasts until the next kept one starts.
    let starts: Vec<u32> = (0..60u32).map(|j| j * 200 / 60 * 100).collect();
    for (j, delay) in output.delays_ms.iter().enumerate() {
        let end = starts.get(j + 1).copied().unwrap_or(20_000);
        assert_eq!(*delay, end - starts[j], "frame {j}");
    }
}

#[test]
fn short_frames_merge_before_frames_are_dropped() {
    // 40 ms frames merge in threes to 120 ms: 66 groups, the 2-frame tail joins the last.
    let input = numbered(200, 4);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.frames, 60);
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 8000);
    assert!(output.delays_ms.iter().all(|d| *d >= 100));
    let first = pixels(&output.bytes)[0].get_pixel(0, 0).0;
    assert_eq!([first[0], first[1], first[2]], numbered_color(0));
}

#[test]
fn a_merged_group_shows_the_frame_the_source_shows_longest() {
    // At 100 ms minimum: a 20 ms frame that sets up a 90 ms one, a 100 ms frame alone,
    // then a 30 ms frame merged with the 80 ms frame after it.
    let input = numbered_delays(&[2, 9, 10, 3, 8]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [110, 100, 110]);
    assert_eq!(shown_frames(&output.bytes), [1, 2, 4]);
}

#[test]
fn a_spread_group_shows_the_frame_the_source_shows_longest_and_the_first_on_a_tie() {
    let mut caps = limits();
    caps.max_frames = 2;
    // Four groups kept as two: frames 0 and 1, where frame 1 lasts 300 ms, then the tie
    // between frames 2 and 3.
    let input = numbered_delays(&[10, 30, 10, 10]);
    let output = normalize_gif(&input, target(), &caps).unwrap();
    assert_eq!(output.delays_ms, [400, 200]);
    assert_eq!(shown_frames(&output.bytes), [1, 2]);
}

#[test]
fn a_short_tail_joins_the_last_group_and_can_be_the_frame_it_shows() {
    // At 100 ms minimum, 50 + 60 ms make one group; the 80 ms tail is too short to stand
    // alone, so it joins that group and, lasting longest, is what the group shows.
    let input = numbered_delays(&[5, 6, 8]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [190]);
    assert_eq!(shown_frames(&output.bytes), [2]);
}

#[test]
fn the_frame_a_group_shows_keeps_the_short_setup_frame_drawn_before_it() {
    // A 20 ms patch sets up the corner, then a 90 ms frame covers the rest and leaves the
    // corner transparent. The group shows the 90 ms frame, with the patch still drawn.
    let mut setup = frame(1, 1, 2, 2);
    setup.dispose = gif::DisposalMethod::Keep;
    let mut cover = frame(4, 4, 3, 9);
    cover.transparent = Some(0);
    let mut indices = vec![3; 16];
    indices[0] = 0;
    cover.buffer = Cow::Owned(indices);
    let input = source(4, 4, &[frame(4, 4, 1, 10), setup, cover]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [100, 110]);
    let shown = played(&output.bytes);
    assert_eq!(
        shown[1].get_pixel(0, 0).0,
        [0, 255, 0, 255],
        "the setup patch"
    );
    assert_eq!(
        shown[1].get_pixel(1, 0).0,
        [0, 0, 255, 255],
        "the longer frame"
    );
}

#[test]
fn a_dropped_frame_still_draws_on_the_canvas_for_later_frames() {
    let patch = |x: u16, color: u8, delay: u16, dispose| {
        let mut f = frame(1, 1, color, delay);
        f.left = x;
        f.dispose = dispose;
        f
    };
    // Frames 2 to 4 last 20 ms each, so they merge into frame 1's 110 ms group. Frame 1
    // lasts longest there, 50 ms, so the group shows it and the patches are dropped.
    let input = source(
        4,
        4,
        &[
            frame(4, 4, 1, 5),
            patch(0, 2, 2, gif::DisposalMethod::Keep),
            patch(1, 3, 2, gif::DisposalMethod::Background),
            patch(2, 2, 2, gif::DisposalMethod::Previous),
            patch(3, 3, 10, gif::DisposalMethod::Keep),
        ],
    );
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms, [110, 100]);
    let shown = played(&output.bytes);
    assert!(shown[0].pixels().all(|p| p.0 == [255, 0, 0, 255]));
    let last = &shown[1];
    assert_eq!(
        last.get_pixel(0, 0).0,
        [0, 255, 0, 255],
        "kept by disposal 1"
    );
    assert_eq!(
        last.get_pixel(1, 0).0,
        [0, 0, 0, 255],
        "cleared by disposal 2"
    );
    assert_eq!(
        last.get_pixel(2, 0).0,
        [255, 0, 0, 255],
        "restored by disposal 3"
    );
    assert_eq!(last.get_pixel(3, 0).0, [0, 0, 255, 255]);
    assert_eq!(last.get_pixel(0, 1).0, [255, 0, 0, 255]);
}

#[test]
fn disposal_three_restores_the_canvas_across_transparent_patches() {
    let mut base = frame(4, 4, 0, 10);
    base.transparent = Some(0);
    base.buffer = Cow::Owned(vec![1, 1, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut over = frame(2, 2, 2, 10);
    over.left = 1;
    over.top = 1;
    over.transparent = Some(0);
    over.buffer = Cow::Owned(vec![2, 0, 0, 2]);
    over.dispose = gif::DisposalMethod::Previous;
    let mut after = frame(1, 1, 3, 10);
    after.left = 3;
    after.top = 3;
    let input = source(4, 4, &[base, over, after]);
    let output = normalize_gif_with_background(&input, target(), &limits(), [9, 9, 9]).unwrap();
    let shown = played(&output.bytes);
    assert_eq!(shown[1].get_pixel(1, 1).0, [0, 255, 0, 255]);
    assert_eq!(
        shown[1].get_pixel(2, 1).0,
        [0, 0, 0, 0],
        "transparent stays clear"
    );
    assert_eq!(shown[1].get_pixel(2, 2).0, [0, 255, 0, 255]);
    assert_eq!(shown[2].get_pixel(1, 1).0, [255, 0, 0, 255], "restored");
    assert_eq!(
        shown[2].get_pixel(2, 2).0,
        [9, 9, 9, 255],
        "restored to clear"
    );
    assert_eq!(shown[2].get_pixel(3, 3).0, [0, 0, 255, 255]);
}

/// A 480 by 480 reaction-style GIF: a full first frame, then 199 frames that
/// move a 48 by 48 patch, 40 ms each.
fn reaction_gif(frames: u16) -> Vec<u8> {
    let mut all = vec![frame(480, 480, 1, 4)];
    for i in 1..frames {
        let mut f = frame(48, 48, 1 + (i % 3) as u8, 4);
        f.left = (i * 23) % 432;
        f.top = (i * 41) % 432;
        all.push(f);
    }
    source(480, 480, &all)
}

#[test]
fn a_480_square_200_frame_gif_fits_with_memory_bounded_by_the_output() {
    let input = reaction_gif(200);
    let tile = Target {
        width: 128,
        height: 128,
        fit: Fit::Cover,
    };
    let output = normalize_gif(&input, tile, &limits()).unwrap();
    // The byte budget may shrink the canvas, never below the 32 px floor.
    assert_eq!(output.width, output.height);
    assert!((32..=128).contains(&output.width));
    assert!(output.frames <= 60);
    assert!(output.delays_ms.iter().all(|d| *d >= 100));
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 8000);
    assert!(output.bytes.len() <= limits().max_bytes);
    // One 480 by 480 canvas plus at most 60 fitted 128 by 128 frames, nothing per source
    // frame. Keeping every decoded frame needed 200 canvases (176 MiB).
    let bound = 480 * 480 * 4 + 60 * 128 * 128 * 4;
    assert!(
        output.peak_bytes <= bound,
        "kept {} bytes, bound {bound}",
        output.peak_bytes
    );
    assert!(output.peak_bytes < 8 << 20);
}

#[test]
fn refuses_too_many_source_frames_with_its_limit() {
    let input = source(1, 1, &vec![frame(1, 1, 1, 10); 2001]);
    assert_eq!(
        normalize_gif(&input, target(), &limits()).unwrap_err(),
        GifError::SourceTooLarge {
            kind: SourceLimit::Frames,
            limit: 2000,
            actual: 2001,
        }
    );
    let input = source(1, 1, &vec![frame(1, 1, 1, 10); 2000]);
    assert_eq!(
        normalize_gif(&input, target(), &limits()).unwrap().frames,
        60
    );
}

#[test]
fn a_still_frame_respects_a_zero_frame_budget() {
    let mut caps = limits();
    caps.max_frames = 0;
    assert_eq!(
        normalize_gif(&source(4, 4, &[frame(4, 4, 1, 10)]), target(), &caps).unwrap_err(),
        GifError::TooLong {
            max_frames: 0,
            needed: 1
        }
    );
}

#[test]
fn shrinks_for_byte_and_pixel_budgets_and_reports_the_smallest_attempt() {
    let input = source(128, 128, &[frame(128, 128, 1, 10)]);
    let t = Target {
        width: 128,
        height: 128,
        fit: Fit::Contain,
    };
    let mut caps = limits();
    caps.max_bytes = 100;
    let output = normalize_gif(&input, t, &caps).unwrap();
    assert!(output.width < 128 && output.bytes.len() <= 100);
    caps.max_bytes = 1;
    assert!(
        matches!(normalize_gif(&input,t,&caps), Err(GifError::TooLarge { max_bytes: 1, smallest }) if smallest > 1 && smallest <= 100)
    );
    caps = limits();
    caps.max_frame_pixels_total = 40 * 40;
    let output = normalize_gif(&input, t, &caps).unwrap();
    assert!(usize::from(output.width) * usize::from(output.height) <= 40 * 40);
    caps.max_frame_pixels_total = 30 * 30;
    assert_eq!(
        normalize_gif(&input, t, &caps).unwrap_err(),
        GifError::PixelLimit {
            limit: 30 * 30,
            smallest: 36 * 36
        }
    );
}

#[test]
fn a_byte_budget_retry_recrops_when_the_canvas_aspect_ratio_changes() {
    let mut striped = frame(128, 128, 0, 10);
    let mut indices = noise(128 * 128, 7, 3);
    indices[127 * 128..].fill(3);
    striped.buffer = Cow::Owned(indices);
    let input = source(128, 128, &[striped]);
    let requested = Target {
        width: 65,
        height: 64,
        fit: Fit::Cover,
    };
    let smaller = normalize_gif(
        &input,
        Target {
            width: 56,
            height: 56,
            ..requested
        },
        &limits(),
    )
    .unwrap();
    let output = normalize_gif(
        &input,
        requested,
        &AnimLimits {
            max_bytes: smaller.bytes.len(),
            ..limits()
        },
    )
    .unwrap();
    assert_eq!((output.width, output.height), (56, 56));
    assert_eq!(output.bytes, smaller.bytes);
}

#[test]
fn stops_shrinking_at_the_floor() {
    let mut noise = frame(128, 128, 0, 10);
    noise.palette = Some(
        (0..=255)
            .flat_map(|i: u8| [i, i.wrapping_mul(97), i ^ 0x5a])
            .collect(),
    );
    noise.buffer = Cow::Owned(
        (0..128u32 * 128)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect(),
    );
    let mut caps = limits();
    caps.max_bytes = 400;
    let t = Target {
        width: 128,
        height: 128,
        fit: Fit::Contain,
    };
    let Err(GifError::TooLarge { smallest, .. }) =
        normalize_gif(&source(128, 128, &[noise]), t, &caps)
    else {
        panic!("expected TooLarge");
    };
    assert!(
        smallest > 36 * 36 / 2,
        "stepped below the floor: {smallest} bytes"
    );
}

#[test]
fn a_pixel_that_turns_transparent_is_matted_so_disposal_one_leaves_no_trail() {
    let sprite = |x: u16, color: u8| {
        let mut f = frame(1, 1, color, 10);
        f.left = x;
        f.dispose = gif::DisposalMethod::Background;
        f
    };
    let mut clear = frame(4, 4, 0, 10);
    clear.transparent = Some(0);
    let input = source(4, 4, &[clear, sprite(0, 1), sprite(2, 2)]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    let shown = played(&output.bytes);
    assert_eq!(shown[1].get_pixel(0, 0).0, [255, 0, 0, 255]);
    assert_eq!(shown[2].get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert_eq!(shown[2].get_pixel(2, 0).0, [0, 255, 0, 255]);
    assert_eq!(shown[2].get_pixel(1, 0).0, [0, 0, 0, 0]);
    let raw = pixels(&output.bytes);
    let twice = play([raw.clone(), raw].concat());
    assert_eq!(twice[3], shown[0]);
    assert_eq!(twice[5], shown[2]);
}

#[test]
fn a_full_size_4096_square_frame_decodes() {
    let input = source(4096, 4096, &[frame(4096, 4096, 2, 10)]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.frames, 1);
    assert_eq!(played(&output.bytes)[0].get_pixel(2, 2).0, [0, 255, 0, 255]);
}

#[test]
fn rejects_each_source_limit_before_decoding_the_offending_frame() {
    let mut input = vec![0; (16 << 20) + 1];
    input[..6].copy_from_slice(b"GIF89a");
    assert!(matches!(
        normalize_gif(&input, target(), &limits()),
        Err(GifError::SourceTooLarge {
            kind: SourceLimit::Bytes,
            ..
        })
    ));
    for (offset, kind) in [(6, SourceLimit::Width), (8, SourceLimit::Height)] {
        let mut input = source(1, 1, &[frame(1, 1, 1, 10)]);
        input[offset..offset + 2].copy_from_slice(&4097u16.to_le_bytes());
        assert!(
            matches!(normalize_gif(&input,target(),&limits()), Err(GifError::SourceTooLarge { kind: actual, limit: 4096, actual: 4097 }) if actual == kind)
        );
    }
    let input = source(1, 1, &vec![frame(1, 1, 1, 10); 2001]);
    assert!(matches!(
        normalize_gif(&input, target(), &limits()),
        Err(GifError::SourceTooLarge {
            kind: SourceLimit::Frames,
            actual: 2001,
            ..
        })
    ));
    // Disposal 3 needs a second full canvas: two 4096 by 4096 canvases are 128 MiB.
    let mut restore = frame(1, 1, 1, 10);
    restore.dispose = gif::DisposalMethod::Previous;
    let mut input = source(4096, 4096, &[frame(1, 1, 1, 10), restore]);
    input.pop();
    input.extend_from_slice(&[0x2c, 0, 0, 0, 0, 0, 16, 0, 16, 0, 2, 1, 0]);
    assert_eq!(
        normalize_gif(&input, target(), &limits()).unwrap_err(),
        GifError::SourceTooLarge {
            kind: SourceLimit::DecodedRgba,
            limit: 64 << 20,
            actual: 128 << 20
        }
    );
}

#[test]
fn typed_errors_for_non_gif_corrupt_and_invalid_targets() {
    assert_eq!(
        normalize_gif(b"png", target(), &limits()).unwrap_err(),
        GifError::NotGif
    );
    assert_eq!(
        normalize_gif(b"GIF89a", target(), &limits()).unwrap_err(),
        GifError::Corrupt
    );
    let input = source(4, 4, &[frame(4, 4, 1, 10)]);
    assert_eq!(
        normalize_gif(&input[..input.len() - 3], target(), &limits()).unwrap_err(),
        GifError::Corrupt
    );
    let mut t = target();
    t.width = 0;
    assert_eq!(
        normalize_gif(&input, t, &limits()).unwrap_err(),
        GifError::InvalidLimits
    );
}

#[test]
fn deterministic_global_palette_across_more_than_256_colors() {
    use sha2::{Digest, Sha256};
    let mut frames = Vec::new();
    for offset in [0, 61, 127] {
        let mut f = frame(16, 16, 0, 10);
        f.palette = Some(
            (0..256)
                .flat_map(|i| [i as u8, (i as u8).wrapping_add(offset), offset])
                .collect(),
        );
        f.buffer = Cow::Owned((0..256).map(|i| i as u8).collect());
        f.transparent = Some(0);
        frames.push(f);
    }
    let input = source(16, 16, &frames);
    let t = Target {
        width: 16,
        height: 16,
        fit: Fit::Contain,
    };
    let a = normalize_gif(&input, t, &limits()).unwrap();
    let b = normalize_gif(&input, t, &limits()).unwrap();
    assert_eq!(Sha256::digest(&a.bytes), Sha256::digest(&b.bytes));
    let mut decoder = gif::DecodeOptions::new()
        .read_info(a.bytes.as_slice())
        .unwrap();
    assert!(decoder.global_palette().unwrap().len() <= 768);
    while let Some(f) = decoder.read_next_frame().unwrap() {
        assert_eq!(f.transparent, Some(0));
        assert!(f.palette.is_none());
    }
    assert_eq!(pixels(&a.bytes)[0].get_pixel(0, 0)[3], 0);
}

#[test]
#[ignore = "manual performance evidence; no CI timing threshold"]
fn benchmark_large_source() {
    for (side, count) in [(1024, 300), (1024, 16), (128, 300)] {
        let frames: Vec<_> = (0..count)
            .map(|i| frame(side, side, 1 + (i % 3) as u8, 3))
            .collect();
        let input = source(side, side, &frames);
        let start = std::time::Instant::now();
        let output = normalize_gif(
            &input,
            Target {
                width: 128,
                height: 128,
                fit: Fit::Contain,
            },
            &AnimLimits {
                max_frames: 300,
                ..limits()
            },
        );
        println!(
            "{count} frames {side}x{side}, {} source bytes: {:?}; {:?}",
            input.len(),
            start.elapsed(),
            output
                .as_ref()
                .map(|o| (o.width, o.height, o.frames, o.bytes.len()))
        );
        assert!(output.is_ok());
    }
}

#[test]
fn handles_transparent_only_and_extreme_delays() {
    let mut transparent = frame(4, 4, 0, 10);
    transparent.transparent = Some(0);
    let output = normalize_gif(&source(4, 4, &[transparent]), target(), &limits()).unwrap();
    assert!(pixels(&output.bytes)[0].pixels().all(|p| p[3] == 0));
    let input = source(4, 4, &[frame(4, 4, 1, u16::MAX), frame(4, 4, 2, 2)]);
    let output = normalize_gif(&input, target(), &limits()).unwrap();
    assert_eq!(output.delays_ms.iter().sum::<u32>(), 655370);
    assert!(output.delays_ms.iter().all(|d| *d >= 100 && *d <= 655350));
}

#[test]
fn caps_canvas_at_both_device_and_tile_and_rejects_invalid_rectangles() {
    let input = source(4, 4, &[frame(4, 4, 1, 10)]);
    let output = normalize_gif(
        &input,
        Target {
            width: 200,
            height: 40,
            fit: Fit::Contain,
        },
        &limits(),
    )
    .unwrap();
    assert_eq!((output.width, output.height), (128, 40));
    let mut patch = frame(2, 2, 1, 10);
    patch.left = 3;
    assert_eq!(
        normalize_gif(&source(4, 4, &[patch]), target(), &limits()).unwrap_err(),
        GifError::Corrupt
    );
    let mut input = source(4, 4, &[frame(4, 4, 1, 10)]);
    let descriptor = input.iter().position(|b| *b == 0x2c).unwrap();
    input[descriptor + 5..descriptor + 7].copy_from_slice(&4097u16.to_le_bytes());
    assert!(matches!(
        normalize_gif(&input, target(), &limits()),
        Err(GifError::SourceTooLarge {
            kind: SourceLimit::Width,
            actual: 4097,
            ..
        })
    ));
}

#[test]
fn many_fitted_colors_use_a_deterministic_bounded_palette() {
    let mut frames = Vec::new();
    for offset in 0..20 {
        let mut f = frame(16, 16, 0, 10);
        f.palette = Some(
            (0..256)
                .flat_map(|i| [i as u8, offset * 12, (255 - i) as u8])
                .collect(),
        );
        f.buffer = Cow::Owned((0..256).map(|i| i as u8).collect());
        frames.push(f);
    }
    let input = source(16, 16, &frames);
    let t = Target {
        width: 16,
        height: 16,
        fit: Fit::Contain,
    };
    let a = normalize_gif(&input, t, &limits()).unwrap();
    let b = normalize_gif(&input, t, &limits()).unwrap();
    assert_eq!(a.bytes, b.bytes);
    let decoded = pixels(&a.bytes);
    assert_eq!(decoded.len(), 20);
    assert!(decoded.iter().flat_map(|f| f.pixels()).all(|p| p[3] == 255));
}

#[test]
fn admission_rejects_truncated_and_non_normalized_gifs() {
    use td_host::gif_normalize::inspect_normalized;
    let normalized =
        normalize_gif(&source(4, 4, &[frame(4, 4, 1, 10)]), target(), &limits()).unwrap();
    assert!(inspect_normalized(&normalized.bytes).is_ok());
    assert!(inspect_normalized(&normalized.bytes[..normalized.bytes.len() - 1]).is_err());
    assert!(inspect_normalized(&source(4, 4, &[frame(4, 4, 1, 10)])).is_err());
}

#[test]
fn uses_tile_background_for_pixels_that_turn_transparent() {
    let mut clear = frame(4, 4, 0, 10);
    clear.transparent = Some(0);
    let mut sprite = frame(1, 1, 1, 10);
    sprite.dispose = gif::DisposalMethod::Background;
    let input = source(4, 4, &[clear.clone(), sprite, clear]);
    let output = normalize_gif_with_background(&input, target(), &limits(), [20, 30, 40]).unwrap();
    assert_eq!(
        played(&output.bytes)[2].get_pixel(0, 0).0,
        [20, 30, 40, 255]
    );
}

#[test]
fn admission_rejects_changing_transparent_indices() {
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, 4, 4, &[0, 0, 0, 255, 0, 0]).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for index in [0, 1] {
            let mut f = frame(4, 4, 0, 10);
            f.transparent = Some(index);
            encoder.write_frame(&f).unwrap();
        }
    }
    assert!(td_host::gif_normalize::inspect_normalized(&bytes).is_err());
}

fn noise(len: usize, seed: u32, colors: u8) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2654435761).max(1);
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % u32::from(colors)) as u8
        })
        .collect()
}

fn noise_gif(side: u16, colors: u8, seeds: &[u32]) -> Vec<u8> {
    let palette: Vec<u8> = (0..usize::from(colors))
        .flat_map(|i| [(i * 37) as u8, (i * 91) as u8, (i * 151) as u8])
        .collect();
    let mut bytes = Vec::new();
    {
        let mut encoder = gif::Encoder::new(&mut bytes, side, side, &palette).unwrap();
        encoder.set_repeat(gif::Repeat::Infinite).unwrap();
        for &seed in seeds {
            let len = usize::from(side) * usize::from(side);
            let mut f = frame(side, side, 0, 10);
            f.buffer = Cow::Owned(noise(len, seed, colors));
            encoder.write_frame(&f).unwrap();
        }
    }
    bytes
}

#[test]
fn a_valid_gif_is_not_refused_by_its_lzw_stream_ending() {
    let input = noise_gif(64, 4, &[7]);
    let decoded = pixels(&input);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].dimensions(), (64, 64));
    let output = normalize_gif(
        &input,
        Target {
            width: 64,
            height: 64,
            fit: Fit::Contain,
        },
        &limits(),
    )
    .unwrap();
    assert_eq!((output.width, output.height, output.frames), (64, 64, 1));
}

#[test]
fn store_admission_accepts_every_normalizer_output() {
    use td_host::gif_normalize::inspect_normalized;
    let mut cases: Vec<(Vec<u8>, Target)> = Vec::new();
    for size in 0..24u16 {
        let side = 128 - size;
        cases.push((
            noise_gif(128, 255, &[u32::from(size) + 1]),
            Target {
                width: side,
                height: side,
                fit: Fit::Contain,
            },
        ));
    }
    for seed in 1..=200u32 {
        let colors = [2u8, 3, 4, 5, 8, 16, 32, 64][(seed % 8) as usize];
        let side = 16 + (seed % 7) as u16 * 8;
        let fit = if seed % 2 == 0 {
            Fit::Contain
        } else {
            Fit::Cover
        };
        cases.push((
            noise_gif(side, colors, &[seed * 10, seed * 10 + 1, seed * 10 + 2]),
            Target {
                width: side,
                height: side,
                fit,
            },
        ));
    }
    let shapes = (0..40)
        .map(|i| frame(4, 4, 1 + i % 3, 3))
        .collect::<Vec<_>>();
    cases.push((source(4, 4, &shapes), target()));
    cases.push((source(4, 4, &[frame(4, 4, 1, 10)]), target()));
    let mut refused = Vec::new();
    for (index, (input, target)) in cases.iter().enumerate() {
        let output = normalize_gif(input, *target, &limits())
            .unwrap_or_else(|e| panic!("case {index}: {e:?}"));
        if inspect_normalized(&output.bytes).is_err() {
            refused.push(index);
        }
    }
    assert_eq!(refused, Vec::<usize>::new());
}

#[test]
fn stops_at_the_next_frame_once_cancelled() {
    let input = source(16, 16, &vec![frame(16, 16, 1, 10); 20]);
    let asked = std::cell::Cell::new(0);
    let result = td_host::gif_normalize::normalize_gif_until(
        &input,
        target(),
        &limits(),
        [0, 0, 0],
        &|| {
            asked.set(asked.get() + 1);
            asked.get() > 2
        },
    );
    assert_eq!(result.unwrap_err(), GifError::Cancelled);
    assert_eq!(asked.get(), 3);
}

fn short_lzw(declared: u16, gif89: bool) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(if gif89 { b"GIF89a" } else { b"GIF87a" });
    b.extend_from_slice(&declared.to_le_bytes());
    b.extend_from_slice(&declared.to_le_bytes());
    b.extend_from_slice(&[0x80, 0, 0]);
    b.extend_from_slice(&[0, 0, 0, 255, 0, 0]);
    b.extend_from_slice(&[0x21, 0xFF, 0x0B]);
    b.extend_from_slice(b"NETSCAPE2.0");
    b.extend_from_slice(&[0x03, 0x01, 0x00, 0x00, 0x00]);
    b.extend_from_slice(&[0x21, 0xF9, 0x04, 0x04, 10, 0, 0, 0]);
    b.push(0x2C);
    b.extend_from_slice(&[0, 0, 0, 0]);
    b.extend_from_slice(&declared.to_le_bytes());
    b.extend_from_slice(&declared.to_le_bytes());
    b.push(0);
    b.push(2);
    let bits: u32 = 4 | (1 << 3) | (5 << 6);
    b.extend_from_slice(&[2, (bits & 0xFF) as u8, (bits >> 8) as u8, 0]);
    b.push(0x3B);
    b
}

#[test]
fn short_lzw_streams_with_a_valid_end_code_are_refused() {
    use td_host::gif_normalize::inspect_normalized;
    let fit = Target {
        width: 64,
        height: 64,
        fit: Fit::Contain,
    };
    let one = short_lzw(1, true);
    let normalized = normalize_gif(&one, fit, &limits()).unwrap();
    assert_eq!(
        (normalized.width, normalized.height, normalized.frames),
        (64, 64, 1)
    );
    let inspected = inspect_normalized(&one).unwrap();
    assert_eq!(
        (inspected.width, inspected.height, inspected.frames),
        (1, 1, 1)
    );

    for gif89 in [true, false] {
        for side in [4u16, 64, 4096] {
            let truncated = short_lzw(side, gif89);
            assert_eq!(
                normalize_gif(&truncated, fit, &limits()).unwrap_err(),
                GifError::Corrupt,
                "side={side} gif89={gif89}"
            );
            if gif89 {
                assert_eq!(
                    inspect_normalized(&truncated).unwrap_err(),
                    GifError::Corrupt,
                    "inspect side={side}"
                );
            }
        }
    }

    let single = short_lzw(4096, true);
    let frame_start = single.iter().rposition(|&x| x == 0x21).unwrap();
    let frame_bytes = &single[frame_start..single.len() - 1];
    let mut many = single[..single.len() - 1].to_vec();
    for _ in 0..299 {
        many.extend_from_slice(frame_bytes);
    }
    many.push(0x3B);
    assert_eq!(
        normalize_gif(&many, fit, &limits()).unwrap_err(),
        GifError::Corrupt
    );
}

#[test]
fn a_gif_of_maximum_delays_is_refused_without_overflowing() {
    // 300 frames of 655.35 s each can't fit 60 frames of at most 655.35 s. Splitting the one
    // remaining group used `duration * part`, which overflowed u32 at this length.
    let frames: Vec<_> = (0..300)
        .map(|i| frame(1, 1, (i % 3) as u8, u16::MAX))
        .collect();
    let input = source(1, 1, &frames);
    let error = normalize_gif(&input, target(), &limits()).unwrap_err();
    assert!(
        matches!(error, GifError::TooLong { max_frames: 60, .. }),
        "{error:?}"
    );
}
