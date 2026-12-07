use td_host::monitors::RectPx;

pub(super) struct Controls<T> {
    open: Option<Open<T>>,
}

struct Open<T> {
    foreground: T,
    held: bool,
    expired: bool,
}

impl<T> Default for Controls<T> {
    fn default() -> Self {
        Self { open: None }
    }
}

impl<T> Controls<T> {
    pub(super) fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub(super) fn open(&mut self, foreground: T) -> bool {
        if self.is_open() {
            return false;
        }
        self.open = Some(Open {
            foreground,
            held: false,
            expired: false,
        });
        true
    }

    pub(super) fn close(&mut self) -> Option<T> {
        self.open.take().map(|open| open.foreground)
    }

    pub(super) fn held(&mut self, held: bool) -> bool {
        self.open.as_mut().is_some_and(|open| {
            open.held = held;
            open.expired && !held
        })
    }

    pub(super) fn expire(&mut self) -> bool {
        self.open.as_mut().is_some_and(|open| {
            open.expired = true;
            !open.held
        })
    }
}

/// Gives the foreground back if the deck still holds it: to the saved window, else the next
/// window below the deck, else the shell. True once the deck no longer holds it.
pub(super) fn restore_focus<T: Copy + Eq>(
    deck: T,
    saved: Option<T>,
    foreground: impl Fn() -> T,
    mut activate: impl FnMut(T) -> bool,
    next: impl FnOnce() -> Option<T>,
    shell: impl FnOnce() -> T,
) -> bool {
    if deck != foreground() {
        return true;
    }
    if saved.is_some_and(|saved| saved != deck && activate(saved)) || deck != foreground() {
        return true;
    }
    if next().is_some_and(&mut activate) || deck != foreground() {
        return true;
    }
    activate(shell()) || deck != foreground()
}

/// Whether a top-level window can take the foreground the deck gives up.
/// `tool` covers tool windows and windows that never activate.
pub(super) fn can_take_foreground(visible: bool, enabled: bool, tool: bool, cloaked: bool) -> bool {
    visible && enabled && !tool && !cloaked
}

#[derive(Default)]
pub(super) struct CaptureLoss {
    releasing: bool,
    pending: bool,
}

impl CaptureLoss {
    pub(super) fn begin_release(&mut self) -> bool {
        self.pending = false;
        std::mem::replace(&mut self.releasing, true)
    }

    pub(super) fn end_release(&mut self, was_releasing: bool) {
        self.releasing = was_releasing;
    }

    pub(super) fn lost(&mut self) -> bool {
        if self.releasing || self.pending {
            return false;
        }
        self.pending = true;
        true
    }

    pub(super) fn interrupted(&mut self) -> bool {
        std::mem::take(&mut self.pending)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TouchPhase {
    Started,
    Moved,
    Ended,
    Cancelled,
}

/// What the deck's pointer does for one touch event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TouchStep {
    Press,
    Move,
    Release,
    /// Ends the press without a release, so it can't click a Tile.
    Cancel,
    /// A new contact arrived before the interrupted one's posted cancel ran.
    CancelAndPress,
}

#[derive(Clone, Copy)]
struct Contact {
    id: u64,
    interrupted: bool,
}

/// Forwards one touch contact as the deck's pointer and ignores other fingers.
///
/// The deck owns the contact rather than Slint, so a contact that Windows interrupts can
/// end without a release and the next contact starts a clean press.
#[derive(Default)]
pub(super) struct PrimaryTouch {
    contact: Option<Contact>,
    cancelling: bool,
}

impl PrimaryTouch {
    pub(super) fn touch(&mut self, id: u64, phase: TouchPhase) -> Option<TouchStep> {
        if self.cancelling {
            return None;
        }
        let active = self
            .contact
            .is_some_and(|contact| contact.id == id && !contact.interrupted);
        let step = match phase {
            TouchPhase::Started => match self.contact {
                None => TouchStep::Press,
                Some(contact) if contact.interrupted => TouchStep::CancelAndPress,
                // The same id starting again means Windows lost this contact's end, so the
                // stuck press is cancelled rather than left holding every later touch off.
                Some(contact) if contact.id == id => TouchStep::CancelAndPress,
                Some(_) => return None,
            },
            TouchPhase::Moved if active => return Some(TouchStep::Move),
            TouchPhase::Ended if active => TouchStep::Release,
            TouchPhase::Cancelled if active => TouchStep::Cancel,
            TouchPhase::Moved | TouchPhase::Ended | TouchPhase::Cancelled => return None,
        };
        self.contact = (phase == TouchPhase::Started).then_some(Contact {
            id,
            interrupted: false,
        });
        Some(step)
    }

