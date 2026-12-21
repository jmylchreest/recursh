use super::{data::Sample, scene::Landscape};
use recursh_core::display;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub struct Stats<'a> {
    days: BTreeSet<u16>,
    hosts: BTreeMap<&'a str, u64>,
    commands: BTreeMap<&'a str, u64>,
    total: u64,
    known: u64,
    ok: u64,
    micros: u128,
}

impl<'a> Stats<'a> {
    pub fn record(&mut self, row: &Sample<'a>) {
        self.days.insert(row.start.ordinal());
        *self.hosts.entry(row.host).or_default() += 1;
        *self.commands.entry(row.command).or_default() += 1;
        self.total += 1;
        self.micros += u128::from(row.duration_us.unwrap_or_default());
        if row.exit >= 0 {
            self.known += 1;
            self.ok += u64::from(row.exit == 0);
        }
    }

    pub fn landscape(&self) -> Landscape {
        Landscape::new(self.total, self.days.len(), self.hosts.len())
    }

    pub fn cards(&self) -> Option<[[String; 3]; 4]> {
        fn quantity(n: u64, unit: &str) -> String {
            format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
        }
        let (favorite, count) = self.commands.iter().max_by_key(|(_, n)| *n)?;
        let mut previous = None;
        let mut streak = 0;
        let mut best = 0;
        for &day in &self.days {
            streak = if previous == Some(day - 1) {
                streak + 1
            } else {
                1
            };
            previous = Some(day);
            best = best.max(streak);
        }
        let rate = if self.known == 0 {
            "No recorded exit statuses".into()
        } else {
            let tenths =
                (u128::from(self.ok) * 1000 + u128::from(self.known) / 2) / u128::from(self.known);
            format!("{}.{}% succeeded (known exits)", tenths / 10, tenths % 10)
        };
        let mut hosts: Vec<_> = self.hosts.iter().collect();
        hosts.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        let top = hosts
            .into_iter()
            .take(3)
            .map(|(host, n)| format!("{} {n}", display(host)))
            .collect::<Vec<_>>()
            .join("   ");
        let seconds = self.micros / 1_000_000;
        let runtime = if seconds >= 3600 {
            format!("{}h {}m", seconds / 3600, seconds / 60 % 60)
        } else {
            format!("{}m {}s", seconds / 60, seconds % 60)
        };
        Some([
            [
                "01   THE YEAR".into(),
                quantity(self.total, "command"),
                format!(
                    "{} across {}",
                    quantity(self.days.len() as u64, "active day"),
                    quantity(self.hosts.len() as u64, "host")
                ),
            ],
            [
                "02   ON REPEAT".into(),
                display(favorite),
                format!("Your most used command, {}", quantity(*count, "run")),
            ],
            [
                "03   MOMENTUM".into(),
                format!("{} in a row", quantity(best, "day")),
                rate,
            ],
            ["04   RUNTIME".into(), format!("{runtime} running"), top],
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unordered_days_repeats_and_missing_statuses() {
        let mut stats = Stats::default();
        assert!(stats.cards().is_none());
        for (day, exit) in [(5, -1), (2, 1), (1, 0), (2, -1)] {
            stats.record(&Sample {
                writer: None,
                id: "id".into(),
                session: "session".into(),
                cwd: "/",
                shell: "zsh",
                command: "echo\x1b",
                host: "host",
                user: None,
                start: time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(day),
                duration_us: Some(1_500_000),
                exit,
            });
        }
        let cards = stats.cards().expect("recorded");
        assert_eq!(cards[2][1], "2 days in a row");
        assert!(cards[2][2].starts_with("50.0%"));
        assert!(!cards[1][1].contains('\x1b'));
        assert_eq!(cards[3][1], "0m 6s running");
    }
}
