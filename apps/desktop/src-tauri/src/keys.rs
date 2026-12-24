//! Keys for language models are kept in the Keychain of macOS, never in Seatmate's own files.

use anyhow::Context;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};

const SERVICE: &str = "app.seatmate.desktop";
/// `errSecItemNotFound`
const NOT_FOUND: i32 = -25_300;

/// One key for each server, so that none is ever sent to another one.
pub trait Keys: Send + Sync {
    fn get(&self, origin: &str) -> anyhow::Result<Option<String>>;
    /// `None` removes the key.
    fn set(&self, origin: &str, secret: Option<&str>) -> anyhow::Result<()>;
}

pub struct Keychain;

impl Keys for Keychain {
    fn get(&self, origin: &str) -> anyhow::Result<Option<String>> {
        match get_generic_password(SERVICE, origin) {
            Ok(secret) => Ok(Some(String::from_utf8(secret).context("the key is damaged")?)),
            Err(error) if error.code() == NOT_FOUND => Ok(None),
            Err(error) => Err(error).context("reading the key from the Keychain"),
        }
    }

    fn set(&self, origin: &str, secret: Option<&str>) -> anyhow::Result<()> {
        let result = match secret {
            Some(secret) => set_generic_password(SERVICE, origin, secret.as_bytes()),
            None => delete_generic_password(SERVICE, origin),
        };
        match result {
            Err(error) if error.code() != NOT_FOUND => Err(error).context("using the Keychain"),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "uses the Keychain of whoever runs it"]
    fn the_keychain_keeps_replaces_and_forgets_a_key() {
        let origin = format!("http://seatmate-test-{}.invalid", std::process::id());
        let get = || Keychain.get(&origin).unwrap();
        assert_eq!(get(), None);
        for secret in ["test-key", "another-test-key"] {
            Keychain.set(&origin, Some(secret)).unwrap();
            assert_eq!(get().as_deref(), Some(secret));
        }
        Keychain.set(&origin, None).unwrap();
        assert_eq!(get(), None);
        Keychain.set(&origin, None).unwrap();
    }
}
