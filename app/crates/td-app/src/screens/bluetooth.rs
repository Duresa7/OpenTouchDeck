//! The Device page's Bluetooth keyboard, fed from its `BluetoothSession`. The session is made when
//! a Device page opens and dropped when it closes, which stops its polling. This module only maps
//! the session's view to the `BluetoothKeyboard` global and sends the block's callbacks back.
use super::{Screens, connected, needs_firmware_text, shown_name, sync, wake};
use crate::{AppWindow, BluetoothKeyboard, BluetoothKeyboardView, KeyboardHost};
use slint::{ComponentHandle, Model, ModelRc, SharedString};
use std::{
    mem::{Discriminant, discriminant},
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use td_companion::devices::{
    BluetoothCommand, BluetoothPairingWindow, BluetoothProblem, BluetoothSession, BluetoothStack,
    BluetoothView, Carrier, DeviceId, DeviceSummary, FirmwareChannel, LinkState, over_usb,
};

/// The open Device page's keyboard session.
pub(super) struct Keyboard {
    id: DeviceId,
    session: BluetoothSession,
    watcher: tokio::task::JoinHandle<()>,
    /// What the last read went with. The session reads again when it changes.
    seen: Option<Seen>,
    /// A forget went through since the page opened or the last Add.
    forgot: Arc<AtomicBool>,
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.watcher.abort();
    }
}

/// The Device's Carrier, link kind and session, and Firmware.
#[derive(PartialEq)]
struct Seen {
    carrier: Option<Carrier>,
    link: (Discriminant<LinkState>, Option<u64>),
    firmware: Option<(String, FirmwareChannel, String)>,
}

impl Seen {
    fn of(device: &DeviceSummary) -> Self {
        let session = match &device.link {
            LinkState::Connected { since_ms, .. } => Some(*since_ms),
            _ => None,
        };
        Self {
            carrier: device.carrier,
            link: (discriminant(&device.link), session),
            firmware: device
                .firmware
                .as_ref()
                .map(|f| (f.version.clone(), f.channel, f.build.clone())),
        }
    }
}

impl Screens {
    pub(super) fn wire_bluetooth(self: &Rc<Self>, ui: &AppWindow) {
        let keyboard = ui.global::<BluetoothKeyboard>();
        keyboard.set_hosts(ModelRc::from(self.models.hosts.clone()));
        on!(self, keyboard, on_set_on, |s, on: bool| {
            if let Some((session, _)) = s.keyboard() {
                // Only Turn off clears the status: Turn on keeps the last Add outcome readable.
                if !on {
                    s.clear_adding_status();
                }
                s.spawn(async move {
                    session.set_enabled(on).await;
                });
            }
        });
        on!(self, keyboard, on_add, |s| {
            if let Some((session, forgot)) = s.keyboard() {
                forgot.store(false, Ordering::Release);
                s.spawn(async move {
                    session.open_pairing().await;
                });
            }
        });
        on!(self, keyboard, on_stop_adding, |s| {
            if let Some((session, _)) = s.keyboard() {
                s.spawn(async move {
                    session.close_pairing().await;
                });
            }
        });
        on!(self, keyboard, on_forget, |s, address: SharedString| {
            if let Some((session, forgot)) = s.keyboard() {
                s.clear_adding_status();
                let address = address.to_string();
                s.spawn(async move {
                    if session.forget(&address).await {
                        forgot.store(true, Ordering::Release);
                        wake();
                    }
                });
            }
        });
        on!(self, keyboard, on_forget_all, |s| {
            if let Some((session, forgot)) = s.keyboard() {
                s.clear_adding_status();
                s.spawn(async move {
                    if session.forget_all().await {
                        forgot.store(true, Ordering::Release);
                        wake();
                    }
                });
            }
        });
    }

    fn keyboard(&self) -> Option<(BluetoothSession, Arc<AtomicBool>)> {
        self.keyboard
            .borrow()
            .as_ref()
            .map(|k| (k.session.clone(), k.forgot.clone()))
    }

