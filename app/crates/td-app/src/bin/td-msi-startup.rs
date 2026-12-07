//! Embedded in the MSI so it can read startup state before the new app is installed.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    match windows::run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Couldn't preserve Open TouchDeck Start at sign-in settings. {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(windows)]
mod windows {
    use std::{
        env,
        fs::{self, OpenOptions},
        io::{self, Read, Write},
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::Path,
        ptr,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR,
        },
        Storage::FileSystem::{FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT},
        System::Registry::*,
    };

    const NAME: &str = "Open TouchDeck";
    const KEYS: [&str; 2] = [
        "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
        "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run",
    ];
    const MAX_VALUE_BYTES: u32 = 16 * 1024 * 1024;

    struct Key(HKEY);

    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: this is an owned registry key returned by Win32.
            unsafe { RegCloseKey(self.0) };
        }
    }

    #[derive(Debug, PartialEq, Eq)]
    struct Value {
        kind: u32,
        bytes: Vec<u8>,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn missing(status: WIN32_ERROR) -> bool {
        matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
    }

    fn check(status: WIN32_ERROR) -> io::Result<()> {
        if status == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(io::Error::from_raw_os_error(status as i32))
        }
    }

    fn invalid_snapshot() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Start at sign-in snapshot.",
        )
    }

    fn read_value(path: &str) -> io::Result<Option<Value>> {
        let mut key = ptr::null_mut();
        // SAFETY: both the key name and the output pointer are valid.
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(path).as_ptr(),
                0,
                KEY_QUERY_VALUE,
                &mut key,
            )
        };
        if missing(status) {
            return Ok(None);
        }
        check(status)?;
        let key = Key(key);
        let name = wide(NAME);
        for _ in 0..4 {
            let mut len = 0;
            // RegQueryValueExW returns raw bytes without expanding strings or adding terminators.
            // SAFETY: the second call has a buffer of the size passed through len.
            let status = unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null_mut(),
                    &mut len,
                )
            };
            if missing(status) {
                return Ok(None);
            }
            check(status)?;
            if len > MAX_VALUE_BYTES {
                return Err(invalid_snapshot());
            }
            let mut value = Value {
                kind: 0,
                bytes: vec![0; len as usize],
            };
            let status = unsafe {
                RegQueryValueExW(
                    key.0,
                    name.as_ptr(),
                    ptr::null(),
                    &mut value.kind,
                    value.bytes.as_mut_ptr(),
                    &mut len,
                )
            };
            if status == ERROR_MORE_DATA {
                continue;
            }
            if missing(status) {
                return Ok(None);
            }
            check(status)?;
            value.bytes.truncate(len as usize);
            return Ok(Some(value));
        }
        Err(io::Error::other(
            "The Start at sign-in value kept changing during upgrade.",
        ))
    }

    fn write_value(path: &str, value: Option<Value>) -> io::Result<()> {
        let path = wide(path);
        let name = wide(NAME);
        let Some(value) = value else {
            // SAFETY: the key path and the exact value name are NUL-terminated.
            let status =
                unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, path.as_ptr(), name.as_ptr()) };
            return if missing(status) {
                Ok(())
            } else {
                check(status)
            };
        };
        let mut key = ptr::null_mut();
        // SAFETY: the path, output handle and value buffer are valid.
        check(unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                ptr::null(),
                0,
                KEY_SET_VALUE,
                ptr::null(),
                &mut key,
                ptr::null_mut(),
            )
        })?;
        let key = Key(key);
        check(unsafe {
            RegSetValueExW(
                key.0,
                name.as_ptr(),
                0,
                value.kind,
                value.bytes.as_ptr(),
                value.bytes.len() as u32,
            )
        })
    }

    fn snapshot_with(
        path: &Path,
        read: impl Fn(&str) -> io::Result<Option<Value>>,
    ) -> io::Result<()> {
        let values = [read(KEYS[0])?, read(KEYS[1])?];
        // A failed earlier upgrade may have left a snapshot with this ProductCode. Remove
        // the directory entry and create a fresh file, so an existing link can't be followed.
        match fs::remove_file(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .open(path)?;
        for value in values {
            if let Some(value) = value {
                file.write_all(&[1])?;
                file.write_all(&value.kind.to_le_bytes())?;
                file.write_all(&(value.bytes.len() as u32).to_le_bytes())?;
                file.write_all(&value.bytes)?;
            } else {
                file.write_all(&[0])?;
            }
        }
        file.sync_all()
    }

    fn snapshot(path: &Path) -> io::Result<()> {
        snapshot_with(path, read_value)
    }

    fn decode(file: &mut impl Read) -> io::Result<Option<Value>> {
        let mut present = [0];
        file.read_exact(&mut present)?;
        match present[0] {
            0 => Ok(None),
            1 => {
                let mut number = [0; 4];
                file.read_exact(&mut number)?;
                let kind = u32::from_le_bytes(number);
                file.read_exact(&mut number)?;
                let len = u32::from_le_bytes(number);
                if len > MAX_VALUE_BYTES {
                    return Err(invalid_snapshot());
                }
                let mut bytes = vec![0; len as usize];
                file.read_exact(&mut bytes)?;
                Ok(Some(Value { kind, bytes }))
            }
            _ => Err(invalid_snapshot()),
        }
    }

    fn restore_with(
        path: &Path,
        mut write: impl FnMut(&str, Option<Value>) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(invalid_snapshot());
        }
        let values = [decode(&mut file)?, decode(&mut file)?];
        if file.read(&mut [0])? != 0 {
            return Err(invalid_snapshot());
        }
        for (key, value) in KEYS.into_iter().zip(values) {
            write(key, value)?;
        }
        Ok(())
    }

    pub fn run() -> io::Result<()> {
        let args: Vec<_> = env::args_os().skip(1).collect();
        match args.as_slice() {
            [command, path] if command == "snapshot" => snapshot(Path::new(path)),
            [command, path] if command == "restore" => restore_with(Path::new(path), write_value),
            [command, path] if command == "rollback" => {
                let path = Path::new(path);
                restore_with(path, write_value)?;
                fs::remove_file(path)
            }
            [command, path] if command == "forget" => fs::remove_file(path),
            _ => Err(io::Error::other(
                "Expected a startup snapshot, restore, rollback or forget command and file path.",
            )),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::{collections::BTreeMap, process::Command};

        #[test]
        fn round_trips_present_startup_values_and_keeps_snapshot_for_rollback() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("upgrade.startup");
            let run_bytes = b"\"C:\\App\\td-app.exe\" --packaged\0".to_vec();
            let approved_bytes = vec![3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
            let before = BTreeMap::from([
                (
                    KEYS[0],
                    Value {
                        kind: REG_SZ,
                        bytes: run_bytes.clone(),
                    },
                ),
                (
                    KEYS[1],
                    Value {
                        kind: REG_BINARY,
                        bytes: approved_bytes.clone(),
                    },
                ),
            ]);

            snapshot_with(&path, |key| {
                Ok(before.get(key).map(|value| Value {
                    kind: value.kind,
                    bytes: value.bytes.clone(),
                }))
            })
            .unwrap();
            assert!(path.exists());

            let mut after = BTreeMap::new();
            restore_with(&path, |key, value| {
                if let Some(value) = value {
                    after.insert(key.to_owned(), value);
                } else {
                    after.remove(key);
                }
                Ok(())
            })
            .unwrap();
            assert!(path.exists());
            assert_eq!(
                after.get(KEYS[0]),
                Some(&Value {
                    kind: REG_SZ,
                    bytes: run_bytes,
                })
            );
            assert_eq!(
                after.get(KEYS[1]),
                Some(&Value {
                    kind: REG_BINARY,
                    bytes: approved_bytes,
                })
            );
        }

        #[test]
        fn round_trips_missing_startup_values_without_inventing_entries() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("missing.startup");
            snapshot_with(&path, |_| Ok(None)).unwrap();

            let mut after = BTreeMap::from([
                (
                    KEYS[0].to_owned(),
                    Value {
                        kind: REG_SZ,
                        bytes: vec![1, 2],
                    },
                ),
                (
                    KEYS[1].to_owned(),
                    Value {
                        kind: REG_BINARY,
                        bytes: vec![2; 12],
                    },
                ),
            ]);
            restore_with(&path, |key, value| {
                if let Some(value) = value {
                    after.insert(key.to_owned(), value);
                } else {
                    after.remove(key);
                }
                Ok(())
            })
            .unwrap();
            assert!(after.is_empty());
            assert!(path.exists());
        }

        #[test]
        fn rejects_corrupt_or_trailing_snapshot_without_writing() {
            let dir = tempfile::tempdir().unwrap();
            let mut oversized = vec![1];
            oversized.extend_from_slice(&REG_BINARY.to_le_bytes());
            oversized.extend_from_slice(&(MAX_VALUE_BYTES + 1).to_le_bytes());
            for (name, bytes) in [
                ("truncated", vec![0]),
                ("bad-tag", vec![2, 0]),
                ("trailing", vec![0, 0, 99]),
                ("oversized", oversized),
            ] {
                let path = dir.path().join(name);
                fs::write(&path, bytes).unwrap();
                let mut writes = 0usize;
                let result = restore_with(&path, |_, _| {
                    writes += 1;
                    Ok(())
                });
                assert!(result.is_err(), "{name} should be rejected");
                assert_eq!(writes, 0, "{name} should not write registry values");
            }
        }

        #[test]
        fn rejects_reparse_point_snapshot_and_replaces_stale_file() {
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("target");
            fs::create_dir(&target).unwrap();
            let link = dir.path().join("link.startup");
            let status = Command::new("cmd.exe")
                .args(["/d", "/c", "mklink", "/j"])
                .args([&link, &target])
                .output()
                .unwrap();
            assert!(status.status.success(), "couldn't create test junction");
            let mut writes = 0usize;
            assert!(
                restore_with(&link, |_, _| {
                    writes += 1;
                    Ok(())
                })
                .is_err()
            );
            assert_eq!(writes, 0);

            let stale = dir.path().join("stale.startup");
            fs::write(&stale, b"stale garbage").unwrap();
            snapshot_with(&stale, |_| Ok(None)).unwrap();
            let mut written = Vec::new();
            restore_with(&stale, |key, value| {
                written.push((key.to_owned(), value));
                Ok(())
            })
            .unwrap();
            assert_eq!(
                written,
                vec![(KEYS[0].to_owned(), None), (KEYS[1].to_owned(), None)]
            );
        }
    }
}
