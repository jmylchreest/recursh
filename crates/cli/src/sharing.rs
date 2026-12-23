use anyhow::{Result, ensure};
use clap::Subcommand;
use recursh_store::exchange::Operation;
use std::{
    io::{self, IsTerminal, Write},
    path::PathBuf,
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
    Files { device: Option<String> },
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
            Devices::Files { device } => Self::Files(device),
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
