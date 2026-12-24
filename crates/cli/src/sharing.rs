use anyhow::{Result, ensure};
use clap::Subcommand;
use recursh_store::exchange::{
    BatchState, DeviceDetail, DeviceFiles, DeviceRow, Location, Operation, Output, Progress, Role,
    Status, SyncState,
};
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Subcommand)]
pub enum Devices {
    /// Start a group on this installation. Future executions publish automatically.
    Create,
    /// Request access after verifying the owner's full fingerprint.
    Join { owner: String },
    /// Show pairing steps or request access using a verified owner fingerprint.
    Pair { owner: Option<String> },
    /// List checkpoint and history files by device, optionally filtered by name or ID.
    Files {
        device: Option<String>,
        /// Emit one JSON object per device instead of the file listing.
        #[arg(long)]
        json: bool,
    },
    /// Show verified unexpired join requests.
    Pending,
    /// Approve a request after verifying the full fingerprint on the other device.
    Approve { device: String },
    /// Assign a private local alias (optional device defaults to this installation).
    Rename {
        device_or_name: String,
        name: Option<String>,
    },
    /// Show identity and membership details.
    Info { device: Option<String> },
    /// Hide a peer from local searches without revoking membership.
    Exclude { device: String },
    /// Resume including an approved peer in searches.
    Include { device: String },
    /// Remove a member from the group. Earlier copies may survive.
    Revoke { device: String },
}
impl From<Devices> for Operation {
    fn from(cmd: Devices) -> Self {
        match cmd {
            Devices::Exclude { device } => Self::Visibility(device, false),
            Devices::Include { device } => Self::Visibility(device, true),
            Devices::Create => Self::CreateGroup,
            Devices::Pair { owner: None } => Self::Pairing,
            Devices::Files { device, .. } => Self::Files(device),
            Devices::Join { owner } | Devices::Pair { owner: Some(owner) } => Self::Join(owner),
            Devices::Pending => Self::Pending,
            Devices::Approve { device } => Self::Approve(device),
            Devices::Info { device } => Self::Info(device),
            Devices::Rename {
                device_or_name,
                name,
            } => match name {
                Some(n) => Self::Rename(Some(device_or_name), n),
                None => Self::Rename(None, device_or_name),
            },
            Devices::Revoke { device } => Self::Revoke(device),
        }
    }
}

/// How a listing is presented. The store returns records; this decides columns,
/// line shape and whether a script gets a stable machine format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Table,
    Lines,
    Json,
}

const HOST_WIDTH: usize = 18;

fn clip(host: &str, width: usize) -> &str {
    host.char_indices()
        .nth(width)
        .map_or(host, |(at, _)| &host[..at])
}

const fn location_label(location: Location) -> &'static str {
    match location {
        Location::Local => "Local",
        Location::Peer => "Peer",
    }
}

const fn role_label(role: Role) -> &'static str {
    match role {
        Role::Local => "local",
        Role::Pending => "pending",
        Role::Revoked => "revoked",
        Role::Owner => "owner",
        Role::Member => "member",
    }
}

const fn status_label(status: Status) -> &'static str {
    match status {
        Status::LocalOnly => "local only",
        Status::Pending => "pending",
        Status::Revoked => "revoked",
        Status::NoCheckpoint => "no checkpoint",
        Status::Complete => "complete",
        Status::Incomplete => "incomplete",
        Status::Unauthenticated => "unauthenticated",
        Status::OlderRoster => "older roster",
        Status::CheckpointMissing => "checkpoint missing",
        Status::CheckpointRollback => "checkpoint rollback or conflict",
        Status::Busy => "busy, retry",
        Status::Unavailable => "inventory unavailable",
    }
}

const fn batch_suffix(state: BatchState) -> &'static str {
    match state {
        BatchState::Present => "",
        BatchState::Missing => "  missing",
        BatchState::Unauthenticated => "  unauthenticated",
    }
}

fn count(value: Option<usize>) -> String {
    value.map_or_else(|| "-".into(), |n| n.to_string())
}

fn identity(row: &DeviceRow) -> String {
    let alias = row.alias.as_deref().unwrap_or("-");
    let suffix = if row.excluded { "  excluded" } else { "" };
    format!(
        "{} {}  {:<8}  {alias}{suffix}",
        location_label(row.location),
        row.fingerprint,
        role_label(row.role),
    )
}

