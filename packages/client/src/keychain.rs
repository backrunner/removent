//! Password storage for saved connections.
//!
//! `connections.json` only records that a password exists (`password_hint`);
//! the secret lives in the platform credential store, keyed by
//! the bookmark's versioned `password_key`. Items created by this app are readable by it
//! without an interactive prompt when the credential store is unlocked.

use removent_core::{CoreError, Result};

/// Generic-password service name; shows as the item name in Keychain Access.
/// Matches the app bundle identifier.
const SERVICE: &str = "com.alkinum.removent";

fn err(e: impl std::fmt::Display) -> CoreError {
    CoreError::SecureStore(e.to_string())
}

/// Create or update the stored password for an item account.
pub fn store(account: &str, password: &str) -> Result<()> {
    store_imp(account, password).map_err(err)
}

/// Read the stored password; `Ok(None)` when no item exists.
pub fn load(account: &str) -> Result<Option<String>> {
    match load_imp(account) {
        Ok(bytes) => Ok(Some(
            String::from_utf8(bytes).map_err(|e| CoreError::SecureStore(e.to_string()))?,
        )),
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) => Err(err(e)),
    }
}

/// Delete the stored password; a missing item is not an error.
pub fn delete(account: &str) -> Result<()> {
    match delete_imp(account) {
        Ok(()) => Ok(()),
        Err(e) if is_not_found(&e) => Ok(()),
        Err(e) => Err(err(e)),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
type StoreError = security_framework::base::Error;

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn is_not_found(e: &StoreError) -> bool {
    e.code() == security_framework_sys::base::errSecItemNotFound
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn store_imp(account: &str, password: &str) -> std::result::Result<(), StoreError> {
    security_framework::passwords::set_generic_password(SERVICE, account, password.as_bytes())
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn load_imp(account: &str) -> std::result::Result<Vec<u8>, StoreError> {
    use security_framework::passwords::{PasswordOptions, generic_password};
    generic_password(PasswordOptions::new_generic_password(SERVICE, account))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn delete_imp(account: &str) -> std::result::Result<(), StoreError> {
    security_framework::passwords::delete_generic_password(SERVICE, account)
}

#[cfg(any(windows, target_os = "linux"))]
type StoreError = keyring::Error;

#[cfg(any(windows, target_os = "linux"))]
fn is_not_found(e: &StoreError) -> bool {
    matches!(e, keyring::Error::NoEntry)
}

#[cfg(windows)]
mod windows;

#[cfg(windows)]
use windows::store as store_imp;

#[cfg(target_os = "linux")]
fn store_imp(account: &str, password: &str) -> std::result::Result<(), StoreError> {
    keyring::Entry::new(SERVICE, account)?.set_password(password)
}

#[cfg(any(windows, target_os = "linux"))]
fn load_imp(account: &str) -> std::result::Result<Vec<u8>, StoreError> {
    keyring::Entry::new(SERVICE, account)?
        .get_password()
        .map(String::into_bytes)
}

#[cfg(any(windows, target_os = "linux"))]
fn delete_imp(account: &str) -> std::result::Result<(), StoreError> {
    keyring::Entry::new(SERVICE, account)?.delete_credential()
}

#[cfg(target_os = "android")]
mod android {
    use std::sync::{Arc, OnceLock};

    pub trait AndroidKeychain: Send + Sync {
        fn store(&self, account: &str, password: &str) -> Result<(), String>;
        fn load(&self, account: &str) -> Result<Option<String>, String>;
        fn delete(&self, account: &str) -> Result<(), String>;
    }

    static PROVIDER: OnceLock<Arc<dyn AndroidKeychain>> = OnceLock::new();

    pub fn set_provider(provider: Arc<dyn AndroidKeychain>) {
        let _ = PROVIDER.set(provider);
    }

    pub(super) fn provider() -> Result<&'static dyn AndroidKeychain, String> {
        PROVIDER
            .get()
            .map(|p| p.as_ref())
            .ok_or_else(|| "Android Keystore bridge not initialized".to_string())
    }
}

#[cfg(target_os = "android")]
pub use android::{AndroidKeychain, set_provider as set_android_keychain};

#[cfg(target_os = "android")]
#[derive(Debug)]
enum StoreError {
    NotFound,
    Other(String),
}

#[cfg(target_os = "android")]
impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "credential not found"),
            Self::Other(msg) => write!(f, "{msg}"),
        }
    }
}

#[cfg(target_os = "android")]
fn is_not_found(e: &StoreError) -> bool {
    matches!(e, StoreError::NotFound)
}

#[cfg(target_os = "android")]
fn store_imp(account: &str, password: &str) -> std::result::Result<(), StoreError> {
    android::provider()
        .map_err(StoreError::Other)?
        .store(account, password)
        .map_err(StoreError::Other)
}

#[cfg(target_os = "android")]
fn load_imp(account: &str) -> std::result::Result<Vec<u8>, StoreError> {
    match android::provider()
        .map_err(StoreError::Other)?
        .load(account)
        .map_err(StoreError::Other)?
    {
        Some(value) => Ok(value.into_bytes()),
        None => Err(StoreError::NotFound),
    }
}

#[cfg(target_os = "android")]
fn delete_imp(account: &str) -> std::result::Result<(), StoreError> {
    android::provider()
        .map_err(StoreError::Other)?
        .delete(account)
        .map_err(StoreError::Other)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    // Touches the real login keychain — run manually with `cargo test -p
    // removent-client keychain -- --ignored`.
    #[test]
    #[ignore]
    fn store_load_delete_round_trip() {
        let account = format!("test-{:x}", rand::random::<u64>());
        store(&account, "hunter2").unwrap();
        assert_eq!(load(&account).unwrap().as_deref(), Some("hunter2"));
        store(&account, "hunter3").unwrap();
        assert_eq!(load(&account).unwrap().as_deref(), Some("hunter3"));
        delete(&account).unwrap();
        assert_eq!(load(&account).unwrap(), None);
    }
}
