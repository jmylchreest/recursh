//! Foreground CLI and noninteractive shell capture.
mod color;
mod config;
mod console;
#[cfg_attr(target_os = "macos", path = "macos.rs")]
mod credentials;
mod filter;
mod import;
mod matching;
mod picker;
#[cfg(feature = "relay")]
mod relay;
#[cfg(target_os = "linux")]
mod secret_service;
mod setup;
mod sharing;
mod shells;
mod suggest;
use recursh_store::exchange::Operation;

use anyhow::{Context, Result, ensure};
use clap::{Args, Parser, Subcommand};
use recursh_core::{Event, display, paths::Root};
use recursh_store::{Identity, Key, Store, identifier};
use std::{
    env,
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
};
use zeroize::Zeroizing;

/// The crate version, plus build metadata naming the commit when built from git.
const VERSION: &str = concat!(env!("CARGO_PKG_VERSION"), env!("RECURSH_GIT_SUFFIX"));

#[derive(Parser)]
#[command(
    name = "recursh",
    version = VERSION,
    about = "Local encrypted shell history. Run without arguments for live search."
)]
struct Cli {
    #[command(subcommand)]
    action: Option<Action>,
}
#[derive(Subcommand)]
enum Action {
    #[command(hide = true, name = "__hook")]
    Hook {
        #[arg(value_parser=["initialize","capture","select","publish","suggest"])]
        mode: String,
        #[arg(long, default_value = "zsh")]
        shell: String,
    },
    /// Find distinct commands matching all fragments.
    Search {
        /// Override the matching mode.
        #[arg(long, value_enum)]
        mode: Option<matching::Mode>,
        /// Rank fuzzy matches (implies fuzzy mode).
        #[arg(long, value_enum)]
        ranking: Option<matching::Ranking>,
        /// Keep repeated executions.
        #[arg(long)]
        all: bool,
        /// Open the terminal picker with this query.
        #[arg(short, long, conflicts_with = "json")]
        interactive: bool,
        #[command(flatten)]
        view: View,
        #[arg(default_value = "")]
        query: String,
    },
    /// Show individual executions, including repeats.
    History {
        #[command(flatten)]
        view: View,
    },
    /// Count executions by exact command.
    Stats {
        #[arg(value_parser=["top"])]
        kind: String,
        #[command(flatten)]
        view: View,
    },
    /// Import an exported history file into local-only storage.
    Import(import::Options),
    /// Print the shell integration for explicit sourcing.
    Init {
        #[arg(value_parser=shells::names())]
        shell: String,
        /// Register the widget without replacing Ctrl-R.
        #[arg(long)]
        no_bind: bool,
    },
    /// Unlock the installation for unattended capture.
    Unlock {
        /// Initialise a fresh installation with a local passphrase.
        #[arg(long)]
        passphrase: bool,
    },
    /// Disable unattended access until explicit unlock.
    Lock,
    /// Report installation and credential availability.
    Status {
        #[arg(short, long)]
        verbose: bool,
        #[arg(long)]
        json: bool,
    },
    /// List devices, manage membership and set local names.
    Devices {
        #[command(subcommand)]
        command: Option<sharing::Devices>,
        /// Emit one JSON object per device instead of a table or line.
        #[arg(long)]
        json: bool,
    },
    /// Publish encrypted history or check local exchange progress.
    Sync {
        /// Combine small published batches from this writer without flushing pending history.
        #[arg(long, conflicts_with_all = ["status", "auto", "manual"])]
        compact: bool,
        /// Preview compaction without changing published files.
        #[arg(long, requires = "compact")]
        dry_run: bool,
        /// Show the publication mode and local backlog.
        #[arg(long,conflicts_with_all=["auto","manual"])]
        status: bool,
        /// Enable automatic publication from the current journal end.
        #[arg(long, conflicts_with = "manual")]
        auto: bool,
        /// Publish only when sync is explicitly invoked.
        #[arg(long)]
        manual: bool,
    },
    /// Write an encrypted snapshot for your offline recovery key.
    Backup { file: PathBuf },
    /// Restore a snapshot or exchange directory into a fresh installation.
    Restore {
        file: PathBuf,
        #[arg(long)]
        recovery_key: Option<PathBuf>,
    },
    /// Check local records for sensitive content without printing commands.
    Audit {
        #[arg(long)]
        shared: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove one local execution by its full ID.
    Purge {
        #[arg(long)]
        event: String,
        #[arg(long)]
        dry_run: bool,
    },
    /// Manage offline recovery keys and snapshots.
    #[command(subcommand)]
    Recovery(sharing::Recovery),
    /// Discover peers, pair via PAKE, and sync through a `recursh-relay` server.
    #[cfg(feature = "relay")]
    Relay {
        #[command(subcommand)]
        command: relay::RelayCommand,
    },
}
#[derive(Args, Default)]
struct Scope {
    /// Search all verified history even when `RECURSH_SCOPE=local`.
    #[arg(long, conflicts_with = "local")]
    shared: bool,
    /// Limit search to this installation and its restored history.
    #[arg(long)]
    local: bool,
}
#[derive(Args, Default)]
struct View {
    #[arg(skip)]
    mode: Option<matching::Mode>,
    #[arg(skip)]
    ranking: Option<matching::Ranking>,
    #[arg(skip)]
    picker_host: Option<String>,
    #[command(flatten)]
    filters: filter::Filters,
    #[command(flatten)]
    scope: Scope,
    /// Only include successful executions.
    #[arg(long)]
    success: bool,
    /// Match a recorded hostname exactly. Repeat to include more hosts.
    #[arg(long)]
    host: Vec<String>,
    #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u32).range(1..=10000))]
    limit: u32,
    /// Write one JSON record per line.
    #[arg(long)]
    json: bool,
}
impl Scope {
    fn global(&self) -> Result<bool> {
        if self.shared || self.local {
            return Ok(self.shared);
        }
        Ok(config::Config::load()?.global())
    }
}
impl View {
    fn local_host(&self) -> Option<&str> {
        if self.scope.shared {
            None
        } else {
            self.picker_host.as_deref()
        }
    }
    fn eligible(&self, e: &recursh_core::EventRef<'_>) -> bool {
        (!self.success || e.exit == 0)
            && self.local_host().is_none_or(|host| host == e.hostname())
            && (self.host.is_empty() || self.host.iter().any(|h| e.matches_host(h)))
    }
}
fn password(prompt: &str) -> Result<Zeroizing<String>> {
    Ok(Zeroizing::new(rpassword::prompt_password(prompt)?))
}
fn activate(store: &Store, id: &Identity, key: &Key) -> Result<()> {
    let account = id.account();
    credentials::save(&account, key)
        .context("key cache unavailable, foreground reads remain available with a passphrase")?;
    if let Err(e) = store.set_active(id, true) {
        let _ = credentials::forget(&account);
        return Err(e.into());
    }
    Ok(())
}
fn cached(id: &Identity) -> Result<Key> {
    ensure!(id.active(), "locked");
    if id.system() {
        return setup::system_key(id);
    }
    credentials::get(&id.account())
}

fn capture(store: &Store, id: &Identity, shell: &str) -> Result<()> {
    if env::var_os("RECURSH_PRIVATE").is_some() {
        return Ok(());
    }
    let mut data = String::new();
    io::stdin()
        .take(131_073)
        .read_to_string(&mut data)
        .context("expected UTF-8 capture")?;
    ensure!(data.len() <= 131_072, "capture too large");
    let [
        command,
        logical,
        physical,
        host,
        session,
        version,
        exe,
        start,
        end,
        status,
    ]: [&str; 10] = data
        .split('\0')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| anyhow::anyhow!("invalid capture"))?;
    let start_us = start.parse::<i64>()?;
    let duration_us = end
        .parse::<i64>()?
        .saturating_sub(start_us)
        .max(0)
        .cast_unsigned();
    let event = Event {
        writer: id.writer().into(),
        id: identifier()?,
        command: command.into(),
        logical: logical.into(),
        physical: (!physical.is_empty()).then(|| physical.into()),
        user: ["USER", "LOGNAME", "USERNAME"]
            .iter()
            .find_map(|key| std::env::var(key).ok().filter(|s| !s.is_empty())),
        host: host.into(),
        session: session.into(),
        shell: shell.into(),
        version: version.into(),
        executable: exe.into(),
        start_us,
        duration_us: Some(duration_us),
        exit: status.parse()?,
    };
    let key = cached(id)?;
    match store.capture(id, &key, &event) {
        Err(recursh_store::Error::Busy) => std::process::exit(75),
        Err(recursh_store::Error::Policy(recursh_core::Error::Private)) => std::process::exit(77),
        result => result?,
    }
    // The capture is durable even when the directory transport is unavailable.
    if store.publication_due(&key).unwrap_or(false)
        && let Ok(bin) = env::current_exe()
    {
        use std::process::{Command, Stdio};
        // A short-lived helper rechecks membership and the cursor under the exchange lock.
        let _child = Command::new(bin)
            .args(["__hook", "publish"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
    Ok(())
}

/// # Errors
/// Reports command, credential, storage and terminal errors to the caller.
pub fn run() -> Result<()> {
    let action = Cli::parse().action.unwrap_or_else(|| Action::Search {
        mode: None,
        ranking: None,
        interactive: io::stdin().is_terminal() && io::stdout().is_terminal(),
        query: String::new(),
        all: false,
        view: View {
            limit: 20,
            ..View::default()
        },
    });
    let mut out = io::stdout();
    if let Action::Init { no_bind, shell } = action {
        let script = shells::script(&shell)?;
        for line in script
            .lines()
            .filter(|line| !no_bind || !shells::binding(line))
        {
            writeln!(out, "{line}")?;
        }
        return Ok(());
    }
    if matches!(&action, Action::Hook{mode,..} if mode=="capture" || mode=="suggest") {
        // The shell must regain its prompt even if a credential provider stalls.
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(1));
            std::process::exit(124);
        });
    }
    let root = Root::State.resolve()?;
    if let Action::Status { verbose, json } = action {
        let store = if root.try_exists()? {
            Some(Store::new(root)?)
        } else {
            None
        };
        return console::status(store.as_ref(), verbose, json);
    }
    let store = Store::new(Root::State.resolve()?)?;
    if matches!(&action,Action::Hook{mode,..} if mode=="initialize") {
        return if store.identity().is_ok() {
            Ok(())
        } else {
            setup::initialize(&store, false)
        };
    }
    let id = match store.identity() {
        Err(recursh_store::Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            if let Action::Unlock { passphrase } = action {
                return setup::initialize(&store, passphrase);
            }
            anyhow::bail!("source the shell integration or run recursh unlock first")
        }
        result => result?,
    };
    dispatch(action, &store, &id)
}

