//! Stamps the build with its git commit (`WGM_BUILD`), so the page and the guides it makes say
//! which version they are. A `+` marks changes not committed yet.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    let commit = git(&["rev-parse", "--short", "HEAD"]).unwrap_or_else(|| "unknown".to_owned());
    let changed = git(&["status", "--porcelain", "--untracked-files=no"])
        .is_some_and(|status| !status.is_empty());
    let build = if changed {
        format!("{commit}+")
    } else {
        commit
    };
    println!("cargo:rustc-env=WGM_BUILD={build}");
    // A new commit, or code changed in the crates the page is built from.
    for path in [
        "../../.git/HEAD",
        "../../.git/index",
        "../../.git/refs/heads",
        "src",
        "../model/src",
        "../travel/src",
        "../sim/src",
        "../planner/src",
        "../export/src",
        "../importer/src",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
}
