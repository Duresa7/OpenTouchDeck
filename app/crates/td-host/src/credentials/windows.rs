use super::{SERVICE, optional};
use keyring::Result;
use keyring_core::{Entry, api::CredentialStoreApi};
use std::{
    collections::HashMap,
    io, ptr, slice,
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};
use windows_native_keyring_store::Store;
use windows_sys::Win32::{
    Foundation::ERROR_NOT_FOUND,
    Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredEnumerateW, CredFree},
};
use zeroize::Zeroizing;

const PREFIX: &str = "touchdeck:io.github.duresa7.touchdeck:";
static STORE: LazyLock<Result<Arc<Store>>> = LazyLock::new(Store::new);
/// Serializes writes, deletes and migration, so a migration can't undo a concurrent change.
static WRITES: Mutex<()> = Mutex::new(());

fn writing() -> MutexGuard<'static, ()> {
    WRITES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn entry(target: &str) -> Result<Entry> {
    let store = STORE.as_ref().map_err(|_| keyring::Error::NoDefaultStore)?;
    store.build(SERVICE, "", Some(&HashMap::from([("target", target)])))
}

fn current(id: &str) -> String {
    format!("{PREFIX}{id}")
}

fn legacy(id: &str) -> String {
    format!("{id}.{SERVICE}")
}

fn read_with_migration<T>(
    id: &str,
    get: impl Fn(&str) -> Result<Option<T>>,
    migrate_entry: impl FnOnce(&str) -> io::Result<()>,
) -> Result<Option<T>> {
    if let Some(value) = get(&current(id))? {
        return Ok(Some(value));
    }
    let value = get(&legacy(id))?;
    if value.is_some() {
        // Migrate on read; if the copy can't be saved right now, keep returning the legacy value.
        let _ = migrate_entry(id);
    }
    Ok(value)
}

fn read<T>(id: &str, get: impl Fn(&Entry) -> Result<T>) -> Result<Option<T>> {
    read_with_migration(id, |target| optional(get(&entry(target)?)), migrate)
}

pub fn secret(id: &str) -> Result<Option<Vec<u8>>> {
    read(id, Entry::get_secret)
}

pub fn password(id: &str) -> Result<Option<String>> {
    read(id, Entry::get_password)
}

pub fn set_secret(id: &str, value: &[u8]) -> Result<()> {
    let _writing = writing();
    entry(&current(id))?.set_secret(value)?;
    let _ = delete_target(&legacy(id));
    Ok(())
}

pub fn set_password(id: &str, value: &str) -> Result<()> {
    let _writing = writing();
    entry(&current(id))?.set_password(value)?;
    let _ = delete_target(&legacy(id));
    Ok(())
}

fn delete_target(target: &str) -> Result<()> {
    optional(entry(target)?.delete_credential()).map(|_| ())
}

pub fn delete(id: &str) -> Result<()> {
    let _writing = writing();
    // Delete the fallback first so a partial failure can't make an old value reappear.
    delete_target(&legacy(id))?;
    delete_target(&current(id))
}

fn move_legacy(
    id: &str,
    read: impl Fn(&str) -> io::Result<Option<Zeroizing<Vec<u8>>>>,
    write: impl Fn(&str, &[u8]) -> io::Result<()>,
    delete: impl Fn(&str) -> io::Result<()>,
) -> io::Result<()> {
    let old = legacy(id);
    let new = current(id);
    let Some(bytes) = read(&old)? else {
        return Ok(());
    };
    if let Some(existing) = read(&new)? {
        // A newer write wins. Equal bytes also cover a restart after copy but before delete.
        return if existing == bytes {
            delete(&old)
        } else {
            Ok(())
        };
    }
    write(&new, &bytes)?;
    if read(&new)?.as_ref() != Some(&bytes) {
        delete(&new)?;
        return Err(io::Error::other(
            "Couldn't verify the copied Open TouchDeck credential.",
        ));
    }
    delete(&old)
}

