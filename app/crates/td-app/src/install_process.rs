//! Per-user shutdown for the installed app. The app exit path is the same as tray Quit.
use std::{
    ffi::OsString,
    io, mem,
    os::windows::{
        ffi::OsStringExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Path, PathBuf},
    ptr,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_KERNEL_OBJECT,
        },
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID,
        SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    System::{Diagnostics::ToolHelp::*, Threading::*},
};

const STOP_TIMEOUT: Duration = Duration::from_secs(20);

fn handle(raw: HANDLE) -> io::Result<OwnedHandle> {
    if raw.is_null() || raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a successful Win32 call transferred ownership of a handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
}

fn last_error_unless(success: i32) -> io::Result<()> {
    if success == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn wide(name: &str) -> Vec<u16> {
    name.encode_utf16().chain(Some(0)).collect()
}

fn user_sid(process: HANDLE) -> io::Result<String> {
    let mut token = ptr::null_mut();
    // SAFETY: the process is open and the output parameter is valid.
    last_error_unless(unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) })?;
    let token = handle(token)?;
    let mut size = 0;
    // SAFETY: use the documented size query followed by an aligned writable buffer.
    unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            ptr::null_mut(),
            0,
            &mut size,
        )
    };
    let mut data = vec![0usize; (size as usize).div_ceil(mem::size_of::<usize>())];
    last_error_unless(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            data.as_mut_ptr().cast(),
            size,
            &mut size,
        )
    })?;
    let user = unsafe { &*data.as_ptr().cast::<TOKEN_USER>() };
    sid_text(user.User.Sid)
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = ptr::null_mut();
    // SAFETY: the SID is valid for the call, and the string is freed with LocalFree.
    last_error_unless(unsafe { ConvertSidToStringSidW(sid, &mut text) })?;
    let value = unsafe { windows::core::PCWSTR::from_raw(text).to_string() };
    unsafe { LocalFree(text.cast()) };
    value.map_err(io::Error::other)
}

/// Creates or opens a Global object that only this user and SYSTEM can open. The name is
/// Global because the impersonated uninstall action runs in session 0. Another account can
/// create the name first, so an object that already existed must be owned by this user.
fn owned_object(
    sid: &str,
    create: impl FnOnce(*const SECURITY_ATTRIBUTES) -> HANDLE,
) -> io::Result<OwnedHandle> {
    let sddl = wide(&format!("O:{sid}D:P(A;;GA;;;{sid})(A;;GA;;;SY)"));
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the SDDL is NUL-terminated, and the descriptor is freed below.
    last_error_unless(unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            ptr::null_mut(),
        )
    })?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let raw = create(&attributes);
    // Read the result before LocalFree can change the thread's last error.
    let created = handle(raw);
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    unsafe { LocalFree(descriptor.cast()) };
    let object = created?;
    if existed && owner(&object)? != sid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Another account holds an Open TouchDeck system object. Restart the PC and try again.",
        ));
    }
    Ok(object)
}

