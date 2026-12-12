//! macOS Keychain storage for passwords, tokens and stream keys.
//! Items live under service "io.github.manjunani.kshan" with an account id such as
//! "dest:<uuid>", "youtube:refresh", "live:youtube:key".

use crate::error::{CamError, Result};
use security_framework::passwords;

pub const SERVICE: &str = "io.github.manjunani.kshan";

pub fn set_secret(account: &str, secret: &str) -> Result<()> {
    passwords::set_generic_password(SERVICE, account, secret.as_bytes())
        .map_err(|e| CamError::Keychain { msg: e.to_string() })
}

pub fn get_secret(account: &str) -> Result<Option<String>> {
    match passwords::get_generic_password(SERVICE, account) {
        Ok(bytes) => String::from_utf8(bytes)
            .map(Some)
            .map_err(|e| CamError::Keychain { msg: e.to_string() }),
        Err(e) if e.code() == -25300 => Ok(None), // errSecItemNotFound
        Err(e) => Err(CamError::Keychain { msg: e.to_string() }),
    }
}

pub fn delete_secret(account: &str) -> Result<()> {
    match passwords::delete_generic_password(SERVICE, account) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == -25300 => Ok(()),
        Err(e) => Err(CamError::Keychain { msg: e.to_string() }),
    }
}

/// Exported so Swift can store secrets the user types (stream keys, NAS passwords).
#[uniffi::export]
pub fn keychain_set(account: String, secret: String) -> Result<()> {
    set_secret(&account, &secret)
}

#[uniffi::export]
pub fn keychain_has(account: String) -> Result<bool> {
    Ok(get_secret(&account)?.is_some())
}

#[uniffi::export]
pub fn keychain_delete(account: String) -> Result<()> {
    delete_secret(&account)
}