fn vault_error(_: keyring::Error) -> io::Error {
    io::Error::other("Couldn't access Open TouchDeck credentials in Windows Credential Manager.")
}

/// Copy known entries as raw blobs. Passwords retain the Windows backend's UTF-16 encoding.
pub fn migrate(id: &str) -> io::Result<()> {
    // move_legacy re-reads the new target under the lock, so a write that won the race is kept.
    let _writing = writing();
    move_legacy(
        id,
        |target| {
            entry(target)
                .and_then(|entry| optional(entry.get_secret()))
                .map(|value| value.map(Zeroizing::new))
                .map_err(vault_error)
        },
        |target, data| {
            entry(target)
                .and_then(|entry| entry.set_secret(data))
                .map_err(vault_error)
        },
        |target| delete_target(target).map_err(vault_error),
    )
}

fn owned_id(id: &str) -> bool {
    use crate::integrations::secrets::validate_id;
    match id.split(':').collect::<Vec<_>>().as_slice() {
        ["cliproxyapi-management-key"] => true,
        ["net-pairing", device] => {
            (1..=32).contains(&device.len())
                && device
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        }
        ["integration" | "app", owner, field] => {
            validate_id(owner).is_ok() && validate_id(field).is_ok()
        }
        _ => false,
    }
}

fn target_matches(target: &str) -> bool {
    target.strip_prefix(PREFIX).is_some_and(owned_id)
}

struct CredentialList(*mut *mut CREDENTIALW);

impl Drop for CredentialList {
    fn drop(&mut self) {
        // SAFETY: CredEnumerateW returned the allocation and owns all the entries within it.
        unsafe { CredFree(self.0.cast()) };
    }
}

/// The Windows backend's search scans the whole vault. Use the Win32 prefix filter instead.
fn prefixed_targets() -> io::Result<Vec<String>> {
    let filter: Vec<u16> = format!("{PREFIX}*").encode_utf16().chain(Some(0)).collect();
    let mut count = 0;
    let mut buffer = ptr::null_mut();
    // SAFETY: the filter is NUL-terminated and both out parameters are valid.
    if unsafe { CredEnumerateW(filter.as_ptr(), 0, &mut count, &mut buffer) } == 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            Ok(Vec::new())
        } else {
            Err(error)
        };
    }
    if buffer.is_null() {
        return Ok(Vec::new());
    }
    let list = CredentialList(buffer);
    // SAFETY: Win32 guarantees count valid entries and NUL-terminated TargetName strings.
    let credentials = unsafe { slice::from_raw_parts(list.0, count as usize) };
    let mut targets = Vec::new();
    for &credential in credentials {
        let credential = unsafe { &*credential };
        if credential.Type != CRED_TYPE_GENERIC {
            continue;
        }
        let name = windows::core::PCWSTR::from_raw(credential.TargetName);
        if let Ok(target) = unsafe { name.to_string() }
            && target_matches(&target)
        {
            targets.push(target);
        }
    }
    Ok(targets)
}

