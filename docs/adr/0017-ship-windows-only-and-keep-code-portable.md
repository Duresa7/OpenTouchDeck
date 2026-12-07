# Ship Windows only and keep the code portable

Decided 2026-12-07. Amends [ADR 0011](0011-native-windows-app-in-rust-and-slint.md) ("Linux comes next, then macOS").

Open TouchDeck 2.x builds, packages and supports **Windows 11 only**. macOS and Linux support are not planned for 2.x and remain optional possibilities to revisit later. At the same time, the Rust workspace must stay portable so that decision can be revisited without rewriting core logic.

## Decision

- **Only Windows 11 is built, packaged and supported.** Releases ship a Windows 11 x64 MSI from `.github/workflows/release.yml` ([packaging guide](../packaging.md)). Windows 10 users stay on the 1.x releases built from `release/1.x` ([ADR 0012](0012-electron-and-react-leave-main-before-cutover.md)).
- **Platform-specific code stays at the edges.** OS calls live behind `cfg(target_os = ...)` / `cfg(windows)` modules or small edge traits, never mixed into core crates (`td-core`, `td-link`, `td-virtual`). As of 2026-12-07, those edge seams are:
  - **Installer and uninstall cleanup:** `app/installer/OpenTouchDeck.wxs`, `app/crates/td-app/src/bin/td-msi-startup.rs`, `app/crates/td-app/src/uninstall.rs` and `app/crates/td-app/src/install_process.rs`.
  - **Startup and session end:** `app/crates/td-companion/src/startup.rs` and `app/crates/td-app/src/session_end.rs`.
  - **Tray and window appearance:** `app/crates/td-companion/src/tray/`, `app/crates/td-app/src/window.rs` and `app/crates/td-app/src/look/`.
  - **Credentials, monitors, input and OS icons:** `app/crates/td-host/src/credentials/`, `app/crates/td-host/src/monitors/`, `app/crates/td-host/src/input*.rs` and `app/crates/td-host/src/icons*.rs`.
  - **Virtual Device windowing:** `app/crates/td-app/src/virtual_device/` and `app/crates/td-app/src/virtual_device.rs`.
- **Linux CI keeps checking portability.** The `ubuntu-24.04` jobs in `.github/workflows/rust.yml` continue running `cargo fmt --check`, `cargo clippy --workspace -- -D warnings` and `cargo test --workspace` on every Rust PR so cross-platform crates do not rot.
- **macOS and Linux issues are optional and sit in Later.** Existing non-Windows work such as [#442](https://github.com/Duresa7/OpenTouchDeck/issues/442) (Virtual Device on Linux and macOS) and the remaining Linux theme SVG item in [#296](https://github.com/Duresa7/OpenTouchDeck/issues/296) stay open in the [Later milestone](https://github.com/Duresa7/OpenTouchDeck/milestone/4) rather than targeting 2.0.x patch releases.

## Considered options

- **Commit to Windows, Linux and macOS on a 2.x schedule.** Rejected: supporting, packaging and verifying three desktop platforms delays Windows 11 polish and hardware work without active demand on Linux or macOS.
- **Drop Linux CI and write Windows-only code directly in core crates.** Rejected: letting `windows` APIs leak into `td-core`, `td-link` or `td-companion` logic makes any future Linux or macOS port expensive and hides coupling that traits and edge modules keep clean.
- **Ship Windows 11 only while keeping edge seams and Linux CI.** Chosen.

## Consequences

- Contributors do not need to build Linux installers, macOS bundles or Wayland/X11/AppKit Virtual Device backends for 2.x.
- Any new OS dependency (registry, keyring, tray, windowing, key injection, monitor discovery) still goes behind a platform module or trait with a non-Windows stub or backend that passes `ubuntu-24.04` clippy and tests.
- Reversing this decision later requires implementing only the edge backends and packaging, not untangling core Companion or Layout logic.
