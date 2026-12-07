//! Points in Device writes where a test stops the work, acts, then lets it go on or fail there.

use parking_lot::{Condvar, Mutex};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Checkpoint {
    /// A Layout push wrote the Device and has not yet written the pushed copy.
    LayoutPut,
    /// A native editor send completed; its readback has not begun.
    BeforeEditorReadback,
    /// A native editor Load is about to read the Device's Layout.
    BeforeEditorLoad,
    /// A Device settings read is about to wait for the Device's settings gate and ask it. With
    /// the fail flag, the read fails as a Device that didn't reply in time.
    BeforeSettingsRead,
    /// An orientation change is about to send `SettingsPut`.
    BeforeOrientationPut,
    /// An orientation change sent `SettingsPut` and has more steps to run.
    AfterOrientationPut,
    /// Holds a Bluetooth keyboard write while it is shown as busy. The fail flag is ignored.
    BeforeBluetoothWrite,
    /// The Integrations session rendered a view and has not yet sent it to the window.
    IntegrationsPublish,
    /// A Brandfetch session operation holds the operation gate and hasn't published busy yet.
    BrandfetchOperation,
    /// Test key captured its key and is about to ask the Brand API.
    BeforeBrandfetchKeyRequest,
    /// The session changed the stored key and is about to read it back.
    AfterBrandfetchKeyWrite,
}

#[derive(Default)]
struct Point {
    held: bool,
    waiting: bool,
    fail: bool,
    /// Only the first arrival waits; later ones pass while it does.
    once: bool,
}

#[derive(Default)]
struct State {
    points: HashMap<Checkpoint, Point>,
    closed: bool,
}

#[derive(Default)]
struct Inner {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Clone, Default)]
pub struct Checkpoints(Arc<Inner>);

/// A held checkpoint that releases its waiters when dropped, including during unwind.
#[must_use = "keep the guard until work should resume"]
pub struct Hold {
    checkpoints: Option<Checkpoints>,
    at: Checkpoint,
}

impl Hold {
    /// Resumes work, optionally failing its next step as if the Device request timed out.
    pub fn release(mut self, fail: bool) {
        if let Some(checkpoints) = self.checkpoints.take() {
            checkpoints.release(self.at, fail);
        }
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Some(checkpoints) = self.checkpoints.take() {
            checkpoints.release(self.at, false);
        }
    }
}

impl Checkpoints {
    /// Work that reaches `at` waits while the guard is held.
    ///
    /// # Panics
    ///
    /// Panics if `at` is already held. After the owner closes the checkpoints, this returns a
    /// guard that holds nothing.
    pub fn hold(&self, at: Checkpoint) -> Hold {
        self.hold_point(at, false)
    }

    /// Like `hold`, but only the next arrival waits; later work passes while it does. Panics as
    /// `hold` does.
    pub fn hold_once(&self, at: Checkpoint) -> Hold {
        self.hold_point(at, true)
    }

    fn hold_point(&self, at: Checkpoint, once: bool) -> Hold {
        let mut state = self.0.state.lock();
        let checkpoints = (!state.closed).then(|| {
            let point = state.points.entry(at).or_default();
            assert!(!point.held, "{at:?} already held");
            point.held = true;
            point.once = once;
            self.clone()
        });
        Hold { checkpoints, at }
    }

    /// Lets the work at `at` go on. With `fail`, its next step fails as a Device request that timed out would.
    pub fn release(&self, at: Checkpoint, fail: bool) {
        let mut state = self.0.state.lock();
        if state.closed {
            return;
        }
        let point = state.points.entry(at).or_default();
        point.held = false;
        point.once = false;
        point.fail = fail;
        self.0.changed.notify_all();
    }

    /// The owner calls this before joining workers, which may still hold clones.
    pub(crate) fn close(&self) {
        let mut state = self.0.state.lock();
        state.closed = true;
        state.points.clear();
        self.0.changed.notify_all();
    }

    /// Whether work waits at `at` now.
    pub fn waiting(&self, at: Checkpoint) -> bool {
        self.0
            .state
            .lock()
            .points
            .get(&at)
            .is_some_and(|point| point.waiting)
    }

    /// Whether work reaching `at` would wait or fail, so a caller can skip the trip to a
    /// blocking thread when the point is idle. Tests set a hold before the work they hold.
    pub(crate) fn armed(&self, at: Checkpoint) -> bool {
        self.0
            .state
            .lock()
            .points
            .get(&at)
            .is_some_and(|point| point.held || point.fail)
    }

    pub(crate) fn pass(&self, at: Checkpoint) -> Result<(), ()> {
        let mut state = self.0.state.lock();
        if state
            .points
            .get(&at)
            .is_some_and(|point| point.held && point.once && point.waiting)
        {
            return Ok(());
        }
        loop {
            if state.closed {
                return Ok(());
            }
            let point = state.points.entry(at).or_default();
            if !point.held {
                point.waiting = false;
                return if std::mem::take(&mut point.fail) {
                    Err(())
                } else {
                    Ok(())
                };
            }
            point.waiting = true;
            self.0.changed.wait(&mut state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::InProcessCompanion;

    #[tokio::test]
    async fn shutdown_releases_a_waiter_even_while_it_owns_a_clone() {
        let mut td = InProcessCompanion::start().await;
        let points = td.checkpoints().clone();
        let at = Checkpoint::BeforeEditorLoad;
        let hold = points.hold(at);
        let waiter = tokio::task::spawn_blocking({
            let points = points.clone();
            move || points.pass(at)
        });
        td.until(|_| points.waiting(at)).await;
        td.shutdown().await;
        let still_held = points
            .0
            .state
            .lock()
            .points
            .get(&at)
            .is_some_and(|point| point.held);
        drop(hold);
        assert!(!still_held, "shutdown left the worker held");
        assert_eq!(waiter.await.unwrap(), Ok(()));
    }

    #[test]
    fn unwinding_releases_the_held_checkpoint() {
        let points = Checkpoints::default();
        let at = Checkpoint::BeforeEditorLoad;
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _hold = points.hold(at);
            panic!("fixture assertion failed");
        }));
        assert!(result.is_err());
        assert!(!points.0.state.lock().points[&at].held);
    }
}
