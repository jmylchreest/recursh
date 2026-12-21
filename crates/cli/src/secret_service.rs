//! Never unlock a collection or invoke an authentication prompt from a reader.
use anyhow::{Result, ensure};
use recursh_store::Key;
use secret_service::{EncryptionType, blocking::SecretService};
use std::collections::HashMap;
use zeroize::Zeroizing;

fn attributes(account: &str) -> HashMap<&str, &str> {
    HashMap::from([
        ("application", "com.jmylchreest.recursh"),
        ("account", account),
    ])
}

pub fn create(account: &str, key: &Key) -> Result<()> {
    let service = SecretService::connect(EncryptionType::Dh)?;
    let existing = service.search_items(attributes(account))?;
    ensure!(
        existing.unlocked.is_empty() && existing.locked.is_empty(),
        "credential already exists"
    );
    let collection = service.get_default_collection()?;
    collection.ensure_unlocked()?;
    collection.create_item(
        "Recursh local history",
        attributes(account),
        &**key,
        false,
        "application/octet-stream",
    )?;
    Ok(())
}

pub fn get(account: &str) -> Result<Key> {
    let service = SecretService::connect(EncryptionType::Dh)?;
    let found = service.search_items(attributes(account))?;
    ensure!(found.locked.is_empty(), "credential locked");
    let [item] = found.unlocked.as_slice() else {
        anyhow::bail!("missing or ambiguous credential")
    };
    let data = Zeroizing::new(item.get_secret()?);
    let mut key = Key::default();
    ensure!(data.len() == key.len(), "invalid credential");
    key.copy_from_slice(&data);
    Ok(key)
}
