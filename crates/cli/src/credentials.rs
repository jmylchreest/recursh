use anyhow::{Result, ensure};
use recursh_store::Key;
use std::{
    io::Write,
    process::{Command, Stdio},
    time::Duration,
};
use wait_timeout::ChildExt;
use zeroize::Zeroizing;

fn call(args: &[&str], input: Option<&[u8]>) -> Result<Zeroizing<Vec<u8>>> {
    let mut child = Command::new("/usr/bin/keyctl")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut pipe) = child.stdin.take()
        && let Some(data) = input
    {
        pipe.write_all(data)?;
    }
    if child.wait_timeout(Duration::from_millis(150))?.is_none() {
        let _ = child.kill();
        child.wait()?;
        anyhow::bail!("session keyring timed out")
    }
    let out = child.wait_with_output()?;
    ensure!(
        out.status.success(),
        "session keyring unavailable or locked"
    );
    Ok(Zeroizing::new(out.stdout))
}

fn lookup(account: &str) -> Result<String> {
    let data = call(&["search", "@s", "user", account], None)?;
    Ok(std::str::from_utf8(&data)?
        .trim()
        .parse::<u32>()?
        .to_string())
}

pub fn save(account: &str, key: &Key) -> Result<()> {
    let id = call(&["padd", "user", account, "@s"], Some(&**key))?;
    let id = std::str::from_utf8(&id)?.trim();
    // Updating an existing key must also clear any previous eight-hour timer.
    if let Err(e) = call(&["timeout", id, "0"], None) {
        let _ = call(&["revoke", id], None);
        return Err(e);
    }
    Ok(())
}
pub fn get(account: &str) -> Result<Key> {
    let data = call(&["pipe", &lookup(account)?], None)?;
    let mut key = Key::default();
    ensure!(data.len() == key.len(), "invalid session key");
    key.copy_from_slice(&data);
    Ok(key)
}
pub fn forget(account: &str) -> Result<()> {
    call(&["revoke", &lookup(account)?], None)?;
    Ok(())
}