fn owner(object: &OwnedHandle) -> io::Result<String> {
    let mut owner: PSID = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    // SAFETY: the handle is open; the descriptor that owns `owner` is freed after use.
    let status = unsafe {
        GetSecurityInfo(
            object.as_raw_handle(),
            SE_KERNEL_OBJECT,
            OWNER_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let text = sid_text(owner);
    unsafe { LocalFree(descriptor.cast()) };
    text
}

pub struct Gate(OwnedHandle);

impl Drop for Gate {
    fn drop(&mut self) {
        // SAFETY: acquisition and release both run on the app's main thread.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

pub fn gate(wait_ms: u32) -> io::Result<Gate> {
    let sid = user_sid(unsafe { GetCurrentProcess() })?;
    let name = wide(&format!(
        "Global\\io.github.duresa7.touchdeck.install.{sid}"
    ));
    // SAFETY: the name is NUL-terminated and the attributes outlive the call.
    let mutex = owned_object(&sid, |attributes| unsafe {
        CreateMutexW(attributes, 0, name.as_ptr())
    })?;
    match unsafe { WaitForSingleObject(mutex.as_raw_handle(), wait_ms) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Gate(mutex)),
        WAIT_TIMEOUT => Err(io::Error::other(
            "Open TouchDeck is starting or being uninstalled. Try again.",
        )),
        _ => Err(io::Error::last_os_error()),
    }
}

fn event_name(pid: u32) -> Vec<u16> {
    wide(&format!("Global\\io.github.duresa7.touchdeck.quit.{pid}"))
}

pub fn register() -> io::Result<OwnedHandle> {
    let sid = user_sid(unsafe { GetCurrentProcess() })?;
    let name = event_name(std::process::id());
    // SAFETY: the name is NUL-terminated and the attributes outlive the call.
    owned_object(&sid, |attributes| unsafe {
        CreateEventW(attributes, 1, 0, name.as_ptr())
    })
}

/// Another account's process can't be opened or queried. A per-user install never stops it.
fn not_ours(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32)
}

pub async fn listen(event: OwnedHandle, app: td_companion::companion::Handle) {
    loop {
        // SAFETY: event owns an open handle until this task ends.
        if unsafe { WaitForSingleObject(event.as_raw_handle(), 0) } == WAIT_OBJECT_0 {
            app.request_shutdown();
            return;
        }
        tokio::select! {
            _ = app.stopping() => return,
            _ = tokio::time::sleep(Duration::from_millis(100)) => {}
        }
    }
}

fn image(process: &OwnedHandle) -> io::Result<PathBuf> {
    let mut path = vec![0; 32_768];
    let mut len = path.len() as u32;
    // SAFETY: the process handle and output buffer stay valid during the query.
    last_error_unless(unsafe {
        QueryFullProcessImageNameW(process.as_raw_handle(), 0, path.as_mut_ptr(), &mut len)
    })?;
    Ok(OsString::from_wide(&path[..len as usize]).into())
}

/// A running copy of the installed app, opened while it is checked and stopped.
struct Running {
    pid: u32,
    process: OwnedHandle,
}

impl Running {
    fn exited(&self, ms: u32) -> bool {
        // SAFETY: the process handle stays open for this value's lifetime.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), ms) == WAIT_OBJECT_0 }
    }
}

/// Opens `pid` when it is this user's copy of `exe` and still running. Another account's
/// process, one that exited, and one running another program are skipped.
fn installed_copy(pid: u32, exe: &Path, sid: &str) -> io::Result<Option<Running>> {
    // SAFETY: OpenProcess returns an owned handle for a live PID or fails.
    let process = match handle(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
            0,
            pid,
        )
    }) {
        Ok(process) => process,
        Err(error)
            if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) || not_ours(&error) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error),
    };
    let running = Running { pid, process };
    if running.exited(0) {
        return Ok(None);
    }
    match user_sid(running.process.as_raw_handle()) {
        Ok(owner) if owner == sid => {}
        Ok(_) => return Ok(None),
        Err(error) if not_ours(&error) || running.exited(0) => return Ok(None),
        Err(error) => return Err(error),
    }
    match image(&running.process).and_then(|path| path.canonicalize()) {
        Ok(path) if path == exe => Ok(Some(running)),
        Ok(_) => Ok(None),
        Err(_) if running.exited(0) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Asks the app to quit through its quit event, as tray Quit does. A copy still starting up
/// hasn't registered its event yet, so OpenEventW fails with ERROR_FILE_NOT_FOUND.
fn ask_to_quit(pid: u32) -> io::Result<()> {
    let name = event_name(pid);
    // SAFETY: the name is NUL-terminated; the handle is closed when dropped.
    let event = handle(unsafe { OpenEventW(EVENT_MODIFY_STATE, 0, name.as_ptr()) })?;
    last_error_unless(unsafe { SetEvent(event.as_raw_handle()) })
}

fn running_copies(exe: &Path, sid: &str) -> io::Result<Vec<Running>> {
    // SAFETY: the snapshot and PROCESSENTRY32W remain valid during enumeration.
    let snapshot = handle(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) })?;
    let mut entry = PROCESSENTRY32W {
        dwSize: mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = Vec::new();
    last_error_unless(unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) })?;
    loop {
        let end = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = OsString::from_wide(&entry.szExeFile[..end]);
        if entry.th32ProcessID != std::process::id()
            && exe
                .file_name()
                .is_some_and(|file| file.eq_ignore_ascii_case(&name))
            && let Some(running) = installed_copy(entry.th32ProcessID, exe, sid)?
        {
            found.push(running);
        }
        if unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                Ok(found)
            } else {
                Err(error)
            };
        }
    }
}

/// Stops every running copy of the installed app for this user. Each is asked to quit first,
/// all before any wait, and gets `STOP_TIMEOUT` to save and exit. A copy still running then is
/// ended, as Windows Installer ends programs that hold files during a silent removal. Only a
/// copy that can't be ended stops the uninstall.
pub fn stop_installed(trace: &mut dyn FnMut(String)) -> io::Result<()> {
    let exe = std::env::current_exe()?.canonicalize()?;
    let sid = user_sid(unsafe { GetCurrentProcess() })?;
    let running = running_copies(&exe, &sid)?;
    trace(format!("{} running copies", running.len()));
    for copy in &running {
        // A copy that can't be asked is ended after the wait, so the error is only traced.
        match ask_to_quit(copy.pid) {
            Ok(()) => trace(format!("pid {}: asked to quit", copy.pid)),
            Err(error) => trace(format!("pid {}: couldn't ask to quit: {error}", copy.pid)),
        }
    }
    let deadline = Instant::now() + STOP_TIMEOUT;
    for copy in &running {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u32;
        if copy.exited(left) {
            trace(format!("pid {}: quit", copy.pid));
            continue;
        }
        // SAFETY: the handle was opened with PROCESS_TERMINATE and is still open.
        last_error_unless(unsafe { TerminateProcess(copy.process.as_raw_handle(), 1) })?;
        if !copy.exited(5_000) {
            return Err(io::Error::other(
                "Couldn't close Open TouchDeck. Quit it from the tray and retry uninstalling.",
            ));
        }
        trace(format!(
            "pid {}: ended after {} s",
            copy.pid,
            STOP_TIMEOUT.as_secs()
        ));
    }
    Ok(())
}
