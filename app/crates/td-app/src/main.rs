//! Open TouchDeck 2.0: the Companion and its native window in one program.
//!
//! Usage: `td-app`, or in a build with the `mock` feature `td-app --mock-devices N` or
//! `td-app --mock KIND,KIND…`, where a KIND is `device`, `gif` (a Device advertising GIF
//! capabilities), `radio` (the radio build, with two paired apps), `v1` (Firmware too old to keep
//! a name), `board` (a New board) or `fresh` (a New board whose Firmware install starts at once,
//! so setup opens). Mock builds accept every
//! Firmware install on their own. `--mock-data worst|empty|one|many` loads a stress-test data set
//! (see `mock_data.rs`); without `--mock` it also picks the Devices.
//! `TOUCHDECK_MOCK_PAGE` selects the startup page (see `App::open_page`; `device:virtual` is the
//! Virtual Device) and `TOUCHDECK_TEXT_SCALE` sets the text size.
//! `TOUCHDECK_SNAPSHOT_DIR` saves the window to `<dir>/<name>` when `<dir>/request` names a file.
//! Use `<dir>/deck-request` or `<dir>/virtual-device.request` for the Virtual Device window.
//! `TOUCHDECK_VIRTUAL_SIZE` (`WIDTHxHEIGHT`) controls the Virtual Device size.
//! `--packaged` marks an installed copy, as Start at sign-in runs it.
//! `TOUCHDECK_APP_DATA_DIR` moves the app data folder, as it does for the Companion.
//!
//! On Windows a notification-area icon keeps the app running after the window closes; its Open
//! item and left-click call `App::opener`, and Quit asks the Companion to stop. Elsewhere there
//! is no tray yet, so closing the window ends the program.
// A release build is a GUI program: Windows opens no console for it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use std::process::ExitCode;
use td_companion::companion::{Companion, Config};

#[cfg(windows)]
mod install_process;
#[cfg(windows)]
mod uninstall;

#[cfg(feature = "mock")]
mod mock_data;

#[cfg(any(test, feature = "mock"))]
fn board_kind(kind: &str) -> td_companion::devices::BoardKind {
    use td_companion::devices::BoardKind;
    match kind {
        "radio" => BoardKind::DeviceRadio,
        "v1" => BoardKind::DeviceV1,
        "board" | "fresh" => BoardKind::Silent,
        _ => BoardKind::Device,
    }
}

#[cfg(any(test, feature = "mock"))]
fn plug_mock_board(ports: &td_companion::devices::MockPorts, serial: &str, kind: &str) {
    use td_companion::devices::BoardKind;

    let board = board_kind(kind);
    if kind == "gif" {
        // Advertise GIF support in the Companion's first handshake.
        ports.board(serial, board).set_gif_capabilities(true);
    } else if board == BoardKind::DeviceRadio {
        let deck = ports.board(serial, board);
        deck.add_net_pairing([0x21; 16], "Laptop");
        deck.add_net_pairing([0x42; 16], "Studio PC");
    }
    ports.plug(serial, board);
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Open TouchDeck: {error}");
            ExitCode::FAILURE
        }
    }
}

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
struct Args {
    /// An installed copy started by the installer or at sign-in.
    packaged: bool,
    /// The mock Devices and boards to plug in, if any.
    mock: Option<Vec<String>>,
    #[cfg(feature = "mock")]
    virtual_device: Option<DisplayArgument>,
    /// The stress-test data set, from `--mock-data`.
    #[cfg(feature = "mock")]
    data: Option<mock_data::MockData>,
}

#[cfg(feature = "mock")]
#[derive(Debug, PartialEq)]
enum DisplayArgument {
    Primary,
    Index(std::num::NonZeroUsize),
}

