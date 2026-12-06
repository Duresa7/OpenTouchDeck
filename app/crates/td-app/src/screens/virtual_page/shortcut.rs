use super::{ShortcutAction, ShortcutView};
use td_companion::{
    companion::Handle,
    devices::{ShortcutStatus, VirtualDevices},
};
use td_core::settings::{Shortcut, ShortcutError};
use tokio::sync::{mpsc, watch};

const IN_USE: &str = "Shortcut in use by another app";

pub(super) fn record_key(
    text: &str,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
) -> Result<Shortcut, ShortcutError> {
    #[cfg(windows)]
    return Shortcut::from_key_event_with_layout(text, ctrl, alt, shift, meta, |key| {
        let key = u16::try_from(u32::from(key)).ok()?;
        // SAFETY: VkKeyScanW reads the layout of this UI thread and takes a UTF-16 code unit.
        let result = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW(key) };
        (result != -1).then(|| result.to_le_bytes()[0])
    });
    #[cfg(not(windows))]
    Shortcut::from_key_event(text, ctrl, alt, shift, meta)
}

#[derive(Default, PartialEq, Eq)]
enum Recording {
    #[default]
    Idle,
    Suspending,
    Active,
}

#[derive(Default)]
struct Row {
    recording: Recording,
    error: String,
}

impl Row {
    fn start(&mut self) {
        self.recording = Recording::Suspending;
        self.error.clear();
    }

    fn reset(&mut self) {
        self.recording = Recording::Idle;
        self.error.clear();
    }

    fn publish(&mut self, shortcut: Shortcut, status: ShortcutStatus) -> ShortcutView {
        if self.recording == Recording::Suspending && status == ShortcutStatus::Suspended {
            self.recording = Recording::Active;
        }
        let error = if self.error.is_empty()
            && self.recording == Recording::Idle
            && status == ShortcutStatus::InUse
        {
            IN_USE.to_owned()
        } else {
            self.error.clone()
        };
        ShortcutView {
            text: shortcut.to_string(),
            error,
            recording: self.recording == Recording::Active,
        }
    }

    fn recorded(&mut self, result: Result<Shortcut, ShortcutError>) -> Option<Shortcut> {
        if self.recording != Recording::Active {
            return None;
        }
        match result {
            Ok(shortcut) => Some(shortcut),
            Err(error) => {
                self.error = error.to_string();
                None
            }
        }
    }
}

// A dropped screen or a replaced binding must leave the saved shortcut available.
struct ResumeOnDrop<'a>(&'a VirtualDevices);

impl Drop for ResumeOnDrop<'_> {
    fn drop(&mut self) {
        self.0.resume_shortcut();
    }
}

pub(super) async fn run(
    handle: Handle,
    view: watch::Sender<ShortcutView>,
    mut requests: mpsc::Receiver<(u64, ShortcutAction)>,
    mut cancelled: watch::Receiver<u64>,
) {
    let devices = handle.virtual_devices();
    let _resume = ResumeOnDrop(devices);
    let mut status = devices.observe_shortcut_status();
    let mut row = Row::default();
    loop {
        let registration = *status.borrow_and_update();
        let next = row.publish(devices.shortcut(), registration);
        view.send_if_modified(|current| {
            if *current == next {
                return false;
            }
            *current = next;
            true
        });

        tokio::select! {
            biased;
            changed = cancelled.changed() => {
                if changed.is_err() {
                    return;
                }
                devices.resume_shortcut();
                row.reset();
            }
            updated = status.changed() => {
                if updated.is_err() {
                    return;
                }
            }
            request = requests.recv() => {
                let Some((generation, request)) = request else { return };
                // A page change can abandon a Change that is still in the bounded queue.
                if generation != *cancelled.borrow() {
                    continue;
                }
                let shortcut = match request {
                    ShortcutAction::Change => {
                        if row.recording == Recording::Idle {
                            row.start();
                            devices.suspend_shortcut();
                        }
                        continue;
                    }
                    ShortcutAction::Cancel => {
                        devices.resume_shortcut();
                        row.reset();
                        continue;
                    }
                    ShortcutAction::Reset => None,
                    ShortcutAction::Recorded(result) => {
                        let Some(shortcut) = row.recorded(result) else {
                            continue;
                        };
                        Some(shortcut)
                    }
                };

                let handle = handle.clone();
                match tokio::task::spawn_blocking(move || match shortcut {
                    Some(shortcut) => handle.virtual_devices().set_shortcut(shortcut),
                    None => handle.virtual_devices().reset_shortcut(),
                })
                .await
                {
                    Ok(Ok(())) => row.reset(),
                    Ok(Err(error)) => row.error = error.to_string(),
                    Err(error) => {
                        eprintln!("Open TouchDeck: shortcut save task failed: {error}");
                        row.error = "Couldn't save the shortcut".into();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recording_waits_for_the_tray_to_release_the_saved_shortcut() {
        let shortcut = Shortcut::default();
        let mut row = Row::default();
        assert_eq!(
            row.publish(shortcut, ShortcutStatus::Registered).text,
            shortcut.to_string()
        );
        row.start();
        assert!(!row.publish(shortcut, ShortcutStatus::Registered).recording);
        let recorded = Shortcut::from_key_event("d", true, true, true, false);
        assert!(row.recorded(recorded).is_none());
        assert!(row.publish(shortcut, ShortcutStatus::Suspended).recording);
        assert_eq!(row.recorded(recorded), Some(shortcut));
    }

    #[test]
    fn a_refused_key_keeps_recording_and_a_conflict_appears_after_recording() {
        let mut row = Row::default();
        let shortcut = Shortcut::default();
        row.start();
        row.publish(shortcut, ShortcutStatus::Suspended);
        assert!(row.recorded(Err(ShortcutError::MissingModifier)).is_none());
        let view = row.publish(shortcut, ShortcutStatus::Suspended);
        assert!(view.recording);
        assert_eq!(view.error, "Add Ctrl, Alt or Win");
        row.reset();
        let view = row.publish(shortcut, ShortcutStatus::InUse);
        assert!(!view.recording);
        assert_eq!(view.error, IN_USE);
        assert!(
            row.publish(shortcut, ShortcutStatus::Registered)
                .error
                .is_empty()
        );
    }
}
