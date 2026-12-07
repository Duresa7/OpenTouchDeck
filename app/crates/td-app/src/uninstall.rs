//! The full-removal action runs before MSI removes the installed executable.
use crate::install_process;
use std::{
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    mem,
    os::windows::{
        ffi::OsStringExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Path, PathBuf},
    ptr,
    time::{Duration, Instant},
};
use td_core::app_dirs::APP_ID;
use windows_sys::{
    Win32::{
        Foundation::{ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER, ERROR_NOT_SUPPORTED},
        Storage::FileSystem::*,
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_LocalAppData, FOLDERID_RoamingAppData, KF_FLAG_DONT_VERIFY,
            SHGetKnownFolderPath,
        },
    },
    core::GUID,
};

const MAX_CONFIG_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_DEPTH: usize = 128;
const DELETE_TIMEOUT: Duration = Duration::from_secs(60);

struct Roots {
    local: PathBuf,
    roaming: PathBuf,
}

impl Roots {
    /// The installer's user's Known Folders. The app's `TOUCHDECK_*_DIR` overrides never apply.
    fn current() -> io::Result<Self> {
        Self::from_homes(
            &known_folder(&FOLDERID_LocalAppData)?,
            &known_folder(&FOLDERID_RoamingAppData)?,
        )
    }

    fn from_homes(local: &Path, roaming: &Path) -> io::Result<Self> {
        if !local.is_absolute() || !roaming.is_absolute() {
            return Err(io::Error::other(
                "Windows returned an invalid app data folder.",
            ));
        }
        Ok(Self {
            local: local.join(APP_ID),
            roaming: roaming.join(APP_ID),
        })
    }

    fn purge(&self) -> io::Result<()> {
        let mut budget = Budget {
            entries: MAX_ENTRIES,
            deadline: Instant::now() + DELETE_TIMEOUT,
        };
        for root in [&self.local, &self.roaming] {
            let parent = root.parent().expect("app folder has a Known Folder parent");
            // Allow Known Folder redirection, but never follow a link at or below APP_ID.
            let Some(parent) = if_present(parent.canonicalize())? else {
                continue;
            };
            let parent_guard = open_no_follow(&parent, FILE_READ_ATTRIBUTES)?;
            if reparse(&parent_guard.metadata()?) {
                return Err(io::Error::other(
                    "An app data parent changed during uninstall.",
                ));
            }
            delete_tree(&parent.join(APP_ID), 0, &mut budget)?;
        }
        Ok(())
    }
}

fn known_folder(id: &GUID) -> io::Result<PathBuf> {
    let mut folder = ptr::null_mut();
    // SAFETY: the null token selects the current (installer) user. Shell allocates the output.
    let status = unsafe {
        SHGetKnownFolderPath(id, KF_FLAG_DONT_VERIFY as u32, ptr::null_mut(), &mut folder)
    };
    let result = if status >= 0 && !folder.is_null() {
        let wide = windows::core::PCWSTR::from_raw(folder);
        Ok(OsString::from_wide(unsafe { wide.as_wide() }).into())
    } else {
        Err(io::Error::other(format!(
            "Couldn't resolve a Windows app data folder (HRESULT {status:#x})."
        )))
    };
    // SAFETY: the output is either null or a Shell allocation.
    unsafe { CoTaskMemFree(folder.cast()) };
    result
}

fn if_present<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_no_follow(path: &Path, access: u32) -> io::Result<File> {
    OpenOptions::new()
        .access_mode(access)
        // Holding this handle pins each ancestor against rename/deletion during traversal.
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

fn reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

struct Budget {
    entries: usize,
    deadline: Instant,
}

fn delete_tree(path: &Path, depth: usize, budget: &mut Budget) -> io::Result<()> {
    if depth > MAX_DEPTH || budget.entries == 0 || Instant::now() >= budget.deadline {
        return Err(io::Error::other(
            "Open TouchDeck app data exceeded the uninstall cleanup limit.",
        ));
    }
    budget.entries -= 1;
    let access = DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES;
    let Some(file) = if_present(open_no_follow(path, access))? else {
        return Ok(());
    };
    let metadata = file.metadata()?;
    if metadata.is_dir() && !reparse(&metadata) {
        for entry in fs::read_dir(path)? {
            delete_tree(&entry?.path(), depth + 1, budget)?;
        }
    }
    mark_deleted(&file, metadata.file_attributes())
}

fn set_info<T>(file: &File, class: FILE_INFO_BY_HANDLE_CLASS, value: &T) -> io::Result<()> {
    // SAFETY: the structure matches the class and the handle is open. Deletion applies to
    // the opened entry; a reparse point was opened as a link, so its target is untouched.
    let status = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            class,
            ptr::from_ref(value).cast(),
            mem::size_of_val(value) as u32,
        )
    };
    if status == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// FAT, exFAT and some network shares reject POSIX delete semantics with one of these codes.
