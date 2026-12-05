use super::{
    Debouncer, Monitor, MonitorError, MonitorId, MonitorSnapshot, MonitorSource, Orientation,
    RectPx, WatchGuard,
};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{Arc, Condvar, Mutex, Weak},
    thread,
    time::Instant,
};
use windows_sys::Win32::{
    Devices::{
        DeviceAndDriverInstallation::{
            CM_NOTIFY_ACTION, CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL,
            CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER,
            CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE, CM_Register_Notification,
            CM_Unregister_Notification, CR_SUCCESS, HCMNOTIFICATION,
        },
        Display::{
            DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_MODE_INFO, DISPLAYCONFIG_PATH_INFO,
            DISPLAYCONFIG_ROTATION_IDENTITY, DISPLAYCONFIG_ROTATION_ROTATE90,
            DISPLAYCONFIG_ROTATION_ROTATE180, DISPLAYCONFIG_ROTATION_ROTATE270,
            DISPLAYCONFIG_SOURCE_DEVICE_NAME, DISPLAYCONFIG_TARGET_DEVICE_NAME,
            DisplayConfigGetDeviceInfo, GUID_DEVINTERFACE_MONITOR, GetDisplayConfigBufferSizes,
            QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
        },
    },
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, GetLastError, LPARAM, RECT},
    Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW},
    UI::{
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        WindowsAndMessaging::MONITORINFOF_PRIMARY,
    },
};

/// A monitor source for a PerMonitorV2 desktop process, as declared in td-app's manifest.
#[derive(Clone, Default)]
pub struct PlatformMonitorSource {
    watches: Arc<Mutex<Vec<Weak<WatchSignal>>>>,
}

impl PlatformMonitorSource {
    /// Forward `WM_DISPLAYCHANGE` from a top-level window to this source or one of its clones.
    /// It queues a refresh through the same debouncer as monitor hot-plug.
    pub fn notify_display_change(&self) {
        self.watches.lock().unwrap().retain(|watch| {
            if let Some(signal) = watch.upgrade() {
                signal.notify();
                true
            } else {
                false
            }
        });
    }
}

impl MonitorSource for PlatformMonitorSource {
    fn notify_display_change(&self) {
        PlatformMonitorSource::notify_display_change(self);
    }

    fn snapshot(&self) -> Result<MonitorSnapshot, MonitorError> {
        let paths = active_paths()?;
        let desktop = desktop_monitors()?;
        collect_snapshot(&paths, |path, ordinal| monitor_for(path, &desktop, ordinal))
    }

    fn watch(&self, on_change: Box<dyn Fn() + Send + Sync>) -> Result<WatchGuard, MonitorError> {
        let signal = Arc::new(WatchSignal::new());
        let registration = HotPlugRegistration::new(&signal)?;
        let worker_signal = signal.clone();
        let worker = thread::Builder::new()
            .name("monitor-watch".into())
            .spawn(move || {
                while worker_signal.wait_for_change() {
                    on_change();
                }
            })
            .map_err(MonitorError::StartWatcher)?;
        let mut watches = self.watches.lock().unwrap();
        watches.retain(|watch| watch.strong_count() != 0);
        watches.push(Arc::downgrade(&signal));
        Ok(WatchGuard::new(move || {
            signal.stop();
            drop(registration);
            // A callback is allowed to drop its own guard.
            if worker.thread().id() != thread::current().id() {
                let _ = worker.join();
            }
        }))
    }
}

