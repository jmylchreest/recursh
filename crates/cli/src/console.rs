use super::{Root, Store, cached, display};
use anyhow::Result;
use std::{
    io::{self, IsTerminal, Write},
    time::{SystemTime, UNIX_EPOCH},
};

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

const MIN_VALUE_WIDTH: usize = 10;

fn columns() -> Option<usize> {
    if !io::stdout().is_terminal() {
        return None;
    }
    let (width, _) = crossterm::terminal::size().ok()?;
    (width > 0).then_some(usize::from(width))
}

// Keep wrapped values under their column. Pipes always get one line per record.
fn row(out: &mut impl Write, prefix: &str, value: &str, width: Option<usize>) -> io::Result<()> {
    let Some(width) = width else {
        return writeln!(out, "{prefix}{value}");
    };
    let indent = prefix.width();
    if indent + value.width() <= width {
        return writeln!(out, "{prefix}{value}");
    }
    if indent > 0 && indent + MIN_VALUE_WIDTH > width {
        if prefix.trim().is_empty() {
            return row(out, "", value, Some(width));
        }
        row(out, "", prefix.trim_end(), Some(width))?;
        return row(out, "", value, Some(width));
    }
    let mut rest = value;
    write!(out, "{prefix}")?;
    while !rest.is_empty() {
        let mut used = indent;
        let mut boundary = None;
        let mut end = rest.len();
        for (i, part) in rest.grapheme_indices(true) {
            used += part.width();
            if used > width && i > 0 {
                end = if part == " " {
                    i + 1
                } else {
                    boundary.unwrap_or(i)
                };
                break;
            }
            if matches!(part, " " | "/") {
                boundary = Some(i + 1);
            }
        }
        writeln!(out, "{}", rest[..end].trim_end_matches(' '))?;
        rest = &rest[end..];
        if !rest.is_empty() {
            write!(out, "{:indent$}", "")?;
        }
    }
    Ok(())
}

struct Field {
    label: &'static str,
    value: String,
    detail: String,
}

impl Field {
    fn new(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            detail: String::new(),
        }
    }

    fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = detail.into();
        self
    }
}

fn fields(out: &mut impl Write, rows: &[Field], width: Option<usize>) -> io::Result<()> {
    let labels = rows.iter().map(|r| r.label.width()).max().unwrap_or(0);
    // Paths and aliases span the remaining columns, so they never push details out.
    let values = rows
        .iter()
        .filter(|r| !r.detail.is_empty())
        .map(|r| r.value.width())
        .max()
        .unwrap_or(0);
    let divider = match width {
        None => "  ",
        Some(w) if w < labels + 3 + MIN_VALUE_WIDTH => "│",
        Some(_) => " │ ",
    };
    let indent = labels + divider.width();
    let stacked = width.is_some_and(|w| w < indent + MIN_VALUE_WIDTH);
    let continuation = " ".repeat(if stacked { 2 } else { indent });
    for Field {
        label,
        value,
        detail,
    } in rows
    {
        let key = if stacked {
            row(out, "", label, width)?;
            continuation.clone()
        } else {
            format!("{label}{}{divider}", " ".repeat(labels - label.width()))
        };
        if detail.is_empty() {
            row(out, &key, value, width)?;
        } else if width.is_some_and(|w| indent + values + 2 + detail.width() > w) {
            row(out, &key, value, width)?;
            row(out, &continuation, detail, width)?;
        } else {
            let gap = " ".repeat(values - value.width() + 2);
            writeln!(out, "{key}{value}{gap}{detail}")?;
        }
    }
    Ok(())
}

pub fn age(us: i64) -> String {
    age_as(us, crate::config::Age::Auto)
}
pub fn age_as(us: i64, style: crate::config::Age) -> String {
    use crate::config::Age;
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
    if style == Age::Iso || (style == Age::Auto && now.saturating_sub(start) >= 604_800) {
        let Ok(dt) = time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(us) * 1000) else {
            return "?".into();
        };
        return if style == Age::Iso {
            format!("{}T{:02}:{:02}Z", dt.date(), dt.hour(), dt.minute())
        } else {
            dt.date().to_string()
        };
    }
    let Some(s) = now.checked_sub(start) else {
        return "future".into();
    };
    if style == Age::Seconds {
        return format!("{s}s");
    }
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m", s / 60),
        3600..=86399 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

