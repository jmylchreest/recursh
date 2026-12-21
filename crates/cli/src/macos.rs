use anyhow::{Result, ensure};
use recursh_store::Key;
use security_framework::{
    os::macos::keychain::SecKeychain,
    passwords::{delete_generic_password, get_generic_password, set_generic_password},
};
use zeroize::Zeroizing;

const SERVICE: &str = "com.jmylchreest.recursh.local";
pub fn save(account: &str, key: &Key) -> Result<()> {
    set_generic_password(SERVICE, account, &**key)?;
    Ok(())
}
pub fn get(account: &str) -> Result<Key> {
    let _guard = SecKeychain::disable_user_interaction()?;
    let data = Zeroizing::new(get_generic_password(SERVICE, account)?);
    let mut key = Key::default();
    ensure!(data.len() == key.len(), "invalid keychain entry");
    key.copy_from_slice(&data);
    Ok(key)
}
pub fn forget(account: &str) -> Result<()> {
    delete_generic_password(SERVICE, account)?;
    Ok(())
}