pub(super) fn collect_snapshot<P>(
    paths: impl IntoIterator<Item = P>,
    mut read_path: impl FnMut(P, usize) -> Result<Option<Monitor>, MonitorError>,
) -> Result<MonitorSnapshot, MonitorError> {
    let mut monitors = Vec::new();
    let mut first_error = None;
    for path in paths {
        match read_path(path, monitors.len() + 1) {
            Ok(Some(monitor)) => monitors.push(monitor),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }
    if monitors.is_empty()
        && let Some(error) = first_error
    {
        return Err(error);
    }
    Ok(MonitorSnapshot(monitors))
}

fn monitor_for(
    path: &DISPLAYCONFIG_PATH_INFO,
    desktop: &[(HMONITOR, MONITORINFOEXW)],
    ordinal: usize,
) -> Result<Option<Monitor>, MonitorError> {
    if path.targetInfo.targetAvailable == 0 {
        return Ok(None);
    }
    let source = source_name(path)?;
    let Some((handle, info)) = desktop
        .iter()
        .find(|(_, info)| wide_text(&info.szDevice).eq_ignore_ascii_case(&source))
    else {
        return Ok(None);
    };
    let target = target_name(path)?;
    let id = wide_text(&target.monitorDevicePath);
    if id.is_empty() {
        return Ok(None);
    }
    Ok(Some(Monitor {
        id: MonitorId::new(id),
        friendly_name: friendly_name(&target, &source, ordinal),
        gdi_name: wide_text(&info.szDevice),
        bounds_px: rect_px(info.monitorInfo.rcMonitor),
        work_px: rect_px(info.monitorInfo.rcWork),
        scale: scale_for(*handle)?,
        orientation: match path.targetInfo.rotation {
            DISPLAYCONFIG_ROTATION_IDENTITY => Orientation::Deg0,
            DISPLAYCONFIG_ROTATION_ROTATE90 => Orientation::Deg90,
            DISPLAYCONFIG_ROTATION_ROTATE180 => Orientation::Deg180,
            DISPLAYCONFIG_ROTATION_ROTATE270 => Orientation::Deg270,
            _ => Orientation::Unknown,
        },
        primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
    }))
}

fn active_paths() -> Result<Vec<DISPLAYCONFIG_PATH_INFO>, MonitorError> {
    // The topology can grow between sizing the arrays and querying it.
    for _ in 0..4 {
        let (mut path_count, mut mode_count) = (0, 0);
        // SAFETY: both counts are writable and the query flag matches the next call.
        let status = unsafe {
            GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
        };
        check_status("GetDisplayConfigBufferSizes", status)?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        // SAFETY: both buffers are writable for their supplied lengths. This flag
        // requires a null topology pointer.
        let status = unsafe {
            QueryDisplayConfig(
                QDC_ONLY_ACTIVE_PATHS,
                &mut path_count,
                paths.as_mut_ptr(),
                &mut mode_count,
                modes.as_mut_ptr(),
                null_mut(),
            )
        };
        if status == ERROR_INSUFFICIENT_BUFFER {
            continue;
        }
        check_status("QueryDisplayConfig", status)?;
        paths.truncate(path_count as usize);
        return Ok(paths);
    }
    Err(platform_error(
        "QueryDisplayConfig",
        ERROR_INSUFFICIENT_BUFFER,
    ))
}

fn source_name(path: &DISPLAYCONFIG_PATH_INFO) -> Result<String, MonitorError> {
    let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
            size: size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
            adapterId: path.sourceInfo.adapterId,
            id: path.sourceInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: the C-layout packet starts with its header, whose type and size
    // tell Windows which packet it can fill.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut source).cast()) };
    check_status("DisplayConfigGetDeviceInfo (source name)", status)?;
    Ok(wide_text(&source.viewGdiDeviceName))
}

fn target_name(
    path: &DISPLAYCONFIG_PATH_INFO,
) -> Result<DISPLAYCONFIG_TARGET_DEVICE_NAME, MonitorError> {
    let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME {
        header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
            r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
            size: size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
            adapterId: path.targetInfo.adapterId,
            id: path.targetInfo.id,
        },
        ..Default::default()
    };
    // SAFETY: the C-layout packet starts with its header and has the specified type and size.
    let status = unsafe { DisplayConfigGetDeviceInfo((&raw mut target).cast()) };
    check_status("DisplayConfigGetDeviceInfo (target name)", status)?;
    Ok(target)
}

fn desktop_monitors() -> Result<Vec<(HMONITOR, MONITORINFOEXW)>, MonitorError> {
    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _: HDC,
        _: *mut RECT,
        context: LPARAM,
    ) -> i32 {
        // SAFETY: EnumDisplayMonitors calls this synchronously with our live,
        // exclusively borrowed vector.
        unsafe { &mut *(context as *mut Vec<HMONITOR>) }.push(monitor);
        1
    }

    let mut handles = Vec::<HMONITOR>::new();
    // SAFETY: the null DC/rect selects the whole desktop. The vector stays live
    // and exclusively borrowed during the synchronous callbacks.
    if unsafe {
        EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(collect),
            &raw mut handles as LPARAM,
        )
    } == 0
    {
        // SAFETY: GetLastError reads this thread's last error.
        return Err(platform_error("EnumDisplayMonitors", unsafe {
            GetLastError()
        }));
    }
    handles
        .into_iter()
        .map(|handle| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: the packet starts with MONITORINFO and cbSize identifies
            // the larger writable buffer to GetMonitorInfoW.
            if unsafe { GetMonitorInfoW(handle, (&raw mut info).cast()) } == 0 {
                // SAFETY: GetLastError reads this thread's last error.
                return Err(platform_error("GetMonitorInfoW", unsafe { GetLastError() }));
            }
            Ok((handle, info))
        })
        .collect()
}

fn scale_for(handle: HMONITOR) -> Result<f64, MonitorError> {
    let (mut x, mut y) = (0, 0);
    // SAFETY: the monitor handle was enumerated by GDI and both outputs are writable.
    let status = unsafe { GetDpiForMonitor(handle, MDT_EFFECTIVE_DPI, &mut x, &mut y) };
    if status < 0 {
        return Err(platform_error("GetDpiForMonitor", status));
    }
    Ok(f64::from(x) / 96.0)
}