    fn clear_adding_status(&self) {
        if let Some(ui) = self.ui.upgrade() {
            let global = ui.global::<BluetoothKeyboard>();
            let mut view = global.get_view();
            if !view.adding_status.is_empty() {
                view.adding_status = SharedString::new();
                global.set_view(view);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn subscribe_bluetooth(
        &self,
    ) -> Option<tokio::sync::watch::Receiver<BluetoothView>> {
        self.keyboard
            .borrow()
            .as_ref()
            .map(|k| k.session.subscribe())
    }

    /// Follows the open physical Device page, or drops the session when none is open.
    pub(crate) fn refresh_bluetooth(&self, ui: &AppWindow, device: Option<&DeviceSummary>) {
        // `device` is the open Device page's, on whichever tab it opened.
        let device = device.filter(|d| d.carrier != Some(Carrier::Virtual));
        let global = ui.global::<BluetoothKeyboard>();
        let mut slot = self.keyboard.borrow_mut();
        if slot
            .as_ref()
            .is_some_and(|k| Some(&k.id) != device.map(|d| &d.id))
        {
            *slot = None;
            global.set_confirming(SharedString::new());
        }
        let Some(device) = device else {
            global.set_view(BluetoothKeyboardView::default());
            sync(&self.models.hosts, Vec::new());
            return;
        };
        let keyboard = slot.get_or_insert_with(|| {
            let session = self.handle.bluetooth_session(&device.id);
            let watcher = self.watch_view(session.subscribe());
            Keyboard {
                id: device.id.clone(),
                session,
                watcher,
                seen: None,
                forgot: Arc::default(),
            }
        });
        let seen = Seen::of(device);
        if keyboard.seen.as_ref() != Some(&seen) {
            keyboard.seen = Some(seen);
            let session = keyboard.session.clone();
            self.spawn(async move {
                session.load().await;
            });
        }
        let view = keyboard.session.view();
        let forgot = keyboard.forgot.load(Ordering::Acquire);
        drop(slot);

        let mut mapped = keyboard_view(
            &view,
            &shown_name(device),
            connected(device),
            over_usb(device),
            forgot,
        );
        if mapped.can_add {
            let previous = global.get_view();
            if !previous.adding {
                mapped.adding_status = previous.adding_status;
            } else if mapped.adding_status.is_empty() {
                mapped.adding_status = if view.hosts.len() > self.models.hosts.row_count() {
                    "A computer or phone was added."
                } else {
                    "Stopped adding."
                }
                .into();
            }
        }
        global.set_view(mapped);
        sync(
            &self.models.hosts,
            view.hosts
                .iter()
                .map(|host| KeyboardHost {
                    address: host.address.as_str().into(),
                    connected: host.connected,
                })
                .collect(),
        );
        // A question about a host that's gone closes.
        let open = match global.get_confirming().as_str() {
            "" => true,
            "all" => !view.hosts.is_empty(),
            address => view.hosts.iter().any(|host| host.address == address),
        };
        if !open {
            global.set_confirming(SharedString::new());
        }
    }
}

/// The block for a session's view of the Device `name`, connected (`live`) over USB or not.
/// `forgot` is true after a forget went through.
pub(crate) fn keyboard_view(
    view: &BluetoothView,
    name: &str,
    live: bool,
    usb: bool,
    forgot: bool,
) -> BluetoothKeyboardView {
    if !view.shown {
        return BluetoothKeyboardView::default();
    }
    if view.problem == Some(BluetoothProblem::NeedsFirmware) {
        return BluetoothKeyboardView {
            shown: true,
            needs: format!("{} See the Firmware tab.", needs_firmware_text(name)).into(),
            ..BluetoothKeyboardView::default()
        };
    }
    let reachable = live && usb && view.problem != Some(BluetoothProblem::UsbOnly);
    let running = reachable && view.stack == Some(BluetoothStack::On);
    let editable = reachable && !view.busy && view.stack.is_some();
    let adding = reachable && view.pairing_window == BluetoothPairingWindow::Open;
    let off = || format!("Off. Turn it on to type on a computer or phone with {name}.");
    let read_error = || format!("Couldn't reach {name}. Check that it's plugged in. Trying again…");
    let progress = match view.running {
        Some(BluetoothCommand::Read) => Some("Reading…"),
        Some(BluetoothCommand::SetEnabled(true)) => Some("Turning on…"),
        Some(BluetoothCommand::SetEnabled(false)) => Some("Turning off…"),
        _ => None,
    };
    let status = if !live {
        format!("Plug in {name} to change its Bluetooth keyboard.")
    } else if !reachable {
        format!("Plug in {name} with a USB cable to change its Bluetooth keyboard.")
    } else if let Some(progress) = progress {
        progress.into()
    } else {
        match view.stack {
            None if view.problem == Some(BluetoothProblem::ReadFailed) => read_error(),
            None => "Reading…".into(),
            Some(_) if !view.enabled => off(),
            Some(BluetoothStack::Off) => off(),
            Some(BluetoothStack::Starting) => "Starting…".into(),
            Some(BluetoothStack::Failed) => {
                format!("Bluetooth didn't start on {name}. Restart {name} to try again.")
            }
            Some(BluetoothStack::On) if adding && view.showing_passkey => {
                format!("{name} shows a 6-digit code. Type it on the computer or phone.")
            }
            Some(BluetoothStack::On) if adding => "Waiting for a computer or phone…".into(),
            Some(BluetoothStack::On) if view.hosts.iter().any(|h| h.connected) => {
                "On. Connected to a computer or phone.".into()
            }
            Some(BluetoothStack::On) if !view.hosts.is_empty() => {
                "On. Waiting for a computer or phone to connect.".into()
            }
            Some(BluetoothStack::On) => {
                format!("On. Add a computer or phone to type with {name}.")
            }
        }
    };
    let problem = match &view.problem {
        Some(BluetoothProblem::ReadFailed) if reachable && view.stack.is_some() => read_error(),
        // A failed start is already the status.
        Some(BluetoothProblem::Other(text))
            if reachable && view.stack != Some(BluetoothStack::Failed) =>
        {
            text.clone()
        }
        _ => String::new(),
    };
    let seconds = view.seconds_left;
    BluetoothKeyboardView {
        shown: true,
        needs: SharedString::new(),
        on: view.enabled,
        switch_enabled: editable,
        status: status.into(),
        problem: problem.into(),
        count: if reachable && view.stack.is_some() {
            format!("{} of {}", view.hosts.len(), view.hosts_max)
        } else {
            String::new()
        }
        .into(),
        can_add: running && !adding,
        add_enabled: editable && !view.hosts_full,
        full: if running && !adding && view.hosts_full {
            format!(
                "{name} keeps {} computers and phones. Forget one to add another.",
                view.hosts_max
            )
        } else {
            String::new()
        }
        .into(),
        adding,
        countdown: if adding {
            format!("{}:{:02}", seconds / 60, seconds % 60)
        } else {
            String::new()
        }
        .into(),
        adding_hint: format!(
            "Open Bluetooth on the computer or phone and choose {name}. {name} shows a 6-digit code; type it on the computer or phone."
        )
        .into(),
        adding_status: match (reachable, view.pairing_window) {
            (true, BluetoothPairingWindow::Expired) => "No computer or phone was added in time.",
            _ => "",
        }
        .into(),
        forget_enabled: editable && running,
        forgetting: match &view.running {
            Some(BluetoothCommand::Forget(address)) => address.as_str().into(),
            _ => SharedString::new(),
        },
        forgetting_all: view.running == Some(BluetoothCommand::ForgetAll),
        forgot: if forgot && reachable {
            format!(
                "To add that computer or phone again, first remove {name} in its Bluetooth settings. Windows: Settings > Bluetooth & devices, then Remove device. Linux: the Bluetooth settings, or bluetoothctl remove."
            )
        } else {
            String::new()
        }
        .into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use td_companion::devices::{BluetoothBond, LostReason};

    // Documentation-only addresses from RFC 7042.

    fn on(hosts: usize) -> BluetoothView {
        BluetoothView {
            shown: true,
            enabled: true,
            stack: Some(BluetoothStack::On),
            hosts: (0..hosts)
                .map(|i| BluetoothBond {
                    address: format!("00:00:5e:00:53:0{}", i + 1),
                    random: false,
                    connected: i == 0,
                })
                .collect(),
            hosts_full: hosts >= 4,
            ..BluetoothView::default()
        }
    }

    #[test]
    fn a_hidden_session_hides_the_block() {
        let view = keyboard_view(&BluetoothView::default(), "Desk", true, true, false);
        assert_eq!(view, BluetoothKeyboardView::default());
        assert!(!view.shown);
    }

    #[test]
    fn usb_only_says_to_plug_in_and_locks_every_control() {
        let over_wifi = keyboard_view(&on(1), "Desk", true, false, true);
        let refused = keyboard_view(
            &BluetoothView {
                shown: true,
                problem: Some(BluetoothProblem::UsbOnly),
                ..BluetoothView::default()
            },
            "Desk",
            true,
            true,
            false,
        );
        for view in [over_wifi, refused] {
            assert!(view.shown);
            assert_eq!(
                view.status,
                "Plug in Desk with a USB cable to change its Bluetooth keyboard."
            );
            assert!(!view.switch_enabled && !view.can_add && !view.forget_enabled);
            assert_eq!((view.count.as_str(), view.problem.as_str()), ("", ""));
            assert_eq!(view.forgot, "");
        }
        let offline = keyboard_view(&on(1), "Desk", false, false, false);
        assert_eq!(
            offline.status,
            "Plug in Desk to change its Bluetooth keyboard."
        );
        assert!(!offline.switch_enabled);
    }

    #[test]
    fn older_firmware_points_to_the_firmware_section() {
        let view = keyboard_view(
            &BluetoothView {
                shown: true,
                problem: Some(BluetoothProblem::NeedsFirmware),
                ..BluetoothView::default()
            },
            "Desk",
            true,
            true,
            false,
        );
        assert_eq!(
            view.needs,
            "Desk's Firmware can't change this yet. See the Firmware tab."
        );
        assert!(!view.switch_enabled);
    }

    #[test]
    fn the_stack_state_is_said_in_words() {
        let status = |view: BluetoothView| keyboard_view(&view, "Desk", true, true, false).status;
        assert_eq!(
            status(BluetoothView {
                shown: true,
                ..BluetoothView::default()
            }),
            "Reading…"
        );
        let mut off = on(0);
        off.enabled = false;
        off.stack = Some(BluetoothStack::Off);
        assert_eq!(
            status(off),
            "Off. Turn it on to type on a computer or phone with Desk."
        );
        let mut starting = on(0);
        starting.stack = Some(BluetoothStack::Starting);
        assert_eq!(status(starting), "Starting…");
        assert_eq!(
            status(on(0)),
            "On. Add a computer or phone to type with Desk."
        );
        assert_eq!(status(on(2)), "On. Connected to a computer or phone.");

        let mut failed = on(0);
        failed.stack = Some(BluetoothStack::Failed);
        failed.problem = Some(BluetoothProblem::Other("Bluetooth didn't start.".into()));
        let failed = keyboard_view(&failed, "Desk", true, true, false);
        assert_eq!(
            failed.status,
            "Bluetooth didn't start on Desk. Restart Desk to try again."
        );
        assert_eq!(failed.problem, "", "said once, as the status");

        let mut other = on(1);
        other.problem = Some(BluetoothProblem::Other("The Device didn't answer.".into()));
        assert_eq!(
            keyboard_view(&other, "Desk", true, true, false).problem,
            "The Device didn't answer."
        );
    }

    #[test]
    fn a_failed_first_read_shows_the_connection_error() {
        let view = keyboard_view(
            &BluetoothView {
                shown: true,
                problem: Some(BluetoothProblem::ReadFailed),
                ..BluetoothView::default()
            },
            "Desk",
            true,
            true,
            false,
        );
        assert_eq!(
            view.status,
            "Couldn't reach Desk. Check that it's plugged in. Trying again…"
        );
        assert_eq!(view.problem, "");
        assert!(!view.switch_enabled);
    }

    #[test]
    fn a_failed_read_with_a_known_stack_says_it_will_try_again() {
        let mut state = on(1);
        state.problem = Some(BluetoothProblem::ReadFailed);
        let view = keyboard_view(&state, "Desk", true, true, false);
        assert_eq!(view.status, "On. Connected to a computer or phone.");
        assert_eq!(
            view.problem,
            "Couldn't reach Desk. Check that it's plugged in. Trying again…"
        );
    }

    #[test]
    fn retry_details_on_a_lost_link_do_not_invalidate_the_last_read() {
        let lost = |at_ms, detail: &str| LinkState::Lost {
            reason: LostReason::Timeout,
            detail: detail.into(),
            at_ms,
        };
        let mut device = crate::home::tests::device("mock0001", None, lost(1, "Read timed out"));
        let seen = Seen::of(&device);
        device.link = lost(2, "Still waiting");
        assert!(Seen::of(&device) == seen);
        device.link = LinkState::Offline;
        assert!(Seen::of(&device) != seen);
    }

    // The read this triggers is checked on the open page by
    // `screens_tests::bluetooth::a_replacement_usb_link_reloads_the_open_page`.
    #[test]
    fn a_new_connected_session_changes_what_was_seen() {
        let connected = |since_ms| LinkState::Connected {
            port: "mock:a".into(),
            since_ms,
            protocol: 2,
        };
        let mut device = crate::home::tests::device("mock0001", None, connected(1));
        let seen = Seen::of(&device);
        device.link = connected(2);
        assert!(Seen::of(&device) != seen);
    }

    #[test]
    fn the_adding_window_counts_down_in_minutes_and_seconds() {
        let mut adding = on(1);
        adding.pairing_window = BluetoothPairingWindow::Open;
        adding.seconds_left = 102;
        let view = keyboard_view(&adding, "Desk", true, true, false);
        assert!(view.adding && !view.can_add);
        assert_eq!(view.countdown, "1:42");
        assert_eq!(view.status, "Waiting for a computer or phone…");
        adding.showing_passkey = true;
        adding.seconds_left = 7;
        let view = keyboard_view(&adding, "Desk", true, true, false);
        assert_eq!(view.countdown, "0:07");
        assert_eq!(
            view.status,
            "Desk shows a 6-digit code. Type it on the computer or phone."
        );

        adding.pairing_window = BluetoothPairingWindow::Expired;
        adding.seconds_left = 0;
        let view = keyboard_view(&adding, "Desk", true, true, false);
        assert!(!view.adding && view.can_add);
        assert_eq!(
            view.adding_status,
            "No computer or phone was added in time."
        );
    }

    #[test]
    fn a_full_list_disables_add_and_says_why() {
        let view = keyboard_view(&on(4), "Desk", true, true, false);
        assert_eq!(view.count, "4 of 4");
        assert!(view.can_add && !view.add_enabled);
        assert_eq!(
            view.full,
            "Desk keeps 4 computers and phones. Forget one to add another."
        );
        let room = keyboard_view(&on(3), "Desk", true, true, false);
        assert!(room.add_enabled);
        assert_eq!(room.full, "");
    }

    #[test]
    fn busy_locks_the_controls_and_a_forget_says_what_to_do_on_the_host() {
        let mut busy = on(1);
        busy.busy = true;
        let view = keyboard_view(&busy, "Desk", true, true, false);
        assert!(!view.switch_enabled && !view.add_enabled && !view.forget_enabled);
        let view = keyboard_view(&on(1), "Desk", true, true, true);
        assert!(view.forgot.contains("Settings > Bluetooth & devices"));
        assert!(view.forgot.contains("bluetoothctl remove"));
        assert!(view.forget_enabled);
    }
}
