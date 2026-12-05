use td_host::monitors::RectPx;

fn pixels(logical: u32, scale: f64) -> u32 {
    (f64::from(logical) * scale).round() as u32
}

pub(super) fn minimum_size(scale: f64) -> (u32, u32) {
    (pixels(320, scale), pixels(240, scale))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hit {
    Deck,
    Move,
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

pub(super) fn floating_hit(x: f64, y: f64, width: f64, height: f64) -> Hit {
    let right = width - x;
    let bottom = height - y;
    match () {
        _ if x < 16.0 && y < 16.0 => Hit::TopLeft,
        _ if right <= 16.0 && y < 16.0 => Hit::TopRight,
        _ if x < 16.0 && bottom <= 16.0 => Hit::BottomLeft,
        _ if right <= 24.0 && bottom <= 24.0 => Hit::BottomRight,
        _ if x < 6.0 => Hit::Left,
        _ if right <= 6.0 => Hit::Right,
        _ if y < 6.0 => Hit::Top,
        _ if bottom <= 6.0 => Hit::Bottom,
        _ if y < 24.0 && (width / 2.0 - 60.0..width / 2.0 + 60.0).contains(&x) => Hit::Move,
        _ => Hit::Deck,
    }
}

/// Work areas are ordered with the primary first. The caller supplies at least one.
pub(super) fn place_on_screen(stored: Option<RectPx>, work_areas: &[(RectPx, f64)]) -> RectPx {
    let Some(stored) = stored else {
        let (primary, scale) = work_areas[0];
        let w = pixels(800, scale).min(primary.w);
        let h = pixels(480, scale).min(primary.h);
        let margin = pixels(24, scale);
        return RectPx {
            x: primary.x + primary.w.saturating_sub(w + margin) as i32,
            y: primary.y + primary.h.saturating_sub(h + margin) as i32,
            w,
            h,
        };
    };
    let &(work, scale) = work_areas
        .iter()
        .min_by_key(|(work, _)| proximity(stored, *work))
        .expect("at least one monitor work area");
    let (min_w, min_h) = minimum_size(scale);
    let w = stored.w.max(min_w).min(work.w);
    let h = stored.h.max(min_h).min(work.h);
    RectPx {
        x: stored.x.clamp(work.x, work.x + (work.w - w) as i32),
        y: stored.y.clamp(work.y, work.y + (work.h - h) as i32),
        w,
        h,
    }
}

// Prefer the greatest overlap. For disjoint rectangles, measure the gap between their edges.
fn proximity(bounds: RectPx, work: RectPx) -> (u128, std::cmp::Reverse<i64>) {
    let overlap = |start: i32, length: u32, other: i32, other_length: u32| {
        let (start, other) = (i64::from(start), i64::from(other));
        (start + i64::from(length)).min(other + i64::from(other_length)) - start.max(other)
    };
    let x = overlap(bounds.x, bounds.w, work.x, work.w);
    let y = overlap(bounds.y, bounds.h, work.y, work.h);
    let gap_x = u128::from(x.min(0).unsigned_abs());
    let gap_y = u128::from(y.min(0).unsigned_abs());
    (
        gap_x * gap_x + gap_y * gap_y,
        std::cmp::Reverse(x.max(0).saturating_mul(y.max(0))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floating_hit_regions() {
        for (x, y, expected) in [
            (400.0, 10.0, Hit::Move),
            (3.0, 240.0, Hit::Left),
            (797.0, 240.0, Hit::Right),
            (400.0, 477.0, Hit::Bottom),
            (5.0, 5.0, Hit::TopLeft),
            (780.0, 460.0, Hit::BottomRight),
            (400.0, 240.0, Hit::Deck),
            (330.0, 10.0, Hit::Deck),
        ] {
            assert_eq!(floating_hit(x, y, 800.0, 480.0), expected, "({x}, {y})");
        }
    }

    #[test]
    fn floating_hit_regions_scale_with_the_window() {
        for (x, y, expected) in [
            (100.0, 6.0, Hit::Move),
            (219.0, 23.0, Hit::Move),
            (99.0, 10.0, Hit::Deck),
            (220.0, 10.0, Hit::Deck),
            (160.0, 24.0, Hit::Deck),
            (3.0, 3.0, Hit::TopLeft),
            (317.0, 3.0, Hit::TopRight),
            (3.0, 237.0, Hit::BottomLeft),
            (317.0, 237.0, Hit::BottomRight),
        ] {
            assert_eq!(floating_hit(x, y, 320.0, 240.0), expected, "({x}, {y})");
        }
    }

    #[test]
    fn off_screen_bounds_move_to_the_nearest_monitor() {
        let primary = (rect(0, 0, 1920, 1040), 1.0);
        let nearest = (rect(1920, 0, 1280, 680), 1.5);
        let stored = rect(3300, 100, 800, 480);
        assert_eq!(
            place_on_screen(Some(stored), &[primary, nearest]),
            rect(2400, 100, 800, 480)
        );
        assert_eq!(
            place_on_screen(Some(rect(3300, 100, 1500, 200)), &[primary, nearest]),
            rect(1920, 100, 1280, 360)
        );
    }

    #[test]
    fn first_open_sits_bottom_right_of_the_primary_work_area() {
        let primary = (rect(-1920, 40, 1920, 1040), 1.5);
        let other = (rect(0, 0, 1280, 680), 1.0);
        assert_eq!(
            place_on_screen(None, &[primary, other]),
            rect(-1236, 324, 1200, 720)
        );
    }

    fn rect(x: i32, y: i32, w: u32, h: u32) -> RectPx {
        RectPx { x, y, w, h }
    }
}