fn dispatch(action: Action, store: &Store, id: &Identity) -> Result<()> {
    let mut out = io::stdout();
    match action {
        Action::Import(opts) => return opts.run(store, id, &cached(id)?),
        #[cfg(feature = "relay")]
        Action::Relay { command } => {
            return relay::run(command, store, id, &cached(id)?);
        }
        Action::Lock => {
            store.set_active(id, false)?;
            if !id.system() && id.active() && credentials::forget(&id.account()).is_err() {
                writeln!(
                    io::stderr(),
                    "Locked. Could not confirm cached key removal."
                )?;
            }
            return Ok(());
        }
        Action::Unlock { passphrase } => {
            ensure!(
                !passphrase || !id.system(),
                "already using system credentials"
            );
            if id.system() {
                let key = setup::system_key(id)?;
                store.provision(id, &key)?;
                store.set_active(id, true)?;
                return Ok(());
            }
            return activate(
                store,
                id,
                &id.unwrap_key(password("Passphrase: ")?.as_bytes())?,
            );
        }
        Action::Hook {
            ref mode,
            ref shell,
        } if mode == "capture" => return capture(store, id, shell),
        Action::Hook { ref mode, .. } if mode == "publish" => {
            return Ok(store.opportunistic(id, &cached(id)?, &Root::Data.resolve()?)?);
        }
        Action::Search { .. }
        | Action::History { .. }
        | Action::Stats { .. }
        | Action::Audit { .. }
        | Action::Hook { .. } => return read_history(action, store, id),
        _ => {}
    }
    let json = matches!(
        &action,
        Action::Devices { json: true, .. }
            | Action::Devices {
                command: Some(sharing::Devices::Files { json: true, .. }),
                ..
            }
    );
    let op = match action {
        Action::Devices { command, .. } => command.map_or(Operation::Devices, Into::into),
        Action::Sync {
            compact: true,
            dry_run,
            ..
        } => Operation::Compact { dry_run },
        Action::Sync { status: true, .. } => Operation::Progress,
        Action::Sync { auto: true, .. } => Operation::Automatic(true),
        Action::Sync { manual: true, .. } => Operation::Automatic(false),
        Action::Sync { .. } => Operation::Sync,
        Action::Purge { event, dry_run } => Operation::Purge(event, dry_run),
        Action::Backup { file } => Operation::Backup(file),
        Action::Restore { file, recovery_key } => {
            Operation::Restore(sharing::path(recovery_key, "Recovery key file")?, file)
        }
        Action::Recovery(cmd) => cmd.operation()?,
        _ => unreachable!(),
    };
    let key = cached(id)?;
    store.provision(id, &key)?;
    let output = store.exchange(id, &key, &Root::Data.resolve()?, op)?;
    let format = if json {
        sharing::Format::Json
    } else if io::stdout().is_terminal() {
        sharing::Format::Table
    } else {
        sharing::Format::Lines
    };
    writeln!(out, "{}", sharing::render(&output, format)?)?;
    Ok(())
}

