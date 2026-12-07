//! The Bluetooth keyboard on the Device page. A worker orders commands and polls, and the Device
//! actor runs the link requests.
use super::{
    BluetoothBond, BluetoothError, BluetoothStack, Carrier, DeviceBluetooth, DeviceError, DeviceId,
    FirmwareChannel, Operations,
};
use crate::features::firmware::Firmware;
use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{self, Instant},
};

const POLL_INTERVAL: Duration = Duration::from_secs(1);
const MAX_POLL_FAILURES: u8 = 3;
const MAX_READ_RETRY: Duration = Duration::from_secs(30);
// The Firmware's TD_BLE_BONDS_MAX. A valid link reply supplies its own limit.
const DEFAULT_HOSTS_MAX: u32 = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BluetoothProblem {
    UsbOnly,
    NeedsFirmware,
    ReadFailed,
    Other(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BluetoothPairingWindow {
    #[default]
    Closed,
    Open,
    /// The countdown reached zero.
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BluetoothView {
    pub shown: bool,
    /// The stored setting, which can stay on if the Bluetooth stack fails.
    pub enabled: bool,
    /// The current stack state once read.
    pub stack: Option<BluetoothStack>,
    pub hosts: Vec<BluetoothBond>,
    pub hosts_max: u32,
    /// Adding a host requires forgetting one first.
    pub hosts_full: bool,
    pub pairing_window: BluetoothPairingWindow,
    pub seconds_left: u32,
    /// Whether a passkey is showing on the Device.
    pub showing_passkey: bool,
    pub busy: bool,
    /// The explicit request in progress. Background reads leave this empty.
    pub running: Option<BluetoothCommand>,
    pub problem: Option<BluetoothProblem>,
}

impl Default for BluetoothView {
    fn default() -> Self {
        Self {
            shown: false,
            enabled: false,
            stack: None,
            hosts: Vec::new(),
            hosts_max: DEFAULT_HOSTS_MAX,
            hosts_full: false,
            pairing_window: BluetoothPairingWindow::Closed,
            seconds_left: 0,
            showing_passkey: false,
            busy: false,
            running: None,
            problem: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BluetoothCommand {
    Read,
    SetEnabled(bool),
    OpenPairing,
    ClosePairing,
    Forget(String),
    ForgetAll,
}

struct Request {
    command: BluetoothCommand,
    done: oneshot::Sender<bool>,
}

struct Target {
    operations: Operations,
    id: DeviceId,
    /// Asked on each update, so a bundle change reaches an open session.
    firmware: Firmware,
}

impl Target {
    fn shown(&self) -> bool {
        let device = self.operations.devices.get(&self.id);
        // A Virtual Device has no radio and no Firmware to change.
        if device
            .as_ref()
            .is_some_and(|device| device.carrier == Some(Carrier::Virtual))
        {
            return false;
        }
        self.firmware.carries(FirmwareChannel::Radio)
            || device.is_some_and(|device| {
                device
                    .firmware
                    .is_some_and(|firmware| firmware.channel.is_radio())
            })
    }

    async fn run(&self, command: BluetoothCommand) -> Result<DeviceBluetooth, BluetoothError> {
        let operations = &self.operations;
        let id = &self.id;
        match command {
            BluetoothCommand::Read => operations.bluetooth_get(id).await,
            BluetoothCommand::SetEnabled(enabled) => operations.bluetooth_set(id, enabled).await,
            BluetoothCommand::OpenPairing => operations.bluetooth_pairing_open(id).await,
            BluetoothCommand::ClosePairing => operations.bluetooth_pairing_close(id).await,
            BluetoothCommand::Forget(address) => {
                Ok(operations.bluetooth_forget(id, &address).await?.bluetooth)
            }
            BluetoothCommand::ForgetAll => Ok(operations.bluetooth_forget_all(id).await?.bluetooth),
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
    pub(crate) fn new(operations: Operations, id: DeviceId, firmware: Firmware) -> Self {
        let target = Arc::new(Target {
            operations,
            id,
            firmware,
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

    async fn run(&self, command: BluetoothCommand) -> bool {
        let requests = self.inner.requests.get_or_init(|| {
            let (send, receive) = mpsc::channel(1);
            let worker = Worker {
                target: self.inner.target.clone(),
                watch: self.inner.view.clone(),
                pairing_until: None,
                hold_expired: false,
                poll_failures: 0,
                read_retry: None,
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
        self.run(BluetoothCommand::Read).await
    }

    pub async fn set_enabled(&self, enabled: bool) -> bool {
        self.run(BluetoothCommand::SetEnabled(enabled)).await
    }

    pub async fn open_pairing(&self) -> bool {
        self.run(BluetoothCommand::OpenPairing).await
    }

    pub async fn close_pairing(&self) -> bool {
        self.run(BluetoothCommand::ClosePairing).await
    }

    pub async fn forget(&self, address: &str) -> bool {
        self.run(BluetoothCommand::Forget(address.into())).await
    }

    pub async fn forget_all(&self) -> bool {
        self.run(BluetoothCommand::ForgetAll).await
    }
}

struct Worker {
    target: Arc<Target>,
    watch: watch::Sender<BluetoothView>,
    pairing_until: Option<Instant>,
    /// Set during the read made when the window expires, so the view keeps saying Expired.
    hold_expired: bool,
    /// Consecutive failed polls; polling while Starting gives up after MAX_POLL_FAILURES.
    poll_failures: u8,
    read_retry: Option<ReadRetry>,
}

struct ReadRetry {
    at: Instant,
    delay: Duration,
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
        let starting = self.watch.borrow().stack == Some(BluetoothStack::Starting);
        let below_failure_limit = self.poll_failures < MAX_POLL_FAILURES;
        if let Some(until) = self.pairing_until {
            time::sleep_until(until.min(next)).await;
        } else if let Some(retry) = self
            .read_retry
            .as_ref()
            .filter(|_| !starting || below_failure_limit)
        {
            time::sleep_until(retry.at).await;
        } else if starting && below_failure_limit {
            time::sleep_until(next).await;
        } else {
            std::future::pending::<()>().await;
        }
    }

    async fn tick(&mut self) {
        let mut view = self.watch.borrow().clone();
        let before = view.pairing_window;
        self.publish(&mut view);
        if before == BluetoothPairingWindow::Open
            && view.pairing_window == BluetoothPairingWindow::Expired
        {
            self.read_retry = None;
            self.hold_expired = true;
            self.update(BluetoothCommand::Read, true).await;
            self.hold_expired = false;
        } else if self
            .read_retry
            .as_ref()
            .is_none_or(|retry| Instant::now() >= retry.at)
        {
            self.update(BluetoothCommand::Read, true).await;
        }
    }

    async fn update(&mut self, command: BluetoothCommand, poll: bool) -> bool {
        let mut view = self.watch.borrow().clone();
        view.shown = self.target.shown();
        if !view.shown {
            self.pairing_until = None;
            self.read_retry = None;
            self.publish(&mut BluetoothView::default());
            return false;
        }
        if !poll {
            view.busy = true;
            view.running = Some(command.clone());
            view.problem = None;
            self.publish(&mut view);
        }

        let read = matches!(command, BluetoothCommand::Read);
        #[cfg(any(test, feature = "test-hooks"))]
        if !read {
            let checkpoints = self.target.operations.checkpoints.clone();
            // Let the runtime publish the busy view while the test holds the write.
            let _ = tokio::task::spawn_blocking(move || {
                checkpoints.pass(crate::checkpoints::Checkpoint::BeforeBluetoothWrite)
            })
            .await;
        }
        if read && !poll {
            self.read_retry = None;
        }
        let result = self.target.run(command).await;
        view.busy = false;
        view.running = None;
        match result {
            Ok(state) => {
                let retried = self.read_retry.take().is_some();
                if self.poll_failures > 0 || retried {
                    view.problem = None;
                }
                self.poll_failures = 0;
                if state.state == BluetoothStack::Failed {
                    view.problem = Some(radio_problem());
                } else if view.problem == Some(radio_problem()) {
                    view.problem = None;
                }
                self.apply_state(&mut view, state);
                self.publish(&mut view);
                true
            }
            Err(error) => {
                self.poll_failures = if poll {
                    self.poll_failures.saturating_add(1)
                } else {
                    0
                };
                if let Some(state) = error.state() {
                    self.apply_state(&mut view, state.clone());
                    self.read_retry = None;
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
                    self.read_retry = None;
                    view = BluetoothView {
                        shown: true,
                        ..BluetoothView::default()
                    };
                }
                view.problem = Some(if read && retryable_read(&error) {
                    let delay = self
                        .read_retry
                        .as_ref()
                        .map_or(POLL_INTERVAL, |retry| (retry.delay * 2).min(MAX_READ_RETRY));
                    self.read_retry = Some(ReadRetry {
                        at: Instant::now() + delay,
                        delay,
                    });
                    BluetoothProblem::ReadFailed
                } else {
                    if read {
                        self.read_retry = None;
                    }
                    problem(&error)
                });
                self.publish(&mut view);
                false
            }
        }
    }

    fn apply_state(&mut self, view: &mut BluetoothView, state: DeviceBluetooth) {
        // Each reply reanchors the countdown to the Device's remaining time.
        self.pairing_until = state
            .pairing
            .then(|| Instant::now() + Duration::from_millis(state.pairing_ms.into()));
        view.pairing_window = if state.pairing {
            BluetoothPairingWindow::Open
        } else if self.hold_expired {
            BluetoothPairingWindow::Expired
        } else {
            BluetoothPairingWindow::Closed
        };
        view.enabled = state.enabled;
        view.stack = Some(state.state);
        view.hosts = state.bonds;
        view.hosts_max = state.bonds_max;
        view.hosts_full = view.hosts.len() >= view.hosts_max as usize;
        view.showing_passkey = state.passkey;
    }

    fn publish(&mut self, view: &mut BluetoothView) {
        let remaining = self.pairing_until.map_or(Duration::ZERO, |until| {
            until.saturating_duration_since(Instant::now())
        });
        view.seconds_left = remaining.as_nanos().div_ceil(1_000_000_000) as u32;
        if remaining.is_zero() && self.pairing_until.is_some() {
            self.pairing_until = None;
            view.pairing_window = BluetoothPairingWindow::Expired;
        }
        if view.pairing_window != BluetoothPairingWindow::Open {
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

fn retryable_read(error: &BluetoothError) -> bool {
    matches!(
        error,
        BluetoothError::Device(
            DeviceError::Timeout | DeviceError::Link { .. } | DeviceError::UnknownOutcome { .. }
        )
    )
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