/// Purge the valid targets under our prefix and the exact legacy IDs we can derive.
pub fn purge(known: &[String]) -> io::Result<()> {
    for target in prefixed_targets()? {
        delete_target(&target).map_err(vault_error)?;
    }
    for id in known.iter().filter(|id| owned_id(id)) {
        delete_target(&legacy(id)).map_err(vault_error)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    fn migrate_fake(
        values: &RefCell<BTreeMap<String, Vec<u8>>>,
        written_value: Option<&[u8]>,
    ) -> io::Result<()> {
        move_legacy(
            "app:brandfetch:api_key",
            |target| Ok(values.borrow().get(target).cloned().map(Zeroizing::new)),
            |target, value| {
                values
                    .borrow_mut()
                    .insert(target.into(), written_value.unwrap_or(value).to_vec());
                Ok(())
            },
            |target| {
                values.borrow_mut().remove(target);
                Ok(())
            },
        )
    }

    #[test]
    fn migrates_and_verifies_exact_bytes_before_removing_legacy() {
        let id = "app:brandfetch:api_key";
        let blob = vec![0, 255, 74, 0];
        let values = RefCell::new(BTreeMap::from([(legacy(id), blob.clone())]));
        migrate_fake(&values, None).unwrap();
        assert_eq!(*values.borrow(), BTreeMap::from([(current(id), blob)]));
    }

    #[test]
    fn keeps_legacy_if_verification_fails() {
        let id = "app:brandfetch:api_key";
        let blob = vec![0, 255, 74, 0];
        let values = RefCell::new(BTreeMap::from([(legacy(id), blob.clone())]));
        assert!(migrate_fake(&values, Some(&[77])).is_err());
        assert_eq!(*values.borrow(), BTreeMap::from([(legacy(id), blob)]));
    }

    #[test]
    fn preserves_a_newer_credential_and_resumes_after_a_verified_copy() {
        let id = "app:brandfetch:api_key";
        let values = RefCell::new(BTreeMap::from([
            (legacy(id), vec![8]),
            (current(id), vec![7]),
        ]));
        migrate_fake(&values, None).unwrap();
        assert_eq!(values.borrow().get(&current(id)), Some(&vec![7]));
        assert!(values.borrow().contains_key(&legacy(id)));

        values.borrow_mut().insert(current(id), vec![8]);
        migrate_fake(&values, None).unwrap();
        assert!(!values.borrow().contains_key(&legacy(id)));
    }

    #[test]
    fn read_migrates_legacy_entry_on_read() {
        let id = "net-pairing:deadbeef01";
        let blob = vec![1, 2, 3, 4];
        let values = RefCell::new(BTreeMap::from([(legacy(id), blob.clone())]));
        let first = read_with_migration(
            id,
            |target| Ok(values.borrow().get(target).cloned()),
            |id| {
                move_legacy(
                    id,
                    |target| Ok(values.borrow().get(target).cloned().map(Zeroizing::new)),
                    |target, value| {
                        values.borrow_mut().insert(target.into(), value.to_vec());
                        Ok(())
                    },
                    |target| {
                        values.borrow_mut().remove(target);
                        Ok(())
                    },
                )
            },
        )
        .unwrap();
        assert_eq!(first, Some(blob.clone()));
        assert_eq!(
            *values.borrow(),
            BTreeMap::from([(current(id), blob.clone())])
        );

        let second = read_with_migration(
            id,
            |target| Ok(values.borrow().get(target).cloned()),
            |_| panic!("already migrated entry should not trigger migration again"),
        )
        .unwrap();
        assert_eq!(second, Some(blob));
    }

    #[test]
    fn prefix_and_owned_id_filter_rejects_near_misses() {
        for valid in [
            "touchdeck:io.github.duresa7.touchdeck:app:brandfetch:api_key",
            "touchdeck:io.github.duresa7.touchdeck:integration:cliproxyapi:management_key",
            "touchdeck:io.github.duresa7.touchdeck:net-pairing:abc123",
            "touchdeck:io.github.duresa7.touchdeck:cliproxyapi-management-key",
        ] {
            assert!(target_matches(valid), "expected match for {valid}");
        }
        for invalid in [
            "touchdeck:io.github.duresa7.touchdeck-extra:app:brandfetch:api_key",
            "app:brandfetch:api_key.touchdeck",
            "touchdeck:io.github.duresa7.touchdeck:other:brandfetch:api_key",
            "touchdeck:io.github.duresa7.touchdeck:net-pairing:UPPER",
            "touchdeck:io.github.duresa7.touchdeck:net-pairing:",
            "touchdeck:io.github.duresa7.touchdeck:app:brandfetch:api_key:extra",
        ] {
            assert!(!target_matches(invalid), "expected rejection for {invalid}");
        }
    }
}