fn table(rows: &[DeviceRow]) -> String {
    let mut lines = vec![format!(
        "{:<5} {:<18} {:<8} {:<12} {:>7} {:>7}  STATUS",
        "", "HOSTNAME", "ROLE", "ID", "BATCHES", "MISSING"
    )];
    for row in rows {
        let alias = row
            .alias
            .as_ref()
            .map_or(String::new(), |name| format!("  alias={name}"));
        let hidden = if row.excluded { "  excluded" } else { "" };
        lines.push(format!(
            "{:<5} {:<18} {:<8} {:.12} {:>7} {:>7}  {}{alias}{hidden}",
            location_label(row.location),
            clip(&row.host, HOST_WIDTH),
            role_label(row.role),
            row.fingerprint,
            count(row.batches),
            count(row.missing),
            status_label(row.status),
        ));
    }
    lines.join("\n")
}

fn lines(rows: &[DeviceRow]) -> String {
    rows.iter()
        .map(|row| {
            format!(
                "{}  host={}  batches={}  missing={}  {}",
                identity(row),
                row.host,
                count(row.batches),
                count(row.missing),
                status_label(row.status),
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn detail(d: &DeviceDetail) -> String {
    let row = &d.row;
    let status = d.checkpoint.as_ref().map_or_else(
        || status_label(row.status).to_owned(),
        |checkpoint| {
            let audience = if checkpoint.older_membership {
                "  older membership"
            } else {
                ""
            };
            format!(
                "checkpoint {}  issued {}  {} batches  {} missing{audience}",
                checkpoint.sequence, checkpoint.issued, checkpoint.batches, checkpoint.missing
            )
        },
    );
    format!(
        "{}\nHostname {}\nWriter   {}\nSync     {status}",
        identity(row),
        row.host,
        row.writer
    )
}

fn files(list: &[DeviceFiles]) -> String {
    let mut lines = Vec::new();
    for device in list {
        lines.push(format!(
            "{}  {}  writer {}",
            device.host, device.fingerprint, device.writer
        ));
        let Some(checkpoint) = &device.checkpoint else {
            lines.push(format!("  {}", status_label(device.status)));
            continue;
        };
        lines.push(format!("  {checkpoint}"));
        for batch in &device.batches {
            lines.push(format!("  {}{}", batch.name, batch_suffix(batch.state)));
        }
    }
    lines.join("\n")
}

/// The one place this sentence is built, for `sync` and for `status`.
pub fn backlog(automatic: bool, last_sync: Option<u64>, pending_bytes: u64) -> String {
    let mode = if automatic { "automatic" } else { "manual" };
    let last = last_sync.map_or_else(
        || "never".to_owned(),
        |at| {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(at, |since| since.as_secs());
            format!("{}s ago", now.saturating_sub(at))
        },
    );
    format!("{mode}  {pending_bytes} bytes pending  last sync {last}")
}

pub fn sharing_line(state: &SyncState) -> String {
    if state.members == 0 {
        return state.membership.to_owned();
    }
    format!("{}  {} active", state.membership, state.members)
}

pub fn sync_line(state: &SyncState) -> String {
    if state.members == 0 || matches!(state.membership, "pending" | "revoked") {
        return state.membership.to_owned();
    }
    backlog(state.automatic, state.last_sync, state.pending_bytes)
}

fn devices(rows: &[DeviceRow], format: Format) -> String {
    match format {
        Format::Table => table(rows),
        _ => lines(rows),
    }
}

fn progress(p: &Progress, format: Format) -> String {
    let status = match (p.automatic, p.pending_bytes) {
        (Some(automatic), Some(pending)) => backlog(automatic, p.last_sync, pending),
        _ if p.role == Role::Local => "local only".to_owned(),
        _ => role_label(p.role).to_owned(),
    };
    if p.devices.is_empty() {
        status
    } else {
        format!("{status}\n{}", devices(&p.devices, format))
    }
}

fn row_json(row: &DeviceRow) -> serde_json::Value {
    serde_json::json!({
        "location": location_label(row.location),
        "fingerprint": row.fingerprint,
        "writer": row.writer,
        "role": role_label(row.role),
        "host": row.host,
        "names": row.names,
        "batches": row.batches,
        "missing": row.missing,
        "status": status_label(row.status),
        "alias": row.alias,
        "excluded": row.excluded,
    })
}

fn files_json(list: &[DeviceFiles]) -> serde_json::Value {
    serde_json::Value::Array(
        list.iter()
            .map(|device| {
                serde_json::json!({
                    "host": device.host,
                    "fingerprint": device.fingerprint,
                    "writer": device.writer,
                    "status": status_label(device.status),
                    "checkpoint": device.checkpoint,
                    "batches": device.batches.iter().map(|batch| serde_json::json!({
                        "name": batch.name,
                        "state": match batch.state {
                            BatchState::Present => "present",
                            BatchState::Missing => "missing",
                            BatchState::Unauthenticated => "unauthenticated",
                        },
                    })).collect::<Vec<_>>(),
                })
            })
            .collect(),
    )
}

fn json(output: &Output) -> Result<String> {
    let value = match output {
        Output::Text(text) => serde_json::json!({ "message": text }),
        Output::Devices(rows) => serde_json::Value::Array(rows.iter().map(row_json).collect()),
        Output::Detail(d) => {
            let mut value = row_json(&d.row);
            if let Some(checkpoint) = &d.checkpoint {
                value["checkpoint"] = serde_json::json!({
                    "sequence": checkpoint.sequence,
                    "issued": checkpoint.issued,
                    "batches": checkpoint.batches,
                    "missing": checkpoint.missing,
                    "older_membership": checkpoint.older_membership,
                });
            }
            value
        }
        Output::Files(list) => files_json(list),
        Output::Progress(p) => serde_json::json!({
            "role": role_label(p.role),
            "automatic": p.automatic,
            "pending_bytes": p.pending_bytes,
            "last_sync": p.last_sync,
            "devices": p.devices.iter().map(row_json).collect::<Vec<_>>(),
        }),
    };
    Ok(serde_json::to_string_pretty(&value)?)
}

/// # Errors
/// Fails only when a machine format cannot be serialised.
pub fn render(output: &Output, format: Format) -> Result<String> {
    if format == Format::Json {
        return json(output);
    }
    Ok(match output {
        Output::Text(text) => text.clone(),
        Output::Devices(rows) => devices(rows, format),
        Output::Detail(d) => detail(d),
        Output::Files(list) => files(list),
        Output::Progress(p) => progress(p, format),
    })
}

#[derive(Subcommand)]
pub enum Recovery {
    /// Generate an offline recovery key in a new private file.
    Create { key_file: Option<PathBuf> },
    /// Apply signed deletions that arrived after a restore.
    Reconcile {
        #[arg(long)]
        recovery_key: Option<PathBuf>,
        /// An additional exchange directory containing signed deletion markers.
        directory: Option<PathBuf>,
    },
    /// Test a recovery key against this installation or a backup.
    Verify {
        #[arg(long)]
        recovery_key: Option<PathBuf>,
        archive: Option<PathBuf>,
    },
}
pub fn path(value: Option<PathBuf>, prompt: &str) -> Result<PathBuf> {
    if let Some(p) = value {
        return Ok(p);
    }
    ensure!(io::stdin().is_terminal(), "supply a recovery file path");
    write!(io::stderr(), "{prompt}: ")?;
    io::stderr().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    ensure!(!input.trim().is_empty(), "empty file path");
    Ok(PathBuf::from(input.trim_end()))
}
impl Recovery {
    pub fn operation(self) -> Result<Operation> {
        Ok(match self {
            Self::Create { key_file } => Operation::Create(path(key_file, "New offline key file")?),
            Self::Reconcile {
                recovery_key,
                directory,
            } => Operation::Reconcile(path(recovery_key, "Recovery key file")?, directory),
            Self::Verify {
                archive: source,
                recovery_key: key,
            } => {
                let key = path(key, "Recovery key file")?;
                match source {
                    Some(file) => Operation::Verify(key, file),
                    None => Operation::CheckKey(key),
                }
            }
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn row(location: Location, host: &str, status: Status) -> DeviceRow {
        DeviceRow {
            location,
            fingerprint: "a".repeat(64),
            writer: "w".repeat(32),
            role: Role::Member,
            host: host.to_owned(),
            names: BTreeMap::new(),
            batches: Some(2),
            missing: Some(0),
            status,
            alias: None,
            excluded: false,
        }
    }

    #[test]
    fn table_lines_and_json_carry_the_same_facts() {
        let rows = vec![row(Location::Peer, "workstation", Status::Complete)];
        let table = render(&Output::Devices(rows.clone()), Format::Table).unwrap();
        let mut lines = table.lines();
        let header: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(
            header,
            ["HOSTNAME", "ROLE", "ID", "BATCHES", "MISSING", "STATUS"]
        );
        let cells: Vec<&str> = lines.next().unwrap().split_whitespace().collect();
        assert_eq!(cells[0], "Peer");
        assert_eq!(cells[1], "workstation");
        assert_eq!(cells[2], "member");
        assert_eq!(cells[3], "a".repeat(12));
        assert_eq!(cells[4], "2");
        assert_eq!(cells[5], "0");
        assert_eq!(cells[6], "complete");

        let line = render(&Output::Devices(rows.clone()), Format::Lines).unwrap();
        assert!(line.contains("host=workstation"));
        assert!(line.contains("batches=2"));
        assert!(line.contains("missing=0"));
        assert!(line.ends_with("complete"));
        assert!(line.contains(&"a".repeat(64)));

        let json = render(&Output::Devices(rows), Format::Json).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value[0]["location"], "Peer");
        assert_eq!(value[0]["host"], "workstation");
        assert_eq!(value[0]["status"], "complete");
        assert_eq!(value[0]["batches"], 2);
        assert_eq!(value[0]["missing"], 0);
    }

    #[test]
    fn only_the_table_clips_a_long_hostname() {
        let host = "h".repeat(40);
        let rows = vec![row(Location::Local, &host, Status::LocalOnly)];
        let table = render(&Output::Devices(rows.clone()), Format::Table).unwrap();
        assert!(table.contains(&"h".repeat(18)));
        assert!(!table.contains(&host));
        let line = render(&Output::Devices(rows), Format::Lines).unwrap();
        assert!(line.contains(&format!("host={host}")));
    }

    #[test]
    fn progress_follows_the_requested_listing_format() {
        let p = Progress {
            role: Role::Owner,
            automatic: Some(true),
            pending_bytes: Some(12),
            last_sync: None,
            devices: vec![row(Location::Peer, "workstation", Status::Complete)],
        };
        let table = render(&Output::Progress(p.clone()), Format::Table).unwrap();
        let lines = render(&Output::Progress(p), Format::Lines).unwrap();
        assert!(table.lines().next().unwrap().contains("12 bytes pending"));
        assert!(table.lines().nth(1).unwrap().contains("HOSTNAME"));
        assert!(
            table
                .lines()
                .nth(2)
                .unwrap()
                .starts_with("Peer  workstation")
        );
        assert!(lines.lines().next().unwrap().contains("12 bytes pending"));
        assert!(lines.lines().nth(1).unwrap().contains("host=workstation"));
    }

    #[test]
    fn one_formatter_builds_the_backlog_sentence() {
        let state = SyncState {
            members: 2,
            membership: "owner",
            automatic: true,
            pending_bytes: 7,
            last_sync: None,
        };
        assert_eq!(
            sync_line(&state),
            "automatic  7 bytes pending  last sync never"
        );
        assert_eq!(sharing_line(&state), "owner  2 active");
        let pending = SyncState {
            membership: "pending",
            ..state
        };
        assert_eq!(sync_line(&pending), "pending");
    }

    #[test]
    fn files_report_a_status_instead_of_a_listing_without_a_checkpoint() {
        let listed = DeviceFiles {
            host: "workstation-example".into(),
            fingerprint: "a".repeat(64),
            writer: "w".repeat(32),
            status: Status::CheckpointRollback,
            checkpoint: None,
            batches: Vec::new(),
        };
        let rendered = render(&Output::Files(vec![listed]), Format::Lines).unwrap();
        assert!(rendered.ends_with("  checkpoint rollback or conflict"));
    }
}