fn read_key(action: &Action, id: &Identity) -> Result<Key> {
    match cached(id) {
        Ok(k) => Ok(k),
        Err(_)
            if !id.system()
                && !matches!(action, Action::Hook { .. })
                && io::stdin().is_terminal() =>
        {
            Ok(id.unwrap_key(password("Passphrase (one read): ")?.as_bytes())?)
        }
        Err(_) => anyhow::bail!("locked, run recursh unlock"),
    }
}
fn history_scope(
    action: &Action,
    store: &Store,
    id: &Identity,
    key: &Key,
) -> Result<(bool, Option<PathBuf>)> {
    let global = match action {
        Action::Audit { shared, .. } => *shared,
        Action::Search { view, .. } | Action::History { view } | Action::Stats { view, .. } => {
            view.scope.global()?
        }
        _ => Scope::default().global()?,
    };
    // Global is a search preference even when no peer exchange exists yet.
    let shared = global && (matches!(action, Action::Audit { .. }) || store.enrolled(id, key)?);
    let dir = shared.then(|| Root::Data.resolve()).transpose()?;
    Ok((global, dir))
}

fn read_history(action: Action, store: &Store, id: &Identity) -> Result<()> {
    let mut out = io::stdout();
    let key = read_key(&action, id)?;
    if matches!(&action,Action::Hook{mode,..} if mode=="suggest") {
        return suggest::run(&action, store, id, &key);
    }
    let (global, dir) = history_scope(&action, store, id, &key)?;
    let open = |progress| {
        picker::loading(progress, || {
            recursh_store::LiveHistory::cached(
                store,
                id,
                &key,
                dir.clone(),
                Root::Cache.resolve().ok(),
            )
        })
    };
    let check = || store.validate(id);
    let (mut view, query, all, interactive, widget) = match action {
        Action::Search {
            mode,
            ranking,
            mut view,
            query,
            all,
            interactive,
        } => {
            ensure!(
                ranking.is_none() || mode.is_none_or(|m| m == matching::Mode::Fuzzy),
                "--ranking requires fuzzy matching"
            );
            view.mode = mode.or_else(|| ranking.map(|_| matching::Mode::Fuzzy));
            view.ranking = ranking;
            (view, query, all, interactive, false)
        }
        Action::History { view } => (view, String::new(), true, false, false),
        Action::Hook { .. } => {
            let mut seed = String::new();
            io::stdin().take(4097).read_to_string(&mut seed)?;
            (
                View {
                    limit: 10000,
                    ..View::default()
                },
                seed,
                false,
                true,
                true,
            )
        }
        Action::Stats { mut view, .. } => {
            view.prepare(store, id, &key)?;
            let q = view.filters.parse("")?;
            let live = open(false)?;
            let rows = live
                .history()
                .top(view.limit as usize, |e| view.matches(e, &q));
            check()?;
            if view.json {
                for (command, count) in rows {
                    writeln!(
                        out,
                        "{}",
                        serde_json::json!({"command":command,"count":count})
                    )?;
                }
            } else {
                console::counts(&mut out, &rows)?;
            }
            return Ok(());
        }
        Action::Audit { .. } => {
            return audit(open(false)?.history(), store, id);
        }
        _ => unreachable!(),
    };
    view.prepare(store, id, &key)?;
    if interactive {
        view.scope.shared = global;
        view.picker_host = Some(gethostname::gethostname().to_string_lossy().into_owned());
        ensure!(query.len() <= 4096, "initial query too long");
        let mut live = open(true)?;
        if let Some(selection) = picker::pick(&mut live, view, query, all, widget, || {
            if store.enrolled(id, &key)? {
                Ok(Some(Root::Data.resolve()?))
            } else {
                Ok(None)
            }
        })? {
            check()?;
            if widget || !out.is_terminal() {
                out.write_all(selection.as_bytes())?;
            } else {
                writeln!(out, "{}", display(&selection))?;
            }
        }
    } else {
        print_results(store, id, &key, dir, &view, &query, all)?;
    }
    Ok(())
}

