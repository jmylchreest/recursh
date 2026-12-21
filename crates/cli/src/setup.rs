use super::{Identity, Key, Store, activate, password};
#[cfg(target_os = "macos")]
use crate::credentials::{get, save as create};
#[cfg(target_os = "linux")]
use crate::secret_service::{create, get};
use anyhow::{Context, Result, ensure};

pub fn system_key(id: &Identity) -> Result<Key> {
    get(&id.account()).context("system credential unavailable, unlock the credential store")
}

pub fn initialize(store: &Store, passphrase: bool) -> Result<()> {
    match store.identity() {
        Ok(_) => anyhow::bail!("already initialised"),
        Err(recursh_store::Error::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if let Some(id) = store.pending()? {
        ensure!(!passphrase, "a system credential installation is pending");
        let checked = system_key(&id)?;
        store.finish(&id, Some(&checked))?;
        return Ok(store.provision(&id, &checked)?);
    }
    if passphrase {
        let pass = password("New Recursh passphrase: ")?;
        ensure!(pass.len() >= 12, "use at least 12 bytes");
        ensure!(
            pass == password("Confirm passphrase: ")?,
            "passphrases differ"
        );
        let (id, key) = store.setup(pass.as_bytes())?;
        store.provision(&id, &key)?;
        return activate(store, &id, &key);
    }
    let (id, key) = store.reserve()?;
    if let Err(e) = create(&id.account(), &key) {
        store.finish(&id, None)?;
        return Err(e).context("system credential setup failed, unlock your keychain or run recursh unlock --passphrase");
    }
    let checked = system_key(&id)?;
    ensure!(checked == key, "credential readback failed");
    store.finish(&id, Some(&checked))?;
    store.provision(&id, &checked)?;
    Ok(())
}
