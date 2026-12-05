//! The Bluetooth keyboard on the Device page. A worker orders commands and polls, and the Device
//! actor runs the link requests.
use super::{
    BluetoothBond, BluetoothError, BluetoothStack, DeviceBluetooth, DeviceError, DeviceId,
    Operations,
};
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{self, Instant},
};

const POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BluetoothProblem {
    UsbOnly,
    NeedsFirmware,
    Other(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BluetoothView {
    pub shown: bool,
    /// The stored setting, which can stay on if the Bluetooth stack fails.
    pub enabled: bool,
    /// The current stack state once read.
    pub stack: Option<BluetoothStack>,
    pub hosts: Vec<BluetoothBond>,
    pub hosts_max: u32,
    pub pairing_open: bool,
    pub seconds_left: u32,
    /// Whether a passkey is showing on the Device.
    pub showing_passkey: bool,
    pub busy: bool,
    pub problem: Option<BluetoothProblem>,
}

enum Command {
    Read,
    SetEnabled(bool),
    OpenPairing,
    ClosePairing,
    Forget(String),
    ForgetAll,
}

struct Request {
    command: Command,
    done: oneshot::Sender<bool>,
}

struct Target {
    operations: Operations,
    id: DeviceId,
    radio_bundle: bool,
}

impl Target {
    fn shown(&self) -> bool {
        self.radio_bundle
            || self.operations.devices.get(&self.id).is_some_and(|device| {
                device
                    .firmware
                    .is_some_and(|firmware| firmware.channel.is_radio())
            })
    }

    async fn run(&self, command: Command) -> Result<DeviceBluetooth, BluetoothError> {
        let operations = &self.operations;
        let id = &self.id;
        match command {
            Command::Read => operations.bluetooth_get(id).await,
            Command::SetEnabled(enabled) => operations.bluetooth_set(id, enabled).await,
            Command::OpenPairing => operations.bluetooth_pairing_open(id).await,
            Command::ClosePairing => operations.bluetooth_pairing_close(id).await,
            Command::Forget(address) => {
                Ok(operations.bluetooth_forget(id, &address).await?.bluetooth)
            }
            Command::ForgetAll => Ok(operations.bluetooth_forget_all(id).await?.bluetooth),
        }
    }
}

struct Inner {
    target: Arc<Target>,
    view: watch::Sender<BluetoothView>,
    requests: OnceLock<mpsc::Sender<Request>>,
}

/// One open Device page's Bluetooth keyboard. Clones share the view and command queue.
/// Dropping the last clone stops polling, even if a view subscriber still exists.
#[derive(Clone)]
pub struct BluetoothSession {
    inner: Arc<Inner>,
}

impl BluetoothSession {
    pub(crate) fn new(operations: Operations, id: DeviceId, radio_bundle: bool) -> Self {
        let target = Arc::new(Target {
            operations,
            id,
            radio_bundle,
        });
        let view = BluetoothView {
            shown: target.shown(),
            ..BluetoothView::default()
        };
        Self {
            inner: Arc::new(Inner {
                target,
                view: watch::channel(view).0,
                requests: OnceLock::new(),
            }),
        }
    }

    pub fn view(&self) -> BluetoothView {
        self.inner.view.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<BluetoothView> {
        self.inner.view.subscribe()
    }

    async fn run(&self, command: Command) -> bool {
        let requests = self.inner.requests.get_or_init(|| {
            let (send, receive) = mpsc::channel(1);
            let worker = Worker {
                target: self.inner.target.clone(),
                watch: self.inner.view.clone(),
                pairing_until: None,
                poll_failed: false,
            };
            tokio::spawn(worker.run(receive));
            send
        });
        let (done, result) = oneshot::channel();
        requests.send(Request { command, done }).await.is_ok() && result.await.unwrap_or(false)
    }

    /// Reads the keyboard and refreshes visibility. Call on page entry or when the Device changes
    /// Carrier, link state or Firmware. Returns true when the Device supplied its state.
    pub async fn load(&self) -> bool {
        self.run(Command::Read).await
    }

    pub async fn set_enabled(&self, enabled: bool) -> bool {
        self.run(Command::SetEnabled(enabled)).await
    }

    pub async fn open_pairing(&self) -> bool {
        self.run(Command::OpenPairing).await
    }

    pub async fn close_pairing(&self) -> bool {
        self.run(Command::ClosePairing).await
    }

    pub async fn forget(&self, address: &str) -> bool {
        self.run(Command::Forget(address.into())).await
    }

    pub async fn forget_all(&self) -> bool {
        self.run(Command::ForgetAll).await
    }
}

struct Worker {
    target: Arc<Target>,
    watch: watch::Sender<BluetoothView>,
    pairing_until: Option<Instant>,
    poll_failed: bool,
}

impl Worker {
    async fn run(mut self, mut requests: mpsc::Receiver<Request>) {
        loop {
            let request = tokio::select! {
                biased;
                request = requests.recv() => request,
                () = self.wait_for_poll() => {
                    self.tick().await;
                    continue;
                }
            };
            let Some(Request { command, done }) = request else {
                break;
            };
            let succeeded = self.update(command, false).await;
            let _ = done.send(succeeded);
        }
    }

    async fn wait_for_poll(&self) {
        let next = Instant::now() + POLL_INTERVAL;
        if let Some(until) = self.pairing_until {
            time::sleep_until(until.min(next)).await;
        } else if !self.poll_failed && self.watch.borrow().stack == Some(BluetoothStack::Starting) {
            time::sleep_until(next).await;
        } else {
            std::future::pending::<()>().await;
        }
    }

    async fn tick(&mut self) {
        let mut view = self.watch.borrow().clone();
        let pairing_was_open = view.pairing_open;
        self.publish(&mut view);
        if !pairing_was_open || view.pairing_open {
            self.update(Command::Read, true).await;
        }
    }

    async fn update(&mut self, command: Command, poll: bool) -> bool {
        let mut view = self.watch.borrow().clone();
        view.shown = self.target.shown();
        if !view.shown {
            self.pairing_until = None;
            self.publish(&mut BluetoothView::default());
            return false;
        }
        if !poll {
            view.busy = true;
            view.problem = None;
            self.publish(&mut view);
        }

        let reset_deadline = !poll && matches!(command, Command::Read | Command::OpenPairing);
        let result = self.target.run(command).await;
        view.busy = false;
        match result {
            Ok(state) => {
                if self.poll_failed {
                    view.problem = None;
                }
                self.poll_failed = false;
                if state.state == BluetoothStack::Failed {
                    view.problem = Some(radio_problem());
                }
                self.apply_state(&mut view, state, reset_deadline);
                self.publish(&mut view);
                true
            }
            Err(error) => {
                self.poll_failed = poll;
                if let Some(state) = error.state() {
                    self.apply_state(&mut view, state.clone(), false);
                }
                if matches!(
                    error,
                    BluetoothError::Device(
                        DeviceError::UsbOnly
                            | DeviceError::NeedsFirmware { .. }
                            | DeviceError::NotFound
                            | DeviceError::NotConnected { .. }
                    )
                ) {
                    self.pairing_until = None;
                    view = BluetoothView {
                        shown: true,
                        ..BluetoothView::default()
                    };
                }
                view.problem = Some(problem(&error));
                self.publish(&mut view);
                false
            }
        }
    }

    fn apply_state(
        &mut self,
        view: &mut BluetoothView,
        state: DeviceBluetooth,
        reset_deadline: bool,
    ) {
        self.pairing_until = if state.pairing && state.pairing_ms > 0 {
            let until = Instant::now() + Duration::from_millis(state.pairing_ms.into());
            // Only an explicit refresh or open starts a fresh countdown for an already observed window.
            Some(
                self.pairing_until
                    .filter(|_| !reset_deadline)
                    .map_or(until, |old| old.min(until)),
            )
        } else {
            None
        };
        view.enabled = state.enabled;
        view.stack = Some(state.state);
        view.hosts = state.bonds;
        view.hosts_max = state.bonds_max;
        view.showing_passkey = state.passkey;
    }

    fn publish(&mut self, view: &mut BluetoothView) {
        let remaining = self.pairing_until.map_or(Duration::ZERO, |until| {
            until.saturating_duration_since(Instant::now())
        });
        view.pairing_open = !remaining.is_zero();
        view.seconds_left = remaining.as_nanos().div_ceil(1_000_000_000) as u32;
        if !view.pairing_open {
            self.pairing_until = None;
            view.showing_passkey = false;
        }
        self.watch.send_if_modified(|current| {
            if *current == *view {
                return false;
            }
            current.clone_from(view);
            true
        });
    }
}

fn radio_problem() -> BluetoothProblem {
    BluetoothProblem::Other("Bluetooth didn't start. Restart the Device to try again.".into())
}

fn problem(error: &BluetoothError) -> BluetoothProblem {
    let text = match error {
        BluetoothError::Device(DeviceError::NeedsFirmware { .. }) => {
            return BluetoothProblem::NeedsFirmware;
        }
        BluetoothError::Device(DeviceError::UsbOnly) => return BluetoothProblem::UsbOnly,
        BluetoothError::Device(DeviceError::Common(_)) => "That keyboard host address is invalid.",
        BluetoothError::Device(DeviceError::UnknownOutcome { .. }) => {
            "The Device didn't answer. The change may have gone through."
        }
        BluetoothError::Device(_) => {
            "Couldn't reach the Device. Check the USB cable and try again."
        }
        BluetoothError::Radio { .. } => return radio_problem(),
        _ => return BluetoothProblem::Other(error.to_string()),
    };
    BluetoothProblem::Other(text.into())
}
