//! Identify the commit a git checkout was built from, so `--version` can name it.
//! Nothing here is required: without git, or outside a checkout, the suffix is
//! empty and the version stays plain.
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn main() {
    // Deliberately no rerun-if-changed. The default reruns this script whenever
    // a file in the package changes, which is what keeps the dirty marker
    // honest. A commit that touches no file in this package can leave a stale
    // hash until the next rebuild.
    let mut suffix = String::new();
    if let Some(sha) = git(&["rev-parse", "--short=12", "HEAD"]) {
        suffix.push('+');
        suffix.push_str(&sha);
        if git(&["status", "--porcelain"]).is_some_and(|changes| !changes.is_empty()) {
            suffix.push_str(".dirty");
        }
    }
    println!("cargo::rustc-env=RECURSH_GIT_SUFFIX={suffix}");
}
