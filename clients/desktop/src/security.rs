#[cfg(any(windows, target_vendor = "apple"))]
use keyring::Entry;
#[cfg(not(target_os = "android"))]
use rble_core::{Error, Result, ServerAddress};

#[cfg(any(windows, target_vendor = "apple"))]
fn entry(server: &ServerAddress) -> Result<Entry> {
    Entry::new("top.trih.rble.session", server.host()).map_err(|_| Error::Cache)
}
#[cfg(any(windows, target_vendor = "apple"))]
pub fn read(server: &ServerAddress) -> Result<String> {
    entry(server)?.get_password().map_err(|error| match error {
        keyring::Error::NoEntry => Error::Revoked,
        _ => Error::Cache,
    })
}
#[cfg(any(windows, target_vendor = "apple"))]
pub fn store(server: &ServerAddress, token: Option<&str>) -> Result<()> {
    let slot = entry(server)?;
    match token {
        Some(token) => slot.set_password(token).map_err(|_| Error::Cache),
        None => match slot.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            _ => Err(Error::Cache),
        },
    }
}
#[cfg(not(any(windows, target_vendor = "apple", target_os = "android")))]
pub fn store(_: &ServerAddress, _: Option<&str>) -> Result<()> {
    Err(Error::Cache)
}
#[cfg(not(any(windows, target_vendor = "apple", target_os = "android")))]
pub fn read(_: &ServerAddress) -> Result<String> {
    Err(Error::Cache)
}

#[cfg(target_os = "android")]
pub use crate::android::{read, store};