    /// Marks one contact, or with `None` all touch, as interrupted until `finish` runs.
    /// True when the caller must post a check to finish it.
    pub(super) fn interrupt(&mut self, id: Option<u64>) -> bool {
        match (id, &mut self.contact) {
            (None, _) => !std::mem::replace(&mut self.cancelling, true),
            (Some(id), Some(contact)) if contact.id == id && !contact.interrupted => {
                contact.interrupted = true;
                true
            }
            (Some(_), _) => false,
        }
    }

    /// Ends what `interrupt` marked, or the contact regardless with `all`.
    /// True when the deck's press must be cancelled.
    pub(super) fn finish(&mut self, all: bool) -> bool {
        let all = std::mem::take(&mut self.cancelling) || all;
        let interrupted = self
            .contact
            .take_if(|contact| all || contact.interrupted)
            .is_some();
        all || interrupted
    }
}

pub(super) fn overlaps(window: RectPx, monitor: RectPx) -> bool {
    let span = |start: i32, size: u32, other: i32, other_size: u32| {
        (i64::from(start) + i64::from(size)).min(i64::from(other) + i64::from(other_size))
            > i64::from(start.max(other))
    };
    span(window.x, window.w, monitor.x, monitor.w) && span(window.y, window.h, monitor.y, monitor.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_open_keeps_the_original_foreground_and_close_clears_it() {
        let mut strip = Controls::default();
        assert!(strip.open(1));
        assert!(!strip.open(2));
        assert_eq!(strip.close(), Some(1));
        assert_eq!(strip.close(), None);
        assert!(strip.open(3));
        assert_eq!(strip.close(), Some(3));
    }

    #[test]
    fn timeout_closes_on_release_if_held_when_it_expires() {
        let mut strip = Controls::default();
        strip.open(1);
        assert!(!strip.held(true));
        assert!(!strip.held(false));
        assert!(!strip.held(true));
        assert!(!strip.expire());
        assert!(strip.held(false));
        strip.close();
        assert!(!strip.held(false));
        strip.open(1);
        assert!(strip.expire());
    }

    #[test]
    fn focus_falls_back_only_while_the_deck_still_owns_it() {
        let check = |foreground, saved, succeeds, next, expected: &[i32]| {
            let now = std::cell::Cell::new(foreground);
            let mut attempts = Vec::new();
            restore_focus(
                1,
                saved,
                || now.get(),
                |window| {
                    attempts.push(window);
                    if Some(window) == succeeds {
                        now.set(window);
                    }
                    Some(window) == succeeds
                },
                || next,
                || 4,
            );
            assert_eq!(attempts, expected);
        };
        check(1, Some(2), Some(2), Some(3), &[2]);
        check(1, Some(2), Some(3), Some(3), &[2, 3]);
        check(1, Some(2), None, Some(3), &[2, 3, 4]);
        check(1, None, None, Some(3), &[3, 4]);
        check(1, None, None, None, &[4]);
        check(5, Some(2), Some(2), Some(3), &[]);
    }

    #[test]
    fn foreground_fallback_skips_hidden_disabled_tool_and_cloaked_windows() {
        let candidates = [
            (false, true, false, false),
            (true, false, false, false),
            (true, true, true, false),
            (true, true, false, true),
            (true, true, false, false),
        ];
        assert_eq!(
            candidates
                .into_iter()
                .position(|(visible, enabled, tool, cloaked)| {
                    can_take_foreground(visible, enabled, tool, cloaked)
                }),
            Some(4)
        );
    }

    #[test]
    fn an_interrupted_contact_ends_without_a_release_and_the_next_contact_presses() {
        use TouchPhase::*;
        let mut touch = PrimaryTouch::default();
        assert_eq!(touch.touch(7, Started), Some(TouchStep::Press));
        assert_eq!(touch.touch(8, Started), None, "a second finger is ignored");
        assert_eq!(touch.touch(7, Moved), Some(TouchStep::Move));
        assert!(touch.interrupt(Some(7)));
        assert!(!touch.interrupt(Some(7)), "one posted check per contact");
        assert_eq!(touch.touch(7, Moved), None);
        assert_eq!(
            touch.touch(7, Ended),
            None,
            "no release after the interruption"
        );
        assert!(touch.finish(false));
        assert!(!touch.finish(false));
        assert_eq!(touch.touch(7, Ended), None);
        assert_eq!(touch.touch(7, Started), Some(TouchStep::Press));
        assert_eq!(touch.touch(7, Ended), Some(TouchStep::Release));
    }

    #[test]
    fn a_contact_that_starts_before_the_posted_cancel_cancels_first() {
        use TouchPhase::*;
        let mut touch = PrimaryTouch::default();
        touch.touch(1, Started);
        assert!(touch.interrupt(Some(1)));
        assert_eq!(touch.touch(2, Started), Some(TouchStep::CancelAndPress));
        assert!(
            !touch.finish(false),
            "the late check leaves the new contact alone"
        );
        assert_eq!(touch.touch(2, Ended), Some(TouchStep::Release));
    }

    #[test]
    fn a_contact_whose_end_was_lost_is_cancelled_when_its_id_starts_again() {
        use TouchPhase::*;
        let mut touch = PrimaryTouch::default();
        assert_eq!(touch.touch(9, Started), Some(TouchStep::Press));
        assert_eq!(touch.touch(9, Started), Some(TouchStep::CancelAndPress));
        assert_eq!(touch.touch(9, Moved), Some(TouchStep::Move));
        assert_eq!(touch.touch(9, Ended), Some(TouchStep::Release));
        assert_eq!(touch.touch(10, Started), Some(TouchStep::Press));
    }

    #[test]
    fn a_finished_grab_frees_the_contact_for_the_next_touch() {
        use TouchPhase::*;
        let mut touch = PrimaryTouch::default();
        assert_eq!(touch.touch(4, Started), Some(TouchStep::Press));
        assert!(touch.finish(true), "capture loss ends the contact");
        assert_eq!(
            touch.touch(4, Ended),
            None,
            "no release after the grab ended"
        );
        assert_eq!(touch.touch(5, Started), Some(TouchStep::Press));
    }

    #[test]
    fn cancel_mode_drops_touch_until_finished_and_other_ids_do_not_interrupt() {
        use TouchPhase::*;
        let mut touch = PrimaryTouch::default();
        touch.touch(3, Started);
        assert!(!touch.interrupt(Some(4)));
        assert!(touch.interrupt(None));
        assert!(!touch.interrupt(None));
        assert_eq!(touch.touch(3, Ended), None);
        assert_eq!(touch.touch(5, Started), None);
        assert!(touch.finish(false));
        assert_eq!(touch.touch(5, Ended), None);
        assert_eq!(touch.touch(3, Cancelled), None);
        assert_eq!(touch.touch(6, Started), Some(TouchStep::Press));
        assert_eq!(touch.touch(6, Cancelled), Some(TouchStep::Cancel));
        assert!(touch.finish(true), "hiding cancels even without a contact");
    }

    #[test]
    fn capture_loss_cancels_only_without_an_accompanying_release() {
        let mut capture = CaptureLoss::default();
        let nested = capture.begin_release();
        assert!(!capture.lost());
        capture.end_release(nested);
        assert!(!capture.interrupted());
        assert!(capture.lost());
        let nested = capture.begin_release();
        capture.end_release(nested);
        assert!(!capture.interrupted());
        assert!(capture.lost());
        assert!(capture.interrupted());
        assert!(!capture.interrupted());
    }

    #[test]
    fn the_main_window_covers_the_deck_monitor_if_it_straddles_or_is_inside() {
        let rect = |x, w| RectPx { x, y: 0, w, h: 800 };
        let monitor = rect(-1920, 1920);
        assert!(overlaps(rect(-500, 800), monitor));
        assert!(overlaps(rect(-1800, 800), monitor));
        assert!(!overlaps(rect(0, 800), monitor));
        assert!(!overlaps(rect(200, 800), monitor));
    }
}
