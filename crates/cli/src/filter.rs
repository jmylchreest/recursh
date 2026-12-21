mod ranges;
use anyhow::{Context, Result, ensure};
use clap::Args;
use ranges::{Range, Since};
use recursh_core::{EventRef, History};
use std::{
    env,
    path::{Path, PathBuf},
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
    /// Exit code, comparison or inclusive range.
    #[arg(long, allow_hyphen_values = true)]
    exit: Option<String>,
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
    pub(super) literal: bool,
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
    host: Vec<String>,
    exit: Option<Range<i32>>,
    since: Option<Since>,
    duration: Option<Range<u64>>,
    exclude: Vec<String>,
    cwd: Option<PathBuf>,
    project: Option<PathBuf>,
}
impl Query {
    pub fn moving(&self) -> bool {
        self.since.as_ref().is_some_and(Since::moving)
    }
}
impl Filters {
    pub fn parse(&self, text: &str) -> Result<Query> {
        let mut q = Query::default();
        let mut exit = self.exit.as_deref();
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
                exit = Some(value);
            } else if let Some(value) = word.strip_prefix("cwd:") {
                q.cwd = Some(value.into());
            } else if let Some(value) = word.strip_prefix("project:") {
                q.project = Some(value.into());
            } else if let Some(value) = word.strip_prefix('@') {
                q.host.push(value.to_owned());
            } else if let Some(value) = word.strip_prefix('!').filter(|s| !s.is_empty()) {
                q.exclude.push(value.to_owned());
            } else {
                words.push(word);
            }
        }
        q.since = since.map(Since::parse).transpose()?;
        q.duration = duration.map(ranges::duration).transpose()?;
        q.exit = exit.map(ranges::exit).transpose()?;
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
            && (q.host.is_empty() || q.host.iter().any(|h| e.host == h))
            && q.exit.as_ref().is_none_or(|range| range.contains(e.exit))
            && q.since
                .as_ref()
                .is_none_or(|since| since.matches(e.start_us))
            && q.duration
                .as_ref()
                .is_none_or(|range| range.contains(e.duration_us))
            && !q.exclude.iter().any(|term| e.command.contains(term))
    }
    pub fn results<'a>(
        &self,
        h: &'a History,
        q: &Query,
        matcher: &crate::matching::Matcher,
        all: bool,
    ) -> Result<Vec<EventRef<'a>>> {
        if !matcher.indexed() && matcher.mode == crate::matching::Mode::Smart {
            return Ok(h.recent("", self.limit as usize, !all, |e| {
                matcher.penalty(e.command).is_some() && self.matches(e, q)
            })?);
        }
        if !matcher.indexed() {
            let limit = self.limit as usize;
            let mut hits = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut cutoff = None;
            // Merge bounded batches so a better match can win even at the
            // oldest end of history. Filter before collapsing executions.
            for e in h.events() {
                let Some(score) = matcher.penalty(e.command) else {
                    continue;
                };
                let rank = (score, std::cmp::Reverse(e.start_us), e.writer, e.id);
                if cutoff.is_some_and(|worst| rank >= worst) || !self.matches(&e, q) {
                    continue;
                }
                hits.push((rank, e));
                if hits.len() == 2 * limit.max(1024) {
                    hits.sort_unstable_by_key(|row| row.0);
                    if !all {
                        seen.clear();
                        hits.retain(|(_, e)| seen.insert(e.command));
                    }
                    hits.truncate(limit);
                    // This bound is safe only after filtering and deduplication.
                    if hits.len() == limit {
                        cutoff = hits.last().map(|row| row.0);
                    }
                }
            }
            hits.sort_unstable_by_key(|row| row.0);
            seen.clear();
            return Ok(hits
                .into_iter()
                .map(|(_, e)| e)
                .filter(|e| all || seen.insert(e.command))
                .take(limit)
                .collect());
        }
        let f = &self.filters;
        let filtered = self.success
            || self.local_host().is_some()
            || !self.host.is_empty()
            || f.project
            || f.failed
            || f.writer.is_some()
            || f.session_id.is_some()
            || !q.host.is_empty()
            || q.cwd.is_some()
            || q.project.is_some()
            || q.exit.is_some()
            || q.since.is_some()
            || q.duration.is_some()
            || !q.exclude.is_empty();
        if filtered {
            Ok(h.recent(&q.text, self.limit as usize, !all, |e| self.matches(e, q))?)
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