fn wide_text(buffer: &[u16]) -> String {
    let end = buffer
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

fn friendly_name(
    target: &DISPLAYCONFIG_TARGET_DEVICE_NAME,
    source: &str,
    ordinal: usize,
) -> String {
    const FRIENDLY_NAME_FROM_EDID: u32 = 1;
    // SAFETY: every bit pattern from the initialized CCD flags union is valid as a u32.
    if unsafe { target.flags.Anonymous.value } & FRIENDLY_NAME_FROM_EDID != 0 {
        let name = wide_text(&target.monitorFriendlyDeviceName);
        if !name.trim().is_empty() {
            return name;
        }
    }
    let number = source
        .strip_prefix(r"\\.\DISPLAY")
        .and_then(|number| number.parse::<usize>().ok())
        .unwrap_or(ordinal);
    format!("Display {number}")
}

fn rect_px(rect: RECT) -> RectPx {
    RectPx {
        x: rect.left,
        y: rect.top,
        w: rect.right.abs_diff(rect.left),
        h: rect.bottom.abs_diff(rect.top),
    }
}

fn platform_error(operation: &'static str, code: impl Into<i64>) -> MonitorError {
    MonitorError::Platform {
        operation,
        code: code.into(),
    }
}

fn check_status(operation: &'static str, status: impl Into<i64>) -> Result<(), MonitorError> {
    let status = status.into();
    if status == i64::from(ERROR_SUCCESS) {
        Ok(())
    } else {
        Err(platform_error(operation, status))
    }
}

struct WatchSignal {
    // None once the guard has stopped the watcher.
    debounce: Mutex<Option<Debouncer>>,
    wake: Condvar,
}

impl WatchSignal {
    fn new() -> Self {
        Self {
            debounce: Mutex::new(Some(Debouncer::default())),
            wake: Condvar::new(),
        }
    }

    fn notify(&self) {
        if let Some(debounce) = self.debounce.lock().unwrap().as_mut() {
            debounce.notify(Instant::now());
            self.wake.notify_one();
        }
    }

    fn stop(&self) {
        *self.debounce.lock().unwrap() = None;
        self.wake.notify_one();
    }

    fn wait_for_change(&self) -> bool {
        let mut state = self.debounce.lock().unwrap();
        while let Some(debounce) = state.as_mut() {
            let now = Instant::now();
            if debounce.take_ready(now) {
                return true;
            }
            state = match debounce.deadline() {
                Some(deadline) => self.wake.wait_timeout(state, deadline - now).unwrap().0,
                None => self.wake.wait(state).unwrap(),
            };
        }
        false
    }
}

struct HotPlugRegistration {
    handle: HCMNOTIFICATION,
    context: *const WatchSignal,
}

// SAFETY: the uniquely owned handle and Arc reference can be released on another thread.
unsafe impl Send for HotPlugRegistration {}

impl HotPlugRegistration {
    fn new(signal: &Arc<WatchSignal>) -> Result<Self, MonitorError> {
        let context = Arc::into_raw(signal.clone());
        let mut filter = CM_NOTIFY_FILTER {
            cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
            FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
            ..Default::default()
        };
        filter.u.DeviceInterface = CM_NOTIFY_FILTER_0_0 {
            ClassGuid: GUID_DEVINTERFACE_MONITOR,
        };
        let mut handle = null_mut();
        // SAFETY: the filter and output are initialized. The Arc reference keeps the
        // callback context live until successful unregistration.
        let status = unsafe {
            CM_Register_Notification(&filter, context.cast(), Some(hot_plug), &mut handle)
        };
        if status != CR_SUCCESS {
            // SAFETY: registration failed, so the raw Arc reference can be reclaimed now.
            drop(unsafe { Arc::from_raw(context) });
            return Err(platform_error("CM_Register_Notification", status));
        }
        Ok(Self { handle, context })
    }
}

impl Drop for HotPlugRegistration {
    fn drop(&mut self) {
        // SAFETY: successful unregistration waits for native callbacks to finish.
        // If it fails, retain the Arc reference so a later callback can still use it.
        unsafe {
            if CM_Unregister_Notification(self.handle) == CR_SUCCESS {
                drop(Arc::from_raw(self.context));
            }
        }
    }
}

unsafe extern "system" fn hot_plug(
    _: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    _: *const CM_NOTIFY_EVENT_DATA,
    _: u32,
) -> u32 {
    if matches!(
        action,
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL | CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL
    ) {
        // SAFETY: HotPlugRegistration holds the Arc reference until callbacks complete.
        unsafe { &*context.cast::<WatchSignal>() }.notify();
    }
    ERROR_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_name_requires_an_edid_name_and_falls_back_to_the_display_number() {
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
        for (unit, encoded) in target
            .monitorFriendlyDeviceName
            .iter_mut()
            .zip("Mock Touchscreen".encode_utf16())
        {
            *unit = encoded;
        }
        assert_eq!(friendly_name(&target, r"\\.\DISPLAY7", 1), "Display 7");
        target.flags.Anonymous.value = 1;
        assert_eq!(
            friendly_name(&target, r"\\.\DISPLAY7", 1),
            "Mock Touchscreen"
        );
        target.monitorFriendlyDeviceName.fill(0);
        assert_eq!(friendly_name(&target, r"\\.\DISPLAY7", 1), "Display 7");
    }
}
