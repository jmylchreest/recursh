use super::{Event, Root, Store, cached, display};
use anyhow::Result;
use std::{
    io::{self, Write},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn age(us: i64) -> String {
    if us == 0 {
        return "?".into();
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let Ok(start) = u64::try_from(us / 1_000_000) else {
        return "?".into();
    };
    let Some(s) = now.checked_sub(start) else {
        return "future".into();
    };
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}
pub fn line(e: &Event) -> String {
    let result = if e.exit == -1 {
        "?".into()
    } else if e.exit == 0 {
        "ok".to_owned()
    } else {
        format!("!{}", e.exit)
    };
    format!(
        "{:>6}  {:<14.14}  {:>5}  {}",
        age(e.start_us),
        display(&e.host),
        result,
        display(&e.command)
    )
}

pub fn status(store: Option<&Store>, verbose: bool, json: bool) -> Result<()> {
    let mut report = serde_json::Map::new();
    let mut lines = Vec::new();
    match store.map(Store::identity).transpose() {
        Err(recursh_store::Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return status(None, verbose, json);
        }
        Ok(None) => {
            report.insert("initialized".into(), false.into());
            lines.push(
                "Not initialised. Source the shell integration or run recursh unlock.".to_owned(),
            );
        }
        Err(e) => return Err(e.into()),
        Ok(Some(id)) => {
            let store = store.ok_or(recursh_store::Error::Invalid)?;
            let key = cached(&id).ok();
            let backend = if id.system() {
                if cfg!(target_os = "macos") {
                    "Keychain"
                } else {
                    "Secret Service"
                }
            } else {
                "passphrase"
            };
            let access = if key.is_some() { "unlocked" } else { "locked" };
            let host = gethostname::gethostname().to_string_lossy().into_owned();
            report.insert("initialized".into(), true.into());
            report.insert("writer".into(), id.writer().into());
            report.insert("host".into(), host.clone().into());
            report.insert("backend".into(), backend.into());
            report.insert("access".into(), access.into());
            report.insert("scanner".into(), "built-in rules".into());
            lines.push(format!(
                "Device      {}  {}",
                display(&host),
                &id.writer()[..8]
            ));
            lines.push(format!("Security    {backend}  {access}"));
            if let Some(key) = key {
                let state = store.summary(&id, &key)?;
                if let Some(name) = &state.alias {
                    lines.push(format!("Alias       {}", display(name)));
                }
                lines.push(format!("History     {} executions", state.executions));
                lines.push(format!("Sharing     {}", state.sharing()));
                lines.push(format!("Sync        {}", state.progress()));
                lines.push(format!(
                    "Recovery    {}",
                    if state.recovery {
                        "configured"
                    } else {
                        "not configured"
                    }
                ));
                if verbose {
                    lines.push(format!("Journal     {} bytes", state.journal_bytes));
                }
                report.insert("local".into(), serde_json::to_value(state)?);
            }
            lines.push("Scanner     built-in rules".into());
            store.validate(&id)?;
        }
    }
    if verbose {
        let mut paths = serde_json::Map::new();
        for (label, root) in [
            ("state", Root::State),
            ("config", Root::Config),
            ("data", Root::Data),
            ("cache", Root::Cache),
        ] {
            let path = root.resolve()?.to_string_lossy().into_owned();
            lines.push(format!("{label:<12}{}", display(&path)));
            paths.insert(label.into(), path.into());
        }
        report.insert("paths".into(), paths.into());
    }
    let text = if json {
        serde_json::to_string(&report)?
    } else {
        lines.join("\n")
    };
    Ok(writeln!(io::stdout(), "{text}")?)
}
