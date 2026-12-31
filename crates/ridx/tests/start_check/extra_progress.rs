/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The extra check must reach the editor while it runs, even when the main check is over (#251).

use super::{find_driver_binary, Duration, Instant, Server};
use std::fs;
use std::path::Path;
use std::process::Command;

fn project(root: &Path) {
    for folder in ["src", "tests"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    let manifest = r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[features]
extra = []

[[test]]
name = "behind"
required-features = ["extra"]
"#;
    fs::write(root.join("Cargo.toml"), manifest).unwrap();
    fs::write(root.join("src/lib.rs"), "pub fn one() -> u8 { 1 }\n").unwrap();
    fs::write(root.join("tests/behind.rs"), "#[test] fn check() { assert_eq!(app::one(), 1); }\n").unwrap();
}

#[test]
fn a_check_behind_a_feature_reports_its_target_before_it_finishes() {
    if find_driver_binary().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    project(&root);
    // Only the second check waits for the client. A buffered notification cannot release it.
    let script = r#"fn main() {
    if std::env::var_os("CARGO_FEATURE_EXTRA").is_some() {
        let start = std::time::Instant::now();
        while !std::path::Path::new("resume").exists() {
            assert!(start.elapsed().as_secs() < 45);
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}
"#;
    fs::write(root.join("build.rs"), script).unwrap();
    let mut server = Server::with_progress(&root, &dir.path().join("cache"));
    let start = Instant::now();
    let seen = loop {
        let state = server.root_status();
        if server.progress.iter().any(|s| s.contains("app test behind") && s.contains("app(build")) {
            break true;
        }
        if start.elapsed() > Duration::from_secs(35) || state["error"].is_string() {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    fs::write(root.join("resume"), "").unwrap();
    let status = server.settled();
    assert!(seen, "progress: {:?}, status: {status}", server.progress);
    assert_eq!(status["indexed"], true, "{status}");
    assert_eq!(status["notIndexed"], serde_json::json!([]), "{status}");
}

fn redirected(dir: &Path, builder: &str) -> String {
    let root = dir.join("app");
    let log = dir.join("stderr");
    let status = Command::new(env!("CARGO_BIN_EXE_ridx"))
        .args(["index", ".", "--builder", builder])
        .current_dir(&root)
        .env("RIDX_CACHE_DIR", dir.join("cache"))
        .env("MITTS_CACHE_DIR", dir.join("mitts"))
        .env("CARGO_TERM_PROGRESS_WHEN", "never")
        .env("CARGO_TERM_COLOR", "never")
        .stderr(fs::File::create(&log).unwrap())
        .status()
        .unwrap();
    let stderr = fs::read_to_string(log).unwrap();
    assert!(status.success(), "{stderr}");
    stderr
}

#[test]
fn redirected_cargo_keeps_the_target_without_terminal_progress() {
    if find_driver_binary().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    project(&root);
    // Cargo normally waits half a second before drawing a progress bar.
    fs::write(root.join("build.rs"), "fn main() { if cfg!(feature = \"extra\") { std::thread::sleep(std::time::Duration::from_millis(900)); } }").unwrap();
    let log = redirected(dir.path(), "cargo");
    assert!(log.contains("1/1 app test behind"), "{log}");
    assert!(!log.contains("Building ["), "{log}");
}

#[test]
fn redirected_mitts_reports_the_failure_without_a_cached_pass() {
    if find_driver_binary().is_none() || Command::new("mitts").arg("--version").output().is_err() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    project(&root);
    // A syntax error leaves no shard. A second check would fail in the same way.
    fs::write(root.join("tests/behind.rs"), "fn broken( {\n").unwrap();
    let log = redirected(dir.path(), "mitts");
    let (checks, rest) = log.split_once("Extra check    : done").unwrap_or_else(|| panic!("{log}"));
    assert_eq!(checks.matches("1/1 app test behind").count(), 1, "{log}");
    assert!(checks.contains("check of required-feature targets failed"), "{log}");
    assert!(!rest.contains("Extra check"), "{log}");
}
