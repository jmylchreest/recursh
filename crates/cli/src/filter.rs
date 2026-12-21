use anyhow::{Context, Result, ensure};
use clap::Args;
use recursh_core::{EventRef, History};
use std::{
    env,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Args, Default)]
#[allow(clippy::struct_excessive_bools, reason = "independent clap switches")]
pub struct Filters {
    /// Restrict to the current directory.
    #[arg(long, conflicts_with = "project")]
    cwd: bool,
    /// Restrict to the current repository and its linked worktrees.
    #[arg(long)]
    project: bool,
    /// Restrict to this interactive shell session.
    #[arg(long)]
    session: bool,
    #[arg(long, conflicts_with = "success")]
    failed: bool,
    #[arg(long)]
    exit: Option<i32>,
    /// Maximum age such as 30m or 7d.
    #[arg(long)]
    since: Option<String>,
    /// Compare elapsed time, for example '>2s'.
    #[arg(long)]
    duration: Option<String>,
    /// Local alias or fingerprint prefix.
    #[arg(long)]
    pub device: Option<String>,
    /// Treat all query terms literally.
    #[arg(long)]
    literal: bool,
    #[arg(skip)]
    pub writer: Option<String>,
    #[arg(skip)]
    pub session_id: Option<String>,
    #[arg(skip)]
    worktrees: Vec<PathBuf>,
}
#[derive(Default)]
pub struct Query {
    pub text: String,
    host: Option<String>,
    exit: Option<i32>,
    since: Option<i64>,
    duration: Option<(bool, u64)>,
    exclude: Vec<String>,
    cwd: Option<PathBuf>,
    project: Option<PathBuf>,
}
fn micros(value: &str) -> Result<u64> {
    let pos = value
        .find(|c: char| !c.is_ascii_digit())
        .context("duration requires a unit")?;
    let (n, unit) = value.split_at(pos);
    let scale = match unit {
        "us" => 1,
        "ms" => 1000,
        "s" => 1_000_000,
        "m" => 60_000_000,
        "h" => 3_600_000_000,
        "d" => 86_400_000_000,
        "w" => 604_800_000_000,
        _ => anyhow::bail!("use us, ms, s, m, h, d or w"),
    };
    n.parse::<u64>()?
        .checked_mul(scale)
        .context("duration too large")
}
impl Filters {
    pub fn parse(&self, text: &str) -> Result<Query> {
        let mut q = Query {
            exit: self.exit,
            ..Query::default()
        };
        if self.cwd {
            q.cwd = Some(env::current_dir()?);
        }
        let mut since = self.since.as_deref();
        let mut duration = self.duration.as_deref();
        let mut words = Vec::new();
        for word in text.split_whitespace() {
            if self.literal {
                words.push(word);
            } else if let Some(value) = word.strip_prefix('\\') {
                words.push(value);
            } else if let Some(value) = word.strip_prefix("since:") {
                since = Some(value);
            } else if let Some(value) = word.strip_prefix("duration:") {
                duration = Some(value);
            } else if let Some(value) = word.strip_prefix("exit:") {
                q.exit = Some(value.parse()?);
            } else if let Some(value) = word.strip_prefix("cwd:") {
                q.cwd = Some(value.into());
            } else if let Some(value) = word.strip_prefix("project:") {
                q.project = Some(value.into());
            } else if let Some(value) = word.strip_prefix('@') {
                q.host = Some(value.to_owned());
            } else if let Some(value) = word.strip_prefix('!').filter(|s| !s.is_empty()) {
                q.exclude.push(value.to_owned());
            } else {
                words.push(word);
            }
        }
        if let Some(value) = since {
            let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_micros())?;
            q.since = Some(now.saturating_sub(i64::try_from(micros(value)?)?));
        }
        if let Some(value) = duration {
            ensure!(value.starts_with(['<', '>']), "duration requires < or >");
            q.duration = Some((value.starts_with('>'), micros(&value[1..])?));
        }
        q.text = words.join(" ");
        Ok(q)
    }
}
impl super::View {
    pub fn matches(&self, e: &EventRef<'_>, q: &Query) -> bool {
        let f = &self.filters;
        let path = Path::new(e.logical);
        self.eligible(e)
            && (!f.project
                || f.worktrees.iter().any(|root| {
                    path.starts_with(root)
                        || e.physical.is_some_and(|p| Path::new(p).starts_with(root))
                }))
            && (!f.failed || e.exit > 0)
            && f.writer.as_ref().is_none_or(|w| e.writer == w)
            && f.session_id.as_ref().is_none_or(|s| e.session == s)
            && q.cwd
                .as_ref()
                .is_none_or(|cwd| path == cwd || e.physical.is_some_and(|p| Path::new(p) == cwd))
            && q.project.as_ref().is_none_or(|root| {
                if root.is_absolute() {
                    path.starts_with(root)
                } else {
                    path.ancestors()
                        .any(|p| p.file_name() == Some(root.as_os_str()))
                }
            })
            && q.host.as_ref().is_none_or(|h| e.host == h)
            && q.exit.is_none_or(|exit| e.exit == exit)
            && q.since.is_none_or(|since| e.start_us >= since)
            && q.duration.is_none_or(|(greater, n)| {
                if greater {
                    e.duration_us > n
                } else {
                    e.duration_us < n
                }
            })
            && !q.exclude.iter().any(|term| e.command.contains(term))
    }
    pub fn results<'a>(&self, h: &'a History, text: &str, all: bool) -> Result<Vec<EventRef<'a>>> {
        let q = self.filters.parse(text)?;
        let f = &self.filters;
        let filtered = self.success
            || self.host.is_some()
            || f.project
            || f.failed
            || f.writer.is_some()
            || f.session_id.is_some()
            || q.host.is_some()
            || q.cwd.is_some()
            || q.project.is_some()
            || q.exit.is_some()
            || q.since.is_some()
            || q.duration.is_some()
            || !q.exclude.is_empty();
        if filtered {
            Ok(h.recent(&q.text, self.limit as usize, !all, |e| self.matches(e, &q))?)
        } else {
            Ok(h.search(&q.text, self.limit as usize, !all)?)
        }
    }
    pub fn prepare(
        &mut self,
        store: &super::Store,
        id: &super::Identity,
        key: &super::Key,
    ) -> Result<()> {
        if self.filters.project {
            let output = std::process::Command::new("git")
                .args(["worktree", "list", "--porcelain", "-z"])
                .output()?;
            ensure!(output.status.success(), "cannot list Git worktrees");
            self.filters.worktrees = std::str::from_utf8(&output.stdout)?
                .split('\0')
                .filter_map(|s| s.strip_prefix("worktree "))
                .map(PathBuf::from)
                .collect();
            ensure!(!self.filters.worktrees.is_empty(), "outside a Git worktree");
        }
        if self.filters.session {
            self.filters.session_id =
                Some(env::var("RECURSH_SESSION").context("no Recursh shell session")?);
        }
        if let Some(name) = &self.filters.device {
            self.filters.writer = Some(store.writer_for(id, key, name)?);
        }
        Ok(())
    }
}
