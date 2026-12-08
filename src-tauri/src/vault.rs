//! API keys in the Windows Credential Manager: encrypted by Windows (DPAPI) for this user on
//! this computer only (no roaming). A key is never written to a file, a log or stdout.
//!
//! Target names: "PalEngine.LmApiManager:<provider id>". Keys saved by the Python versions (up
//! to 0.3.1, the `keyring` package) move here on their first read and the old entry is deleted.

use std::collections::HashMap;
use std::sync::Mutex;

pub const SERVICE: &str = "PalEngine.LmApiManager";
const LEGACY_SERVICES: [&str; 2] = ["PalEngine.LmApiManager", "PalEngine.LmOpenAiProvider"];

pub trait Vault: Send + Sync {
    fn get(&self, provider_id: &str) -> Option<String>;
    fn set(&self, provider_id: &str, key: &str) -> Result<(), String>;
    fn delete(&self, provider_id: &str);
}

/// In-memory stand-in for tests.
#[derive(Default)]
pub struct MemoryVault(Mutex<HashMap<String, String>>);

impl MemoryVault {
    #[allow(dead_code)]
    pub fn with(keys: &[(&str, &str)]) -> Self {
        MemoryVault(Mutex::new(keys.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()))
    }
}

impl Vault for MemoryVault {
    fn get(&self, provider_id: &str) -> Option<String> {
        self.0.lock().unwrap().get(provider_id).cloned()
    }
    fn set(&self, provider_id: &str, key: &str) -> Result<(), String> {
        self.0.lock().unwrap().insert(provider_id.into(), key.into());
        Ok(())
    }
    fn delete(&self, provider_id: &str) {
        self.0.lock().unwrap().remove(provider_id);
    }
}

pub fn target(provider_id: &str) -> String {
    format!("{SERVICE}:{provider_id}")
}

/// Where Python's `keyring` put a key: the plain service name (when its user name is the
/// provider id), else "<id>@<service>" (an older key it moved aside).
fn legacy_targets(provider_id: &str) -> Vec<(String, Option<String>)> {
    LEGACY_SERVICES
        .iter()
        .flat_map(|service| {
            [(service.to_string(), Some(provider_id.to_string())), (format!("{provider_id}@{service}"), None)]
        })
        .collect()
}

#[cfg(windows)]
pub struct WinVault;

#[cfg(windows)]
impl Vault for WinVault {
    fn get(&self, provider_id: &str) -> Option<String> {
        if let Some((_, key)) = wincred::read(&target(provider_id)) {
            return Some(key);
        }
        for (old, user) in legacy_targets(provider_id) {
            let Some((found_user, key)) = wincred::read(&old) else { continue };
            if user.as_deref().is_some_and(|u| u != found_user) {
                continue;
            }
            if wincred::write(&target(provider_id), provider_id, &key) {
                wincred::delete(&old);
            }
            return Some(key);
        }
        None
    }

    fn set(&self, provider_id: &str, key: &str) -> Result<(), String> {
        if wincred::write(&target(provider_id), provider_id, key) {
            Ok(())
        } else {
            Err("Windows did not save the key in the Credential Manager".into())
        }
    }

    fn delete(&self, provider_id: &str) {
        wincred::delete(&target(provider_id));
        for (old, user) in legacy_targets(provider_id) {
            match (user, wincred::read(&old)) {
                (Some(user), Some((found, _))) if found == user => wincred::delete(&old),
                (None, Some(_)) => wincred::delete(&old),
                _ => {}
            }
        }
    }
}

#[cfg(windows)]
mod wincred {
    use windows_sys::Win32::Security::Credentials::{
        CredDeleteW, CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC,
    };

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn from_wide(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0;
        while *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }

    /// (user name, secret) of a generic credential.
    pub fn read(target: &str) -> Option<(String, String)> {
        let name = wide(target);
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0 || credential.is_null() {
                return None;
            }
            let c = &*credential;
            let secret = if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                None
            } else {
                let blob = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize);
                if blob.len() % 2 == 0 {
                    let units: Vec<u16> = blob.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                    String::from_utf16(&units).ok()
                } else {
                    String::from_utf8(blob.to_vec()).ok()
                }
            };
            let user = from_wide(c.UserName);
            CredFree(credential as *const _);
            secret.filter(|s| !s.is_empty()).map(|s| (user, s))
        }
    }

    pub fn write(target: &str, user: &str, secret: &str) -> bool {
        let mut name = wide(target);
        let mut user = wide(user);
        let mut blob: Vec<u8> = secret.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        let ok = unsafe {
            let mut credential: CREDENTIALW = std::mem::zeroed();
            credential.Type = CRED_TYPE_GENERIC;
            credential.TargetName = name.as_mut_ptr();
            credential.UserName = user.as_mut_ptr();
            credential.CredentialBlobSize = blob.len() as u32;
            credential.CredentialBlob = blob.as_mut_ptr();
            credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
            CredWriteW(&credential, 0) != 0
        };
        blob.iter_mut().for_each(|b| *b = 0);
        ok
    }

    pub fn delete(target: &str) {
        let name = wide(target);
        unsafe {
            CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_locations_are_checked_in_order() {
        let targets = legacy_targets("groq");
        assert_eq!(targets[0], ("PalEngine.LmApiManager".to_string(), Some("groq".to_string())));
        assert_eq!(targets[1], ("groq@PalEngine.LmApiManager".to_string(), None));
        assert_eq!(targets[3].0, "groq@PalEngine.LmOpenAiProvider");
        assert_eq!(target("groq"), "PalEngine.LmApiManager:groq");
    }

    #[cfg(windows)]
    #[test]
    fn windows_credential_round_trip_and_python_migration() {
        let id = format!("test-{}", rand::random::<u32>());
        let vault = WinVault;
        assert!(vault.get(&id).is_none());
        vault.set(&id, "sk-test-ünïcode-1234").unwrap();
        assert_eq!(vault.get(&id).as_deref(), Some("sk-test-ünïcode-1234"));
        vault.delete(&id);
        assert!(vault.get(&id).is_none());
        // A key where Python's keyring put an older one moves to the new name.
        let old = format!("{id}@PalEngine.LmOpenAiProvider");
        assert!(wincred::write(&old, &id, "sk-old-key-5678"));
        assert_eq!(vault.get(&id).as_deref(), Some("sk-old-key-5678"));
        assert!(wincred::read(&old).is_none());
        vault.delete(&id);
    }
}