fn needs_classic_delete(error: &io::Error) -> bool {
    [
        ERROR_INVALID_PARAMETER,
        ERROR_NOT_SUPPORTED,
        ERROR_INVALID_FUNCTION,
    ]
    .iter()
    .any(|&code| error.raw_os_error() == Some(code as i32))
}

fn mark_deleted(file: &File, attributes: u32) -> io::Result<()> {
    let posix = FILE_DISPOSITION_INFO_EX {
        Flags: FILE_DISPOSITION_FLAG_DELETE
            | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
            | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
    };
    match set_info(file, FileDispositionInfoEx, &posix) {
        Err(error) if needs_classic_delete(&error) => {}
        result => return result,
    }
    // The classic flag refuses read-only entries, so clear that first, as std's remove_dir_all
    // does. Zero times leave them unchanged, and a zero attribute word means "no change".
    if attributes & FILE_ATTRIBUTE_READONLY != 0 {
        let writable = attributes & !FILE_ATTRIBUTE_READONLY;
        let basic = FILE_BASIC_INFO {
            FileAttributes: if writable == 0 {
                FILE_ATTRIBUTE_NORMAL
            } else {
                writable
            },
            ..Default::default()
        };
        set_info(file, FileBasicInfo, &basic)?;
    }
    set_info(
        file,
        FileDispositionInfo,
        &FILE_DISPOSITION_INFO { DeleteFile: true },
    )
}

fn read_inventory(root: &Path, name: &str) -> io::Result<Option<Vec<u8>>> {
    let Some(directory) = if_present(open_no_follow(root, FILE_READ_ATTRIBUTES))? else {
        return Ok(None);
    };
    let metadata = directory.metadata()?;
    if reparse(&metadata) || !metadata.is_dir() {
        return Ok(None);
    }
    let Some(file) = if_present(open_no_follow(&root.join(name), FILE_GENERIC_READ))? else {
        return Ok(None);
    };
    let metadata = file.metadata()?;
    if reparse(&metadata) || !metadata.is_file() {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(io::Error::other(
            "The saved credential inventory exceeds the uninstall cleanup limit.",
        ));
    }
    Ok(Some(bytes))
}

