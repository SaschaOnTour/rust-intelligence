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

#[test]
fn a_check_behind_a_feature_reports_its_target_before_it_finishes() {
    if find_driver_binary().is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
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