fn print_results(
    store: &Store,
    id: &Identity,
    key: &Key,
    dir: Option<PathBuf>,
    view: &View,
    query: &str,
    all: bool,
) -> Result<()> {
    let mut out = io::stdout();
    let cache = Root::Cache.resolve().ok();
    let parsed = view.filters.parse(query)?;
    let matcher =
        matching::Matcher::new(view.mode.unwrap_or(matching::Mode::Literal), &parsed.text);
    let live;
    let page;
    let rows = if dir.is_none()
        && matcher.indexed()
        && let Some(root) = &cache
        && let Some(events) = store.local_recent(
            id,
            key,
            root,
            recursh_store::RecentQuery {
                text: &parsed.text,
                limit: view.limit as usize,
                distinct: !all,
            },
            |e| view.matches(e, &parsed),
        )? {
        page = events;
        page.iter().map(Event::view).collect()
    } else {
        live = recursh_store::LiveHistory::cached(store, id, key, dir, cache)?;
        view.results(live.history(), &parsed, &matcher, all)?
    };
    store.validate(id)?;
    if view.json {
        for e in rows {
            writeln!(out, "{}", serde_json::to_string(&e)?)?;
        }
    } else {
        console::events(&mut out, &rows)?;
    }
    Ok(())
}

fn audit(history: &recursh_core::History, store: &Store, id: &Identity) -> Result<()> {
    let mut out = io::stdout();
    let check = || store.validate(id);
    let mut flagged = 0;
    for e in history.events() {
        if e.screen().is_err() {
            check()?;
            writeln!(out, "Review  {}  {}", display(e.writer), display(e.id))?;
            flagged += 1;
        }
    }
    check()?;
    writeln!(
        out,
        "Built-in rules   {} checked   {flagged} flagged",
        history.len()
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn version_reports_the_crate_version() {
        assert!(super::VERSION.starts_with(env!("CARGO_PKG_VERSION")));
    }
}
