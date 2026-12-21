#![allow(clippy::unwrap_used)]
use std::process::Command;

#[test]
fn synthetic_year_needs_no_installation() {
    let run = |option: &str| {
        Command::new(env!("CARGO_BIN_EXE_recursh"))
            .env_clear()
            .args(["recap", "--demo", option])
            .output()
            .unwrap()
    };
    let summary = run("--plain");
    assert!(summary.status.success());
    let output = run("--export");
    assert!(output.status.success());
    let data = String::from_utf8(output.stdout).unwrap();
    let mut count = 0;
    let mut ids = std::collections::HashSet::new();
    for line in data.lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(ids.insert(row["id"].as_str().unwrap().to_owned()));
        time::OffsetDateTime::parse(
            row["timestamp"].as_str().unwrap(),
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        count += 1;
    }
    assert_eq!(count, 15295);
    assert!(
        String::from_utf8(summary.stdout)
            .unwrap()
            .contains(&format!("{count} commands"))
    );
}