fn parse(args: &[String]) -> Result<Args, Box<dyn std::error::Error>> {
    #[cfg(not(feature = "mock"))]
    if args.iter().any(|arg| arg == "--virtual-device") {
        return Err("--virtual-device requires a build with the mock feature.".into());
    }
    #[cfg(feature = "mock")]
    if let Some(index) = args.iter().position(|arg| arg == "--mock-data") {
        let (before, flag_and_rest) = args.split_at(index);
        let [set, after @ ..] = &flag_and_rest[1..] else {
            return Err("--mock-data requires worst, empty, one or many.".into());
        };
        let data: mock_data::MockData = set.parse()?;
        let mut parsed = parse(&[before, after].concat())?;
        if parsed.packaged || parsed.data.is_some() {
            return Err("--mock-data cannot be repeated or combined with --packaged.".into());
        }
        parsed.data = Some(data);
        // `--virtual-device` alone plugs nothing in, so the data set picks the Devices.
        if parsed.mock.as_ref().is_none_or(Vec::is_empty) {
            parsed.mock = Some(data.kinds());
        }
        return Ok(parsed);
    }
    #[cfg(feature = "mock")]
    if let Some(index) = args.iter().position(|arg| arg == "--virtual-device") {
        let (before, flag_and_rest) = args.split_at(index);
        let rest = &flag_and_rest[1..];
        if rest.iter().any(|arg| arg == "--virtual-device") {
            return Err("Repeated --virtual-device argument.".into());
        }
        let [display, after @ ..] = rest else {
            return Err("--virtual-device requires a display.".into());
        };
        let display = if display == "primary" {
            DisplayArgument::Primary
        } else {
            DisplayArgument::Index(display.parse().map_err(
                |_| "Use primary or a 1-based monitor index for the Virtual Device display.",
            )?)
        };
        let mut parsed = parse(&[before, after].concat())?;
        if parsed.packaged {
            return Err("--virtual-device cannot be combined with --packaged.".into());
        }
        parsed.virtual_device = Some(display);
        parsed.mock.get_or_insert_with(Vec::new);
        return Ok(parsed);
    }
    match args {
        [] => Ok(Args::default()),
        // Start at sign-in registers this command line (td-companion's startup.rs).
        [flag] if flag == "--packaged" => Ok(Args {
            packaged: true,
            ..Args::default()
        }),
        #[cfg(feature = "mock")]
        [flag, count] if flag == "--mock-devices" => Ok(Args {
            mock: Some(vec!["device".into(); count.parse()?]),
            ..Args::default()
        }),
        #[cfg(feature = "mock")]
        [flag, kinds] if flag == "--mock" => {
            let kinds: Vec<String> = kinds.split(',').map(str::to_owned).collect();
            if let Some(unknown) = kinds
                .iter()
                .find(|k| !["device", "gif", "radio", "v1", "board", "fresh"].contains(&k.as_str()))
            {
                return Err(format!("unknown mock kind {unknown:?}").into());
            }
            Ok(Args {
                mock: Some(kinds),
                ..Args::default()
            })
        }
        _ => Err("unknown argument. Run td-app with no arguments.".into()),
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(windows)]
    if args.as_slice() == ["--uninstall-cleanup"] {
        return Ok(uninstall::run()?);
    }
    let args = parse(&args)?;
    // Before any window or the tray, so both carry the app's identity.
    #[cfg(windows)]
    td_companion::tray::set_app_identity()?;
    let data = td_core::app_dirs::data_dir().ok_or("no app data folder")?;
    #[cfg(windows)]
    let quit_event = {
        // Register before touching app data. Uninstall holds this gate until cleanup finishes.
        let _gate = install_process::gate(1_000)?;
        let event = install_process::register()?;
        if args.mock.is_none()
            && let Err(error) =
                uninstall::migrate(&data, &td_core::app_dirs::Dirs::current().config)
        {
            eprintln!("Open TouchDeck: {error}");
        }
        event
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("companion")
        .build()?;

    let config = match args.mock {
        None => Config::real(data.clone()),
        #[cfg(feature = "mock")]
        Some(_) => {
            let mut config = Config::mock(data.clone());
            // Mock Devices stay in memory, never in a real devices.json.
            config.devices = td_companion::devices::Config::mock(None);
            if let Some(data) = args.data {
                config.icon_packs = Some((data.curated(), Box::new(mock_data::Offline)));
            }
            config
        }
        #[cfg(not(feature = "mock"))]
        Some(_) => unreachable!("only mock builds take --mock-devices"),
    };
    let companion = runtime.block_on(Companion::start(config))?;
    let handle = companion.handle();
    #[cfg(windows)]
    runtime.spawn(install_process::listen(quit_event, handle.clone()));
    #[cfg(feature = "mock")]
    if let Some(display) = args.virtual_device
        && handle.virtual_devices().get().is_none()
    {
        use td_core::settings::VirtualDisplay;
        let devices = handle.virtual_devices();
        let display = match display {
            DisplayArgument::Primary => VirtualDisplay::Primary,
            DisplayArgument::Index(index) => {
                let monitor = devices
                    .list_monitors()?
                    .0
                    .into_iter()
                    .nth(index.get() - 1)
                    .ok_or("No connected monitor has that index.")?;
                VirtualDisplay::Monitor(monitor.id)
            }
        };
        devices.add("Virtual Device", display)?;
    }
    #[cfg(feature = "mock")]
    if let (Some(kinds), Some((ports, _))) = (&args.mock, handle.devices().mock()) {
        use td_companion::features::firmware::ConsentAnswer;
        // TOUCHDECK_NATIVE_APPROVALS keeps the real file picker and consent dialogs, as it does for commands.
        if std::env::var_os("TOUCHDECK_NATIVE_APPROVALS").is_none() {
            handle.firmware().script(vec![ConsentAnswer::Accept; 1024]);
        }
        for (n, kind) in kinds.iter().enumerate() {
            let serial = format!("mock{:04}", n + 1);
            if let Some(data) = args.data
                && matches!(kind.as_str(), "device" | "gif" | "radio")
            {
                // Before the plug, so the first hello already carries the data.
                let deck = ports.board(&serial, board_kind(kind));
                if let Some(name) = data.device_name(n) {
                    deck.set_name(&name);
                }
                if let Some(layout) = data.layout() {
                    deck.seed_layout(td_core::layout::Orientation::Landscape, Some(layout));
                }
            }
            plug_mock_board(ports, &serial, kind);
            if kind == "fresh" {
                let install = td_companion::features::firmware::FirmwareTask::new(
                    handle.clone(),
                    td_companion::features::firmware::Target::NewBoard(
                        td_companion::devices::DeviceId::parse(&serial).expect("a mock serial"),
                    ),
                );
                let devices = handle.devices().clone();
                let id = td_companion::devices::DeviceId::parse(&serial).expect("a mock serial");
                runtime.spawn(async move {
                    // Once the scan has found the board.
                    for _ in 0..100 {
                        if devices.new_boards().iter().any(|b| b.id == id) {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                    }
                    install.start().await;
                });
            }
        }
    }

    #[cfg(feature = "mock")]
    if let Some(data) = args.data {
        let packs = handle.icon_packs();
        for json in data.imports() {
            runtime.block_on(packs.import(json))?;
        }
        if let Some((name, clock)) = data.virtual_device()
            && handle.virtual_devices().get().is_none()
        {
            let devices = handle.virtual_devices();
            // Hidden, so no deck window covers the main window's snapshots.
            let added = devices.add(name, td_core::settings::VirtualDisplay::Floating)?;
            devices.set_hidden(true)?;
            devices.set_clock(&added.id, clock)?;
        }
    }

    #[cfg(feature = "mock")]
    let mock_page = std::env::var("TOUCHDECK_MOCK_PAGE").ok();
    // `device:virtual` names the Virtual Device, whose id is random.
    #[cfg(feature = "mock")]
    let mock_page = match (mock_page, handle.virtual_devices().get()) {
        (Some(page), Some(added)) if page == "device:virtual" => {
            Some(format!("device:{}", added.id))
        }
        (page, _) => page,
    };
    #[cfg(feature = "mock")]
    if let (Some(kinds), Some(serial)) = (
        &args.mock,
        mock_page
            .as_deref()
            .and_then(|page| page.strip_prefix("device:")),
    ) && kinds.iter().enumerate().any(|(n, kind)| {
        matches!(kind.as_str(), "device" | "gif" | "radio" | "v1")
            && serial == format!("mock{:04}", n + 1)
    }) {
        use td_companion::{companion::RecvError, devices::DeviceId};
        // Settings would otherwise return to its list before the mock ports finish discovery.
        let id = DeviceId::parse(serial).expect("a mock serial");
        let mut changes = handle.observe();
        let _ = runtime.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while handle.devices().get(&id).is_none() {
                    if matches!(changes.recv().await, Err(RecvError::Closed)) {
                        break;
                    }
                }
            })
            .await
        });
    }

    // Only Windows starts update checks. Blocking HTTP never runs on the UI/runtime thread.
    #[cfg(windows)]
    let update_worker = {
        let work = handle.clone();
        // A mock run never asks the real release server.
        let mock_run = args.mock.is_some();
        runtime.spawn(async move {
            if mock_run {
                return;
            }
            let mut updater = td_updater::Updater::new(
                td_updater::GitHubClient::default(),
                td_updater::SystemClock::default(),
                semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("package version"),
            );
            // A download still blocked in a read when an earlier run hit the shutdown limit
            // leaves its staging folder behind. td-app takes no single-instance lock, so this
            // assumes no other copy is downloading an update right now.
            updater = match tokio::task::spawn_blocking(move || {
                updater.remove_stale_staging();
                updater
            })
            .await
            {
                Ok(updater) => updater,
                Err(_) => return,
            };
            loop {
                if work.shutdown_requested() {
                    break;
                }
                let poll_handle = work.clone();
                updater = match tokio::task::spawn_blocking(move || {
                    poll_handle.updates().poll(
                        &mut updater,
                        &td_core::app_dirs::Dirs::current(),
                        &|| poll_handle.shutdown_requested(),
                    );
                    updater
                })
                .await
                {
                    Ok(updater) => updater,
                    Err(_) => break,
                };
                tokio::select! {
                    _ = work.stopping() => break,
                    _ = work.updates().check_requested() => {}
                    _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
                }
            }
        })
    };

    // Ctrl+C asks the Companion to stop, which also closes the window.
    let interrupted = handle.clone();
    runtime.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            interrupted.request_shutdown();
        }
    });

    if args.packaged {
        // On by default the first time an installed copy runs, unless Windows already says off.
        let (first, folder) = (handle.clone(), data.clone());
        // `Runtime::spawn_blocking`, not `tokio::task::spawn_blocking`: the main thread is not
        // inside the runtime here, so the free function would panic.
        let initialized = runtime.block_on(runtime.spawn_blocking(move || {
            td_companion::tray::initialize_start_at_sign_in(&first, &folder)
        }))?;
        if let Err(error) = initialized {
            eprintln!("Open TouchDeck: could not set up Start at sign-in: {error}");
        }
    }

    // Kept until the Companion has shut down; dropping it removes the icon within 2 s.
    #[cfg(windows)]
    let mut tray = None;
    let shown = td_app::init_platform()
        .and_then(|()| {
            td_app::App::new(td_app::Options {
                data_dir: data,
                config: td_core::app_dirs::Dirs::current(),
                // The tray brings a hidden window back. Without one, closing the window ends
                // the program.
                close_to_tray: cfg!(windows),
            })
        })
        .and_then(|app| {
            #[cfg(feature = "mock")]
            if let Some(page) = mock_page {
                app.open_page(&page);
            }
            #[cfg(feature = "mock")]
            app.mock_window_size();
            #[cfg(feature = "mock")]
            let _steps = app.mock_steps();
            #[cfg(feature = "mock")]
            let _snapshots =
                std::env::var_os("TOUCHDECK_SNAPSHOT_DIR").map(|dir| app.snapshots(dir.into()));
            #[cfg(windows)]
            {
                let opener = app.opener();
                tray = Some(td_companion::tray::start(
                    &handle,
                    std::sync::Arc::new(move || opener.open()),
                    runtime.handle(),
                ));
            }
            app.run(&handle, runtime.handle())
        });
    handle.request_shutdown();
    runtime.block_on(companion.shutdown());
    #[cfg(windows)]
    drop(tray);
    let shutdown_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    #[cfg(windows)]
    {
        let mut update_worker = update_worker;
        runtime.block_on(async {
            if tokio::time::timeout(
                shutdown_deadline.saturating_duration_since(std::time::Instant::now()),
                &mut update_worker,
            )
            .await
            .is_err()
            {
                update_worker.abort();
            }
        });
    }
    // Joining the cancelled poll and stopping the runtime share the existing limit.
    runtime
        .shutdown_timeout(shutdown_deadline.saturating_duration_since(std::time::Instant::now()));
    Ok(shown?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|arg| arg.to_string()).collect()
    }

    #[test]
    fn no_arguments_and_the_start_at_sign_in_flag_are_accepted() {
        assert_eq!(parse(&[]).unwrap(), Args::default());
        assert_eq!(
            parse(&args(&["--packaged"])).unwrap(),
            Args {
                packaged: true,
                ..Args::default()
            }
        );
        assert!(parse(&args(&["--packaged", "extra"])).is_err());
        assert!(parse(&args(&["--open-in-browser"])).is_err());
    }

    fn negotiate_mock_gif_support(kind: &str) -> bool {
        use std::time::Duration;
        use td_companion::devices::{MockPorts, PortSource};
        use td_link::{Session, SessionConfig};

        let ports = MockPorts::default();
        plug_mock_board(&ports, "mock0001", kind);
        let [port]: [_; 1] = ports.list().try_into().unwrap();
        let (session, _events) =
            Session::open(ports.open(&port.port).unwrap(), SessionConfig::default()).unwrap();
        let identity = session.identity(Duration::from_secs(2)).unwrap();

        identity.capabilities.unwrap().gif_enabled()
    }

    #[test]
    fn the_default_mock_device_does_not_negotiate_gif_support() {
        assert!(!negotiate_mock_gif_support("device"));
    }

    #[test]
    fn the_gif_mock_device_negotiates_gif_tile_support() {
        assert!(negotiate_mock_gif_support("gif"));
    }

    #[cfg(feature = "mock")]
    #[test]
    fn the_mock_flag_accepts_the_gif_kind() {
        let parsed = parse(&args(&["--mock", "device,gif"])).unwrap();
        assert_eq!(parsed.mock, Some(vec!["device".into(), "gif".into()]));
    }

    #[cfg(feature = "mock")]
    #[test]
    fn a_virtual_device_can_run_alongside_mock_boards() {
        for flags in [
            ["--mock-devices", "1", "--virtual-device", "primary"],
            ["--virtual-device", "primary", "--mock-devices", "1"],
        ] {
            let parsed = parse(&args(&flags)).unwrap();
            assert_eq!(parsed.mock, Some(vec!["device".into()]));
            assert_eq!(parsed.virtual_device, Some(DisplayArgument::Primary));
        }
        let standalone = parse(&args(&["--virtual-device", "primary"])).unwrap();
        assert_eq!(standalone.mock, Some(Vec::new()));
        let indexed = parse(&args(&["--virtual-device", "2"])).unwrap();
        assert!(
            matches!(indexed.virtual_device, Some(DisplayArgument::Index(index)) if index.get() == 2)
        );
    }

    #[cfg(feature = "mock")]
    #[test]
    fn virtual_device_argument_errors_distinguish_invalid_invocations() {
        for (flags, message) in [
            (
                &["--virtual-device", "primary", "--virtual-device", "primary"][..],
                "Repeated --virtual-device argument.",
            ),
            (
                &["--packaged", "--virtual-device", "primary"],
                "--virtual-device cannot be combined with --packaged.",
            ),
            (
                &["--virtual-device", "other"],
                "Use primary or a 1-based monitor index for the Virtual Device display.",
            ),
            (
                &["--virtual-device", "0"],
                "Use primary or a 1-based monitor index for the Virtual Device display.",
            ),
            (
                &["--virtual-device"],
                "--virtual-device requires a display.",
            ),
        ] {
            assert_eq!(parse(&args(flags)).unwrap_err().to_string(), message);
        }
    }

    #[cfg(feature = "mock")]
    #[test]
    fn mock_data_picks_the_devices_unless_mock_names_them() {
        use mock_data::MockData;
        let alone = parse(&args(&["--mock-data", "many"])).unwrap();
        assert_eq!(
            (alone.data, alone.mock.map(|m| m.len())),
            (Some(MockData::Many), Some(12))
        );
        let empty = parse(&args(&["--mock-data", "empty"])).unwrap();
        assert_eq!(empty.mock, Some(Vec::new()));
        let named = parse(&args(&["--mock", "gif", "--mock-data", "worst"])).unwrap();
        assert_eq!(
            (named.data, named.mock),
            (Some(MockData::Worst), Some(vec!["gif".into()]))
        );
        let with_virtual = parse(&args(&[
            "--virtual-device",
            "primary",
            "--mock-data",
            "one",
        ]))
        .unwrap();
        assert_eq!(with_virtual.mock, Some(vec!["device".into()]));
        for flags in [
            &["--mock-data"][..],
            &["--mock-data", "huge"],
            &["--mock-data", "one", "--mock-data", "one"],
            &["--packaged", "--mock-data", "one"],
        ] {
            assert!(parse(&args(flags)).is_err(), "{flags:?}");
        }
    }

    #[cfg(not(feature = "mock"))]
    #[test]
    fn a_release_build_rejects_mock_data_like_mock_devices() {
        for flags in [["--mock-data", "worst"], ["--mock-devices", "2"]] {
            assert_eq!(
                parse(&args(&flags)).unwrap_err().to_string(),
                "unknown argument. Run td-app with no arguments."
            );
        }
    }

    #[cfg(not(feature = "mock"))]
    #[test]
    fn a_release_build_explains_that_virtual_device_requires_mock() {
        let error = parse(&args(&["--virtual-device", "primary"])).unwrap_err();
        assert_eq!(
            error.to_string(),
            "--virtual-device requires a build with the mock feature."
        );
    }
}
