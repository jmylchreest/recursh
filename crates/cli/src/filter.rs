mod ranking;
use crate::matching::Ranking;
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
    /// Exact recorded username across eligible hosts.
    #[arg(long)]
    user: Vec<String>,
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
    users: Vec<String>,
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
impl Query {
    fn candidate_word(&self, filtered: bool) -> &str {
        // For short queries with metadata filters a packed scan avoids
        // resolving two index keys for every matching execution.
        self.text
            .split_whitespace()
            .filter(|w| !filtered || w.len() > 3)
            .max_by_key(|w| w.len())
            .unwrap_or_default()
    }
}

impl Filters {
    pub fn parse(&self, text: &str) -> Result<Query> {
        let mut q = Query {
            users: self.user.clone(),
            ..Query::default()
        };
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
            } else if let Some(value) = word
                .strip_prefix("user:")
                .or_else(|| word.strip_prefix("$user:"))
            {
                q.users.push(value.to_owned());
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
#[derive(Default)]
pub struct Narrow {
    prefix: String,
    candidates: recursh_core::CandidateSet,
}
impl Narrow {
    fn prepare(&mut self, text: &str) {
        // Only text failures are monotonic on extension. Never remember
        // filter failures, rank cutoffs or collapsed duplicates.
        if !text.starts_with(&self.prefix) {
            self.candidates.clear();
        }
        self.prefix.clear();
        self.prefix.push_str(text);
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
            && (q.host.is_empty() || q.host.iter().any(|h| e.matches_host(h)))
            && (q.users.is_empty()
                || e.username()
                    .is_some_and(|name| q.users.iter().any(|u| u == name)))
            && q.exit
                .as_ref()
                .is_none_or(|range| e.exit >= 0 && range.contains(e.exit))
            && q.since
                .as_ref()
                .is_none_or(|since| since.matches(e.start_us))
            && q.duration
                .as_ref()
                .is_none_or(|range| e.duration_us.is_some_and(|us| range.contains(us)))
            && !q.exclude.iter().any(|term| e.command.contains(term))
    }
    pub fn results<'a>(
        &self,
        h: &'a History,
        q: &Query,
        matcher: &crate::matching::Matcher,
        all: bool,
    ) -> Result<Vec<EventRef<'a>>> {
        self.narrowed(h, q, matcher, all, &mut Narrow::default())
    }
    pub fn narrowed<'a>(
        &self,
        h: &'a History,
        q: &Query,
        matcher: &crate::matching::Matcher,
        all: bool,
        narrow: &mut Narrow,
    ) -> Result<Vec<EventRef<'a>>> {
        let f = &self.filters;
        let filtered = self.success
            || self.local_host().is_some()
            || !self.host.is_empty()
            || f.project
            || f.failed
            || f.writer.is_some()
            || f.session_id.is_some()
            || !q.host.is_empty()
            || !q.users.is_empty()
            || q.cwd.is_some()
            || q.project.is_some()
            || q.exit.is_some()
            || q.since.is_some()
            || q.duration.is_some()
            || !q.exclude.is_empty();
        if !matcher.indexed() && matcher.mode == crate::matching::Mode::Smart {
            return Ok(h.recent("", self.limit as usize, !all, |e| {
                (!filtered || self.matches(e, q)) && matcher.penalty(e.command).is_some()
            })?);
        }
        if !matcher.indexed() {
            return self.fuzzy(h, q, matcher, all, narrow, filtered);
        }
        if filtered {
            Ok(h.recent(&q.text, self.limit as usize, !all, |e| self.matches(e, q))?)
        } else {
            Ok(h.search(&q.text, self.limit as usize, !all)?)
        }
    }
    fn fuzzy<'a>(
        &self,
        h: &'a History,
        q: &Query,
        matcher: &crate::matching::Matcher,
        all: bool,
        narrow: &mut Narrow,
        filtered: bool,
    ) -> Result<Vec<EventRef<'a>>> {
        let ranking = self.ranking.unwrap_or(Ranking::Relevance);
        let limit = self.limit as usize;
        let mut hits = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut cutoff = None;
        // Merge bounded batches so a better match can win even at the
        // oldest end of history. Filter before collapsing executions.
        let mut scores = std::collections::HashMap::new();
        let mut sample = 0;
        let mut cache = true;
        narrow.prepare(&q.text);
        let word = q.candidate_word(filtered);
        let eligible = |e: recursh_core::Candidate<'a>| !filtered || self.matches(&e.event(), q);
        let mut selected = None;
        let counts = if matches!(ranking, Ranking::Frequency | Ranking::Balanced) {
            let mut counts = ranking::Counts::new()?;
            selected = counts.collect(h, &mut narrow.candidates, word, matcher, eligible)?;
            Some(counts)
        } else {
            None
        };
        let mut rank_hit = |e: recursh_core::Candidate<'a>| {
            // Avoid a hash lookup on every execution in mostly unique histories.
            let priority = if let Some(counts) = &counts {
                let Some(points) = counts.score(e, ranking) else {
                    return false;
                };
                std::cmp::Reverse(points)
            } else {
                std::cmp::Reverse(0)
            };
            let score = if counts.is_some() {
                Some((false, 0, 0, 0, 0))
            } else if cache {
                let result = *scores
                    .entry(e.command)
                    .or_insert_with(|| matcher.penalty(e.command));
                sample += 1;
                cache = scores.len() < 16384 && (sample != 1024 || scores.len() < 980);
                result
            } else {
                matcher.penalty(e.command)
            };
            let Some(score) = score else {
                return false;
            };
            let score = if ranking == Ranking::Recent {
                (false, 0, 0, 0, 0)
            } else {
                score
            };
            let rank = (
                priority,
                score,
                std::cmp::Reverse(e.start_us),
                e.writer,
                e.id,
            );
            if cutoff.is_some_and(|worst| rank >= worst) {
                return true;
            }
            hits.push((rank, e));
            if hits.len() == 2 * limit.max(1024) {
                // Select the best half in linear time. If there are fewer
                // than limit distinct commands there, the tail still matters.
                hits.select_nth_unstable_by_key(limit, |row| row.0);
                if !all {
                    seen.clear();
                    if !hits[..limit].iter().all(|(_, e)| seen.insert(e.command)) {
                        hits.sort_unstable_by_key(|row| row.0);
                        seen.clear();
                        hits.retain(|(_, e)| seen.insert(e.command));
                    }
                }
                hits.truncate(limit);
                if hits.len() == limit {
                    cutoff = hits.iter().map(|row| row.0).max();
                }
            }
            true
        };
        if let Some(rows) = selected {
            for e in rows {
                rank_hit(e);
            }
        } else {
            h.refine(&mut narrow.candidates, word, |e| {
                !eligible(e) || rank_hit(e)
            })?;
        }
        hits.sort_unstable_by_key(|row| row.0);
        seen.clear();
        Ok(hits
            .into_iter()
            .map(|(_, e)| e)
            .filter(|e| all || seen.insert(e.command))
            .take(limit)
            .map(recursh_core::Candidate::event)
            .collect())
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        View,
        matching::{Matcher, Mode},
    };

    #[test]
    fn balanced_prefers_command_prefix_but_keeps_exact_matches_first() -> Result<()> {
        let mut history = History::default();
        let view = View {
            ranking: Some(Ranking::Balanced),
            limit: 10,
            ..View::default()
        };
        let q = view.filters.parse("git sta")?;
        let m = Matcher::new(Mode::Fuzzy, &q.text);
        for (i, cmd) in ["echo git sta", "git sta --help", "git sta", "git status"]
            .into_iter()
            .enumerate()
        {
            history.insert(benchmark::row(i, cmd.into(), 0))?;
        }
        let hits = view.results(&history, &q, &m, false)?;
        assert_eq!(
            hits.iter().map(|e| e.command).collect::<Vec<_>>(),
            ["git sta", "git sta --help", "echo git sta", "git status"]
        );
        Ok(())
    }

    #[test]
    fn counted_queries_keep_scope_across_both_sides_of_the_reuse_limit() -> Result<()> {
        let mut history = History::default();
        let mut narrow = Narrow::default();
        let mut view = View {
            ranking: Some(Ranking::Frequency),
            limit: 3,
            ..View::default()
        };
        for i in 1..=16_384 {
            let mut e = benchmark::row(i, "git status".into(), i64::try_from(i)?);
            e.host = "other".into();
            history.insert(e)?;
        }
        for n in 0..=1 {
            if n == 1 {
                history.insert(benchmark::row(0, "git log".into(), 20_000))?;
            }
            for text in ["git @host0", "git", "git @other", "git"] {
                let q = view.filters.parse(text)?;
                let m = Matcher::new(Mode::Fuzzy, &q.text);
                for ranking in [Ranking::Frequency, Ranking::Balanced] {
                    view.ranking = Some(ranking);
                    let hits = view.narrowed(&history, &q, &m, false, &mut narrow)?;
                    let expected = match text {
                        "git @host0" => n,
                        "git @other" => 1,
                        _ => 1 + n,
                    };
                    assert_eq!(hits.len(), expected);
                    if text == "git" {
                        assert_eq!(hits[0].command, "git status");
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn narrowing_matches_full_ranking_across_edits_and_live_inserts() -> Result<()> {
        let view = View {
            limit: 7,
            ..View::default()
        };
        let mut h = History::default();
        let mut narrow = Narrow::default();
        for i in 0..4200 {
            h.insert(recursh_core::Event {
                writer: "a".into(),
                id: i.to_string(),
                command: format!("git status {}", i % 20),
                host: if i % 3 == 0 { "a" } else { "b" }.into(),
                session: String::new(),
                shell: String::new(),
                version: String::new(),
                executable: String::new(),
                logical: String::new(),
                physical: None,
                user: None,
                start_us: i,
                duration_us: Some(0),
                exit: 0,
            })?;
        }
        // Seal the first batch to exercise the Indicis stream before live inserts.
        h.search("", 1, false)?;
        for text in [
            "status git @a",
            "g",
            "gs @a",
            "gs1",
            "gs19",
            "git",
            "git s",
            "git st",
            "Git",
            "git status 4",
        ] {
            let q = view.filters.parse(text)?;
            let m = Matcher::new(Mode::Fuzzy, &q.text);
            for all in [false, true] {
                let mut expected = h
                    .events()
                    .filter(|e| view.matches(e, &q))
                    .filter_map(|e| {
                        Some((
                            (
                                m.penalty(e.command)?,
                                std::cmp::Reverse(e.start_us),
                                e.writer,
                                e.id,
                            ),
                            e,
                        ))
                    })
                    .collect::<Vec<_>>();
                expected.sort_unstable_by_key(|e| e.0);
                let mut seen = std::collections::HashSet::new();
                let expected = expected
                    .into_iter()
                    .map(|(_, e)| e)
                    .filter(|e| all || seen.insert(e.command))
                    .take(7);
                assert!(
                    view.narrowed(&h, &q, &m, all, &mut narrow)?
                        .into_iter()
                        .eq(expected)
                );
            }
            h.insert(recursh_core::Event {
                writer: "b".into(),
                id: text.into(),
                command: "git status 4".into(),
                host: "a".into(),
                session: String::new(),
                shell: String::new(),
                version: String::new(),
                executable: String::new(),
                logical: String::new(),
                physical: None,
                user: None,
                start_us: 5000,
                duration_us: None,
                exit: -1,
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod benchmark;
