use super::Confirmation;
use std::{
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    time::Duration,
};

const UNSIGNED_TITLE: &str = "Install your own Firmware?";
const INSTALL: &str = "Install";

#[cfg(windows)]
fn powershell(script: &str, text: &str) -> Command {
    use std::os::windows::process::CommandExt;
    let mut command = Command::new("powershell.exe");
    command
        .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script])
        .env("TD_DIALOG_TEXT", text)
        .creation_flags(0x08000000);
    command
}
#[cfg(windows)]
fn native(mut command: Command) -> Result<String, String> {
    let output = command
        .output()
        .map_err(|_| "Could not open the native dialog.".to_string())?;
    if !output.status.success() {
        return Err("The native dialog failed.".into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
pub fn pick() -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        pick_file("Choose Firmware", "Firmware", "tdfw")
    }
    #[cfg(not(windows))]
    {
        // Firmware has always read any unsuccessful exit as a cancel.
        let output = zenity("Choose Firmware", "tdfw")?;
        Ok(output
            .status
            .success()
            .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim())))
    }
}
/// Asks for one `.{extension}` file with the system's file dialog. Blocking: run it off the UI
/// thread. `Ok(None)` when the person cancels; an error when the dialog fails.
pub(crate) fn pick_file(
    title: &str,
    kind: &str,
    extension: &str,
) -> Result<Option<PathBuf>, String> {
    #[cfg(windows)]
    {
        // The words travel in the environment, never inside the script.
        let mut command = powershell(
            r#"Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = $env:TD_DIALOG_FILTER; $d.Title = $env:TD_DIALOG_TEXT; if ($d.ShowDialog() -eq 'OK') { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8; [Console]::Write($d.FileName) }; $d.Dispose()"#,
            title,
        );
        command.env(
            "TD_DIALOG_FILTER",
            format!("{kind} (*.{extension})|*.{extension}"),
        );
        let path = native(command)?;
        Ok((!path.is_empty()).then(|| PathBuf::from(path)))
    }
    #[cfg(not(windows))]
    {
        let _ = kind;
        let output = zenity(title, extension)?;
        selection(output.status.code(), &output.stdout)
    }
}
#[cfg(not(windows))]
fn zenity(title: &str, extension: &str) -> Result<Output, String> {
    Command::new("zenity")
        .args([
            "--file-selection".to_owned(),
            format!("--title={title}"),
            format!("--file-filter=*.{extension}"),
        ])
        .output()
        .map_err(|_| "Could not open the native dialog.".to_string())
}
/// What `zenity --file-selection` answered: exit 0 with the chosen path, 1 when the person
/// cancels. Any other exit, or none (killed by a signal), means the dialog failed.
#[cfg_attr(windows, allow(dead_code))]
fn selection(code: Option<i32>, stdout: &[u8]) -> Result<Option<PathBuf>, String> {
    match code {
        Some(0) => {
            let path = String::from_utf8_lossy(stdout).trim().to_owned();
            Ok((!path.is_empty()).then(|| PathBuf::from(path)))
        }
        Some(1) => Ok(None),
        _ => Err("The file dialog failed.".into()),
    }
}
fn wait_or_kill(mut child: Child, closed: &(dyn Fn() -> bool + Sync)) -> Option<Output> {
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return child.wait_with_output().ok(),
            Ok(None) if !closed() => std::thread::sleep(Duration::from_millis(100)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}
pub fn confirm(c: &Confirmation, closed: &(dyn Fn() -> bool + Sync)) -> bool {
    let text = c.text();
    #[cfg(windows)]
    if c.unsigned {
        return windows::confirm_unsigned(&text, closed);
    }
    #[cfg(windows)]
    let mut command = powershell(
        r#"Add-Type -AssemblyName System.Windows.Forms; [Console]::Write([System.Windows.Forms.MessageBox]::Show($env:TD_DIALOG_TEXT, 'Open TouchDeck Firmware', 'YesNo', 'Warning', 'Button2'))"#,
        &text,
    );
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new("zenity");
        command.args(["--question", "--default-cancel", "--text", &text]);
        if c.unsigned {
            command.args([
                "--title",
                UNSIGNED_TITLE,
                "--ok-label",
                INSTALL,
                "--cancel-label",
                "Cancel",
                "--no-markup",
            ]);
        }
        command
    };
    let Ok(child) = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    wait_or_kill(child, closed).is_some_and(|output| {
        output.status.success()
            && (cfg!(not(windows)) || String::from_utf8_lossy(&output.stdout).trim() == "Yes")
    })
}

