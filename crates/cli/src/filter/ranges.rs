use anyhow::{Context, Result, ensure};
use std::ops::{
    Bound::{self, Excluded, Included, Unbounded},
    RangeBounds,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub struct Range<T>(Bound<T>, Bound<T>);
impl<T: Copy + Ord> Range<T> {
    pub fn contains(&self, value: T) -> bool {
        (self.0, self.1).contains(&value)
    }
    fn parse(text: &str, parse: impl Fn(&str) -> Result<T>, default: &str) -> Result<Self> {
        if let Some((a, b)) = text.split_once("..") {
            let a = parse(a)?;
            let b = parse(b)?;
            ensure!(a <= b, "range must start with the smaller value");
            return Ok(Self(Included(a), Included(b)));
        }
        let op = ["<=", ">=", "<", ">", "="]
            .into_iter()
            .find(|op| text.starts_with(op));
        let n = parse(op.map_or(text, |op| &text[op.len()..]))?;
        Ok(match op.unwrap_or(default) {
            ">" => Self(Excluded(n), Unbounded),
            ">=" => Self(Included(n), Unbounded),
            "<" => Self(Unbounded, Excluded(n)),
            "<=" => Self(Unbounded, Included(n)),
            _ => Self(Included(n), Included(n)),
        })
    }
}

fn micros(value: &str, bare_ms: bool) -> Result<u64> {
    let pos = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    let (n, unit) = value.split_at(pos);
    let scale = match unit {
        "us" => 1,
        "ms" => 1000,
        "" if bare_ms => 1000,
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

pub fn duration(value: &str) -> Result<Range<u64>> {
    Range::parse(value, |s| micros(s, true), "=")
}
pub fn exit(value: &str) -> Result<Range<i32>> {
    Range::parse(value, |s| Ok(s.parse()?), "=")
}
fn instant(value: &str) -> Result<i64> {
    let iso = if value.len() == 10 {
        format!("{value}T00:00:00Z")
    } else {
        value.to_owned()
    };
    Ok(i64::try_from(
        OffsetDateTime::parse(&iso, &Rfc3339)?.unix_timestamp_nanos() / 1000,
    )?)
}

pub enum Since {
    Absolute(Range<i64>),
    Age { now: i64, range: Range<i64> },
}
impl Since {
    pub fn parse(value: &str) -> Result<Self> {
        if value.contains('-') {
            let mut range = Range::parse(value, instant, ">=")?;
            // A date without a time denotes the whole UTC calendar day.
            let last = value
                .split_once("..")
                .map_or(value, |(_, end)| end)
                .trim_start_matches(['<', '>', '=']);
            if last.len() == 10 {
                if let Included(end) = &mut range.1 {
                    *end += 86_400_000_000 - 1;
                }
                if let Excluded(start) = &mut range.0 {
                    *start += 86_400_000_000 - 1;
                }
            }
            return Ok(Self::Absolute(range));
        }
        let now = i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos() / 1000)?;
        let range = Range::parse(value, |s| Ok(i64::try_from(micros(s, false)?)?), "<=")?;
        Ok(Self::Age { now, range })
    }
    pub const fn moving(&self) -> bool {
        matches!(self, Self::Age { .. })
    }
    pub fn matches(&self, start: i64) -> bool {
        start != 0
            && match self {
                Self::Absolute(r) => r.contains(start),
                Self::Age { now, range } => range.contains(now.saturating_sub(start)),
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounds_and_units() -> Result<()> {
        assert!(duration("<100")?.contains(99_999));
        assert!(!duration("<100")?.contains(100_000));
        assert!(duration("100ms..1s")?.contains(1_000_000));
        assert!(exit("-1..2")?.contains(0));
        assert!(!exit(">0")?.contains(0));
        assert!(exit("2..1").is_err());
        assert!(duration("100000000000000w").is_err());
        let since = Since::parse("10s..500s")?;
        let Since::Age { now, .. } = since else {
            anyhow::bail!("expected relative time")
        };
        assert!(since.matches(now - 10_000_000));
        assert!(!since.matches(now - 501_000_000));
        assert!(
            Since::parse("2024-01-01..2024-02-01")?.matches(instant("2024-01-07T10:00:00+01:00")?)
        );
        assert!(!Since::parse("2024-01-01")?.matches(0));
        let days = Since::parse("2024-01-01..2024-01-02")?;
        assert!(days.matches(instant("2024-01-02T23:59:59Z")?));
        assert!(!days.matches(instant("2024-01-03T00:00:00Z")?));
        Ok(())
    }
}