pub fn events(out: &mut impl Write, events: &[recursh_core::EventRef<'_>]) -> io::Result<()> {
    let width = columns();
    let mut sizes = [0; 3];
    let rows: Vec<_> = events
        .iter()
        .map(|e| {
            let result = match e.exit {
                -1 => "?".into(),
                0 => "ok".into(),
                code => format!("!{code}"),
            };
            let cells = [
                age(e.start_us),
                if e.hostname().is_empty() {
                    "unknown".into()
                } else {
                    display(e.hostname())
                },
                result,
            ];
            for (size, cell) in sizes.iter_mut().zip(&cells) {
                *size = (*size).max(cell.width());
            }
            cells
        })
        .collect();
    let [age_width, host_width, exit_width] = sizes;
    for ([age, host, result], event) in rows.into_iter().zip(events) {
        let host_width = if width
            .is_some_and(|w| age_width + host_width + exit_width + 6 + MIN_VALUE_WIDTH > w)
        {
            host.width()
        } else {
            host_width
        };
        let pad = " ".repeat(host_width - host.width());
        let prefix = format!("{age:>age_width$}  {host}{pad}  {result:>exit_width$}  ");
        row(out, &prefix, &display(event.command), width)?;
    }
    Ok(())
}

pub fn counts(out: &mut impl Write, rows: &[(&str, usize)]) -> io::Result<()> {
    let width = columns();
    let digits = rows
        .iter()
        .map(|(_, n)| n.to_string().len())
        .max()
        .unwrap_or(0);
    for (command, n) in rows {
        row(out, &format!("{n:>digits$}  "), &display(command), width)?;
    }
    Ok(())
}

pub fn status(store: Option<&Store>, verbose: bool, json: bool) -> Result<()> {
    let mut report = serde_json::Map::new();
    let mut rows = Vec::new();
    let mut notice = None;
    match store.map(Store::identity).transpose() {
        Err(recursh_store::Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => {
            return status(None, verbose, json);
        }
        Ok(None) => {
            report.insert("initialized".into(), false.into());
            notice = Some("Not initialised. Source the shell integration or run recursh unlock.");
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
            let writer = id.writer();
            rows.push(Field::new("Device", display(&host)).with_detail(&writer[..8]));
            rows.push(Field::new("Security", backend).with_detail(access));
            if let Some(key) = key {
                let state = store.summary(&id, &key)?;
                if let Some(name) = &state.alias {
                    rows.push(Field::new("Alias", display(name)));
                }
                rows.push(Field::new(
                    "History",
                    format!("{} captured, {} imported", state.executions, state.imported),
                ));
                let sync = state.sync();
                rows.push(Field::new("Sharing", crate::sharing::sharing_line(&sync)));
                rows.push(Field::new("Sync", crate::sharing::sync_line(&sync)));
                let recovery = if state.recovery {
                    "configured"
                } else {
                    "not configured"
                };
                rows.push(Field::new("Recovery", recovery));
                if verbose {
                    rows.push(Field::new(
                        "Journal",
                        format!("{} bytes", state.journal_bytes),
                    ));
                }
                report.insert("local".into(), serde_json::to_value(state)?);
            }
            rows.push(Field::new("Scanner", "built-in rules"));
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
            rows.push(Field::new(label, display(&path)));
            paths.insert(label.into(), path.into());
        }
        report.insert("paths".into(), paths.into());
    }
    let mut out = io::stdout().lock();
    if json {
        writeln!(out, "{}", serde_json::to_string(&report)?)?;
    } else {
        let width = columns();
        if let Some(message) = notice {
            row(&mut out, "", message, width)?;
        }
        fields(&mut out, &rows, width)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn calendar_ages() {
        use crate::config::Age;
        let timestamp = 1_700_000_000_000_000;
        assert_eq!(super::age_as(timestamp, Age::Iso), "2023-11-14T22:13Z");
        assert_eq!(super::age_as(timestamp, Age::Auto), "2023-11-14");
        assert_eq!(super::age_as(0, Age::Seconds), "?");
    }
    use super::*;

    fn render(rows: &[Field], width: Option<usize>) -> String {
        let mut out = Vec::new();
        fields(&mut out, rows, width).expect("write to memory");
        String::from_utf8(out).expect("UTF-8 table")
    }

    #[test]
    fn details_align_by_display_width_and_paths_span_columns() {
        let rows = [
            Field::new("Device", "東京").with_detail("12345678"),
            Field::new("Security", "Secret Service").with_detail("unlocked"),
            Field::new("state", "/home/me/.local/state/recursh"),
        ];
        assert_eq!(
            render(&rows, Some(60)),
            concat!(
                "Device   │ 東京            12345678\n",
                "Security │ Secret Service  unlocked\n",
                "state    │ /home/me/.local/state/recursh\n",
            )
        );
        let plain = render(&rows, None);
        assert_eq!(plain.lines().count(), 3);
        assert!(!plain.contains('│'));
    }

    #[test]
    fn narrow_status_keeps_detail_and_breaks_at_words() {
        let rows = [Field::new("Security", "Secret Service").with_detail("unlocked")];
        assert_eq!(
            render(&rows, Some(22)),
            "Security │ Secret\n           Service\n           unlocked\n"
        );
        assert_eq!(
            render(&rows, Some(20)),
            "Security│Secret\n         Service\n         unlocked\n"
        );
        for width in 2..40 {
            let text = render(&rows, Some(width));
            assert!(text.lines().all(|s| s.width() <= width), "{width}: {text}");
        }
    }

    #[test]
    fn wraps_paths_and_graphemes_without_losing_text() {
        let mut out = Vec::new();
        row(&mut out, "", "/home/user/longest", Some(9)).expect("write to memory");
        row(&mut out, "", "a👩‍💻e\u{301}b", Some(2)).expect("write to memory");
        assert_eq!(
            String::from_utf8(out).expect("UTF-8 table"),
            "/home/\nuser/\nlongest\na\n👩‍💻\ne\u{301}b\n"
        );
    }

    #[test]
    fn counts_use_widest_number_and_escape_commands() {
        let mut out = Vec::new();
        counts(&mut out, &[("first", 120), ("next\nline", 3)]).expect("write to memory");
        assert_eq!(out, "120  first\n  3  next↵line\n".as_bytes());
    }
}