#[cfg(windows)]
mod windows {
    use super::{INSTALL, UNSIGNED_TITLE};
    use windows_sys::Win32::{
        Foundation::HWND,
        UI::{
            Controls::{
                TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_WARNING_ICON,
                TDCBF_CANCEL_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER,
                TDF_SIZE_TO_CONTENT, TDM_CLICK_BUTTON, TDN_TIMER, TaskDialogIndirect,
            },
            WindowsAndMessaging::{IDCANCEL, IDOK, SendMessageW},
        },
    };

    struct Callback<'a>(&'a (dyn Fn() -> bool + Sync));

    unsafe extern "system" fn callback(
        hwnd: HWND,
        msg: u32,
        _: usize,
        _: isize,
        data: isize,
    ) -> i32 {
        // TaskDialogIndirect calls back while the stack context in confirm_unsigned is alive.
        let context = unsafe { &*(data as *const Callback<'_>) };
        if msg == TDN_TIMER as u32 && (context.0)() {
            unsafe { SendMessageW(hwnd, TDM_CLICK_BUTTON as u32, IDCANCEL as usize, 0) };
        }
        0
    }

    pub(super) fn confirm_unsigned(text: &str, closed: &(dyn Fn() -> bool + Sync)) -> bool {
        let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let title = wide(UNSIGNED_TITLE);
        let content = wide(text);
        let install = wide(INSTALL);
        let button = TASKDIALOG_BUTTON {
            nButtonID: IDOK,
            pszButtonText: install.as_ptr(),
        };
        let context = Callback(closed);
        let config = TASKDIALOGCONFIG {
            cbSize: std::mem::size_of::<TASKDIALOGCONFIG>() as u32,
            dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER | TDF_SIZE_TO_CONTENT,
            dwCommonButtons: TDCBF_CANCEL_BUTTON,
            pszWindowTitle: title.as_ptr(),
            Anonymous1: TASKDIALOGCONFIG_0 {
                pszMainIcon: TD_WARNING_ICON,
            },
            pszContent: content.as_ptr(),
            cButtons: 1,
            pButtons: &button,
            nDefaultButton: IDCANCEL,
            pfCallback: Some(callback),
            lpCallbackData: &context as *const _ as isize,
            ..Default::default()
        };
        let mut selected = IDCANCEL;
        let result = unsafe {
            TaskDialogIndirect(
                &config,
                &mut selected,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        result >= 0 && selected == IDOK && !closed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn sleeper() -> Command {
        #[cfg(windows)]
        let mut command = {
            let mut command = Command::new("powershell.exe");
            command.args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "Start-Sleep 30",
            ]);
            command
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("sleep");
            command.arg("30");
            command
        };
        command.stdout(Stdio::piped());
        command
    }

    #[test]
    fn a_file_dialog_that_fails_is_not_a_cancel() {
        assert_eq!(
            selection(Some(0), b"chosen/pack.json\n"),
            Ok(Some(PathBuf::from("chosen/pack.json")))
        );
        assert_eq!(selection(Some(0), b""), Ok(None));
        assert_eq!(selection(Some(1), b""), Ok(None), "the person cancelled");
        for failed in [Some(-1), Some(5), Some(127), None] {
            assert_eq!(
                selection(failed, b""),
                Err("The file dialog failed.".into()),
                "{failed:?}"
            );
        }
    }

    #[test]
    fn closing_kills_the_dialog_process() {
        let child = sleeper().spawn().unwrap();
        let started = Instant::now();
        let closed = || started.elapsed() > Duration::from_millis(300);
        assert!(wait_or_kill(child, &closed).is_none());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn an_answered_dialog_returns_its_output() {
        #[cfg(windows)]
        let mut command = powershell("[Console]::Write('Yes')", "");
        #[cfg(not(windows))]
        let mut command = {
            let mut command = Command::new("echo");
            command.arg("Yes");
            command
        };
        let child = command.stdout(Stdio::piped()).spawn().unwrap();
        let output = wait_or_kill(child, &|| false).unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "Yes");
    }
}
