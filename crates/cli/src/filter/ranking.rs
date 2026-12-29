use crate::matching::{Matcher, Ranking};
use recursh_core::Candidate;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Default)]
pub(super) struct Counts<'a> {
    commands: HashMap<&'a str, (u64, u8)>,
    now: i64,
    cwd: Option<PathBuf>,
}

impl<'a> Counts<'a> {
    pub(super) fn new() -> anyhow::Result<Self> {
        Ok(Self {
            now: i64::try_from(time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?,
            cwd: std::env::current_dir().ok(),
            ..Self::default()
        })
    }

    // Frequency needs all eligible executions. Reuse small result sets only
    // within this query so live updates and scope changes cannot stale them.
    pub(super) fn collect(
        &mut self,
        history: &'a recursh_core::History,
        set: &mut recursh_core::CandidateSet,
        word: &str,
        matcher: &Matcher,
        eligible: impl Fn(Candidate<'a>) -> bool,
    ) -> anyhow::Result<Option<Vec<Candidate<'a>>>> {
        let mut selected = Some(Vec::new());
        history.refine(set, word, |e| {
            if !eligible(e) {
                return true;
            }
            if !self.record(e.command, matcher) {
                return false;
            }
            if let Some(rows) = &mut selected {
                if rows.len() == 16384 {
                    selected = None;
                } else {
                    rows.push(e);
                }
            }
            true
        })?;
        Ok(selected)
    }

    fn record(&mut self, command: &'a str, matcher: &Matcher) -> bool {
        if let Some((count, _)) = self.commands.get_mut(command) {
            *count += 1;
            return true;
        }
        let Some((different, scattered, gap, case, ..)) = matcher.penalty(command) else {
            return false;
        };
        let quality = if !different {
            101
        } else if scattered > 0 {
            15 - u8::try_from(gap.saturating_add(case).min(14)).unwrap_or(14)
        } else if matcher.whole_words(command) {
            50
        } else {
            35
        };
        self.commands.insert(
            command,
            (1, quality + 6 * u8::from(matcher.prefix(command))),
        );
        true
    }

    pub(super) fn score(&self, e: Candidate<'_>, ranking: Ranking) -> Option<u64> {
        let &(count, quality) = self.commands.get(e.command)?;
        if ranking == Ranking::Frequency {
            return Some(count);
        }
        let local = self.cwd.as_ref().is_some_and(|dir| {
            let event = e.event();
            Path::new(event.logical) == dir || event.physical.is_some_and(|p| Path::new(p) == dir)
        });
        let age = Duration::from_micros(self.now.saturating_sub(e.start_us).max(0).unsigned_abs());
        let recent = 30.0 * (-age.as_secs_f64() / 86400.0).exp2();
        let frequency = 15.0 * f64::from(u32::try_from(count.min(256)).ok()?).log2() / 8.0;
        let points = f64::from(quality) + recent + frequency + if local { 5.0 } else { 0.0 };
        // Non-negative finite IEEE floats sort in unsigned bit order.
        Some(points.to_bits())
    }
}