fn known_credentials(data: &Path, config: &Path) -> io::Result<Vec<String>> {
    let custom = read_inventory(config, "custom.json")?;
    let mut ids = td_host::integrations::secrets::known_ids(custom.as_deref());
    if let Some(network) = read_inventory(data, "network.json")? {
        ids.extend(td_companion::devices::stored_credential_ids(&network));
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub fn migrate(data: &Path, config: &Path) -> io::Result<()> {
    for id in known_credentials(data, config)? {
        td_host::credentials::migrate(&id)?;
    }
    Ok(())
}

pub fn run() -> io::Result<()> {
    let roots = Roots::current()?;
    let installed = known_folder(&FOLDERID_LocalAppData)?
        .join("Programs")
        .join("Open TouchDeck")
        .join("td-app.exe");
    if std::env::current_exe()?.canonicalize()? != installed.canonicalize()? {
        return Err(io::Error::other(
            "Run uninstall from the installed Open TouchDeck app.",
        ));
    }
    let mut trace = Trace::open();
    let _gate = install_process::gate(5_000)?;
    // Only a running app stops the uninstall. After this, a failed step must not roll the
    // uninstall back: keys may already be gone, and a kept program would be half-cleaned.
    if let Err(error) = install_process::stop_installed(&mut |line| trace.line(&line)) {
        trace.line(&error.to_string());
        return Err(error);
    }
    for failure in cleanup(
        || known_credentials(&roots.local, &roots.roaming),
        td_host::credentials::purge,
        td_companion::startup::clear_registration,
        || roots.purge(),
    ) {
        trace.line(&failure);
    }
    trace.line("done");
    Ok(())
}

/// Windows Installer doesn't keep a program action's output, so cleanup writes its steps to
/// `OpenTouchDeck-uninstall.log` in the user's temporary folder, replacing the last one.
struct Trace {
    file: Option<File>,
    started: Instant,
}

impl Trace {
    fn open() -> Self {
        Self {
            file: File::create(std::env::temp_dir().join("OpenTouchDeck-uninstall.log")).ok(),
            started: Instant::now(),
        }
    }

    fn line(&mut self, text: &str) {
        use std::io::Write;
        let line = format!(
            "{:>6} ms  {text}
",
            self.started.elapsed().as_millis()
        );
        eprint!("{line}");
        if let Some(file) = &mut self.file {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

/// Runs every cleanup step even when one fails, and returns what failed.
fn cleanup(
    known: impl FnOnce() -> io::Result<Vec<String>>,
    purge_keys: impl FnOnce(&[String]) -> io::Result<()>,
    clear_startup: impl FnOnce() -> io::Result<()>,
    purge_data: impl FnOnce() -> io::Result<()>,
) -> Vec<String> {
    let mut failures = Vec::new();
    let known = known().unwrap_or_else(|error| {
        failures.push(format!("Couldn't read the saved key list. {error}"));
        Vec::new()
    });
    if let Err(error) = purge_keys(&known) {
        failures.push(format!(
            "Couldn't remove saved Open TouchDeck keys. {error}"
        ));
    }
    if let Err(error) = clear_startup() {
        failures.push(format!(
            "Couldn't remove Start at sign-in settings. {error}"
        ));
    }
    if let Err(error) = purge_data() {
        failures.push(format!("Couldn't remove Open TouchDeck app data. {error}"));
    }
    failures
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, env, process::Command};

    #[test]
    fn every_cleanup_step_runs_after_one_fails() {
        let ran = RefCell::new(Vec::new());
        let failures = cleanup(
            || Err(io::Error::other("unreadable list")),
            |known| {
                ran.borrow_mut().push(format!("keys {}", known.len()));
                Err(io::Error::other("vault locked"))
            },
            || {
                ran.borrow_mut().push("startup".into());
                Ok(())
            },
            || {
                ran.borrow_mut().push("data".into());
                Err(io::Error::other("file in use"))
            },
        );
        assert_eq!(*ran.borrow(), ["keys 0", "startup", "data"]);
        assert_eq!(failures.len(), 3, "{failures:?}");
        assert!(failures[2].contains("file in use"));
    }

    #[test]
    fn only_filesystems_without_posix_delete_fall_back_to_the_classic_flag() {
        for code in [
            ERROR_INVALID_PARAMETER,
            ERROR_NOT_SUPPORTED,
            ERROR_INVALID_FUNCTION,
        ] {
            assert!(needs_classic_delete(&io::Error::from_raw_os_error(
                code as i32
            )));
        }
        // Access denied, sharing violations and a non-empty folder stay real failures.
        for code in [5, 32, 145] {
            assert!(!needs_classic_delete(&io::Error::from_raw_os_error(code)));
        }
    }

    #[test]
    fn uses_known_folders_even_if_app_paths_are_overridden() {
        // Use a child test harness to set overrides without changing the parent test environment.
        // Only paths are resolved here: nothing under the real Known Folders is touched.
        const CHILD: &str = "TD_TEST_UNINSTALL_OVERRIDES";
        if let Some(base) = env::var_os(CHILD).map(PathBuf::from) {
            assert!(td_core::app_dirs::data_dir().unwrap().starts_with(&base));
            assert!(td_core::app_dirs::Dirs::current().config.starts_with(&base));
            let roots = Roots::current().unwrap();
            let local = known_folder(&FOLDERID_LocalAppData).unwrap().join(APP_ID);
            let roaming = known_folder(&FOLDERID_RoamingAppData).unwrap().join(APP_ID);
            assert_eq!(roots.local, local);
            assert_eq!(roots.roaming, roaming);
            assert!(!roots.local.starts_with(&base) && !roots.roaming.starts_with(&base));
            return;
        }
        let base = tempfile::tempdir().unwrap();
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "uninstall::tests::uses_known_folders_even_if_app_paths_are_overridden",
            ])
            .env(CHILD, base.path())
            .env("TOUCHDECK_APP_DATA_DIR", base.path().join("custom-data"))
            .env("TOUCHDECK_CONFIG_DIR", base.path().join("custom-config"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    }

    fn junction(link: &Path, target: &Path) {
        let status = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/j"])
            .args([link, target])
            .output()
            .unwrap();
        assert!(status.status.success(), "couldn't create test junction");
    }

    #[test]
    fn removes_junctions_without_following_them() {
        let home = tempfile::tempdir().unwrap();
        let roots = Roots::from_homes(home.path(), &home.path().join("Roaming")).unwrap();
        fs::create_dir_all(roots.roaming.parent().unwrap()).unwrap();
        fs::create_dir_all(roots.local.join("layouts")).unwrap();
        let outside = home.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"sentinel").unwrap();
        fs::write(roots.local.join("layouts/layout"), b"layout").unwrap();
        junction(&roots.local.join("junction"), &outside);
        junction(&roots.roaming, &outside);
        roots.purge().unwrap();
        assert!(!roots.local.exists());
        assert!(!roots.roaming.exists());
        assert_eq!(fs::read(outside.join("keep")).unwrap(), b"sentinel");
    }

    #[test]
    fn accepts_missing_roots_and_parents() {
        let home = tempfile::tempdir().unwrap();
        Roots::from_homes(home.path(), &home.path().join("Roaming"))
            .unwrap()
            .purge()
            .unwrap();
    }

    #[test]
    fn leaves_sibling_folders_intact_and_deletes_readonly_files() {
        let home = tempfile::tempdir().unwrap();
        let local_home = home.path().join("Local");
        let roaming_home = home.path().join("Roaming");
        let roots = Roots::from_homes(&local_home, &roaming_home).unwrap();
        fs::create_dir_all(&roots.local).unwrap();
        fs::create_dir_all(&roots.roaming).unwrap();

        let readonly_file = roots.local.join("readonly.json");
        fs::write(&readonly_file, b"{}").unwrap();
        let mut perms = fs::metadata(&readonly_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&readonly_file, perms).unwrap();

        let local_sibling = local_home.join(format!("{APP_ID}-decoy"));
        let roaming_sibling = roaming_home.join(format!("{APP_ID}-decoy"));
        fs::create_dir_all(&local_sibling).unwrap();
        fs::create_dir_all(&roaming_sibling).unwrap();
        fs::write(local_sibling.join("keep"), b"local-decoy").unwrap();
        fs::write(roaming_sibling.join("keep"), b"roaming-decoy").unwrap();

        roots.purge().unwrap();
        assert!(!roots.local.exists());
        assert!(!roots.roaming.exists());
        assert_eq!(
            fs::read(local_sibling.join("keep")).unwrap(),
            b"local-decoy"
        );
        assert_eq!(
            fs::read(roaming_sibling.join("keep")).unwrap(),
            b"roaming-decoy"
        );
    }

    #[test]
    fn known_credentials_collects_custom_and_network_ignoring_junctions() {
        let home = tempfile::tempdir().unwrap();
        let data = home.path().join("data");
        let config = home.path().join("config");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir_all(&config).unwrap();

        fs::write(
            config.join("custom.json"),
            br#"{"enabled":true,"sources":[{"id":"weather","name":"Weather","interval_s":60,"kind":"text","input":{"type":"http","url":"https://example.test/api","value_path":"temp","headers":{"Authorization":"api_token"}}}]}"#,
        )
        .unwrap();
        fs::write(
            data.join("network.json"),
            br#"{"version":1,"companion_id":"c1","pairings":[{"device":"deadbeef01"},{"device":"INVALID!"}]}"#,
        )
        .unwrap();

        let ids = known_credentials(&data, &config).unwrap();
        assert_eq!(
            ids,
            vec![
                "app:brandfetch:api_key",
                "cliproxyapi-management-key",
                "integration:cliproxyapi:management_key",
                "integration:custom:api_token",
                "net-pairing:deadbeef01",
            ]
        );

        let linked_config = home.path().join("linked-config");
        junction(&linked_config, &config);
        let linked_ids = known_credentials(&data, &linked_config).unwrap();
        assert!(
            !linked_ids
                .iter()
                .any(|id| id == "integration:custom:api_token")
        );
    }
}
