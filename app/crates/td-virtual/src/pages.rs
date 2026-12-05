//! The pager: which Page shows and what the finger is doing to it. A port of the Firmware's
//! `td_ui_core/ui_pager.c`; the tests below mirror its `test_ui_pager.c` cases.

use std::time::Duration;
use td_core::live::ScreenSize;

/// The Firmware's slop and swipe distances at the design's short side of 600 px
/// (`td_ui_core/ui_geometry.c`).
const DESIGN_SHORT: u32 = 600;
const SLOP: u32 = 16;
const SWIPE: u32 = 96;
/// The Firmware settles a Page in 260 ms and bounces for 110 ms out plus 150 ms back.
pub(crate) const MOTION_DURATION: Duration = Duration::from_millis(260);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Config {
    /// Finger travel in either axis that turns a press into something other than a tap.
    pub slop: i32,
    /// Sideways travel from the press that changes the Page.
    pub swipe: i32,
}

impl Config {
    /// The distances scale with the screen's short side, as the Firmware's geometry does.
    pub fn for_screen(screen: ScreenSize) -> Self {
        let short = u32::from(screen.w.min(screen.h));
        let scaled = |px: u32| (px * short / DESIGN_SHORT) as i32;
        Self {
            slop: scaled(SLOP),
            swipe: scaled(SWIPE),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Press {
    None,
    /// Down and still inside the slop radius, so a click may stand.
    Tap,
    /// Left the radius sideways and has not yet travelled far enough to swipe.
    Drag,
    /// Left the radius up or down. Never swipes and never counts as a tap.
    Moved,
    /// The swipe went far enough and was acted on. The rest of the press does nothing.
    Swiped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Move {
    pub press: Press,
    /// The Page index after the move, when the move changed it.
    pub changed: Option<usize>,
    /// The swipe direction when it hit an edge: -1 left, 1 right, or 0 if unblocked.
    pub blocked: i32,
}

#[derive(Debug, Clone)]
pub(crate) struct Pager {
    config: Config,
    count: usize,
    index: usize,
    press: Press,
    origin: (i32, i32),
}

impl Pager {
    /// Starts on Page 0 with no finger down. A count of 0 is treated as 1.
    pub fn new(config: Config, count: usize) -> Self {
        Self {
            config,
            count: count.max(1),
            index: 0,
            press: Press::None,
            origin: (0, 0),
        }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub(super) fn origin(&self) -> (i32, i32) {
        self.origin
    }

    pub(super) fn slop(&self) -> u32 {
        self.config.slop.unsigned_abs()
    }

    #[cfg(test)]
    pub fn press_state(&self) -> Press {
        self.press
    }

    /// A finger went down. Starts a new press, replacing one still in progress.
    pub fn press(&mut self, x: i32, y: i32) {
        self.press = Press::Tap;
        self.origin = (x, y);
    }

    /// The finger is at (x, y). A leftward swipe goes to the next Page and a rightward one back;
    /// past the last or the first Page it reports the blocked direction.
    pub fn move_to(&mut self, x: i32, y: i32) -> Move {
        let dx = x.saturating_sub(self.origin.0);
        let dy = y.saturating_sub(self.origin.1);
        let (ax, ay) = (dx.unsigned_abs(), dy.unsigned_abs());
        let slop = self.config.slop.unsigned_abs();
        let from = self.index;
        let mut blocked = 0;
        if self.press == Press::Tap && (ax > slop || ay > slop) {
            self.press = if ax >= ay { Press::Drag } else { Press::Moved };
        }
        if self.press == Press::Drag && ax >= self.config.swipe.unsigned_abs() {
            self.press = Press::Swiped;
            if dx < 0 && self.index + 1 < self.count {
                self.index += 1;
            } else if dx > 0 && self.index > 0 {
                self.index -= 1;
            } else {
                blocked = dx.signum();
            }
        }
        Move {
            press: self.press,
            changed: (self.index != from).then_some(self.index),
            blocked,
        }
    }

    /// The finger lifted. True only for a press that never left the slop radius.
    pub fn release(&mut self) -> bool {
        let tap = self.press == Press::Tap;
        self.press = Press::None;
        tap
    }

    /// Jumps to a Page and ends any press. False, and nothing changes, past the last Page.
    pub fn goto(&mut self, index: usize) -> bool {
        if index >= self.count {
            return false;
        }
        self.index = index;
        self.press = Press::None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: Config = Config {
        slop: 16,
        swipe: 96,
    };

    fn pager(count: usize) -> Pager {
        Pager::new(CONFIG, count)
    }

    fn swipe(pager: &mut Pager, dx: i32) -> Move {
        pager.press(500, 300);
        let moved = pager.move_to(500 + dx, 300);
        pager.release();
        moved
    }

    #[test]
    fn distances_scale_with_the_short_side() {
        assert_eq!(Config::for_screen(ScreenSize { w: 1024, h: 600 }), CONFIG);
        assert_eq!(
            Config::for_screen(ScreenSize { w: 1080, h: 1920 }),
            Config {
                slop: 28,
                swipe: 172
            }
        );
    }

    #[test]
    fn a_leftward_swipe_goes_to_the_next_page_and_a_rightward_swipe_goes_back() {
        let mut pager = pager(3);
        assert_eq!(swipe(&mut pager, -200).changed, Some(1));
        assert_eq!(swipe(&mut pager, 200).changed, Some(0));
    }

    #[test]
    fn the_page_changes_during_the_move_and_the_release_is_not_a_tap() {
        let mut pager = pager(2);
        pager.press(500, 300);
        let moved = pager.move_to(380, 300);
        assert_eq!(moved.press, Press::Swiped);
        assert_eq!(moved.changed, Some(1));
        assert!(!pager.release());
        assert_eq!(pager.index(), 1);
    }

    #[test]
    fn a_swipe_past_the_last_or_first_page_changes_nothing() {
        let mut pager = pager(2);
        assert_eq!(swipe(&mut pager, 200).changed, None);
        swipe(&mut pager, -200);
        let blocked = swipe(&mut pager, -200);
        assert_eq!(blocked.press, Press::Swiped);
        assert_eq!(blocked.changed, None);
        assert_eq!(pager.index(), 1);
    }

    #[test]
    fn a_swipe_shorter_than_the_swipe_distance_leaves_the_page_unchanged() {
        let mut pager = pager(2);
        let short = swipe(&mut pager, -95);
        assert_eq!(short.press, Press::Drag);
        assert_eq!(short.changed, None);
        assert_eq!(swipe(&mut pager, -96).changed, Some(1));
        assert_eq!(swipe(&mut pager, 96).changed, Some(0));
    }

    #[test]
    fn a_press_is_a_tap_up_to_slop_and_not_beyond_it() {
        let mut pager = pager(2);
        pager.press(500, 300);
        assert_eq!(pager.move_to(516, 284).press, Press::Tap);
        assert!(pager.release());
        pager.press(500, 300);
        assert_eq!(pager.move_to(517, 300).press, Press::Drag);
        assert!(!pager.release());
    }

    #[test]
    fn a_mostly_vertical_press_never_swipes_and_coming_back_is_not_a_tap() {
        let mut pager = pager(2);
        pager.press(500, 300);
        assert_eq!(pager.move_to(510, 330).press, Press::Moved);
        assert_eq!(pager.move_to(300, 330).changed, None);
        assert_eq!(pager.move_to(500, 300).press, Press::Moved);
        assert!(!pager.release());
    }

    #[test]
    fn travel_counts_from_the_press_and_a_move_after_the_swipe_does_nothing() {
        let mut pager = pager(3);
        pager.press(500, 300);
        pager.move_to(560, 300);
        assert_eq!(pager.move_to(404, 300).changed, Some(1));
        assert_eq!(pager.move_to(100, 300).changed, None);
        assert_eq!(pager.index(), 1);
    }

    #[test]
    fn goto_jumps_to_a_valid_page_and_ends_the_press() {
        let mut pager = pager(2);
        pager.press(500, 300);
        assert!(pager.goto(1));
        assert_eq!(pager.press_state(), Press::None);
        assert!(!pager.goto(2));
        assert_eq!(pager.index(), 1);
    }

    #[test]
    fn a_release_or_move_without_a_press_does_nothing_and_zero_pages_count_as_one() {
        let mut pager = pager(0);
        assert!(!pager.release());
        assert_eq!(pager.move_to(0, 0).press, Press::None);
        assert_eq!(swipe(&mut pager, -200).changed, None);
        assert!(pager.goto(0));
        assert!(!pager.goto(1));
    }
}
