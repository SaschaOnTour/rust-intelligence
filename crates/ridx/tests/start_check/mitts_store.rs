/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Required-feature checks in fresh worktrees must not leave one-use entries in Mitts (#252).

use super::{find_driver_binary, Command, Value};
use std::fs;
use std::path::Path;

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Count files under the persistent action cache, excluding temporary compiler output.
fn actions(dir: &Path, in_actions: bool) -> usize {
    let mut n = 0;
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let ty = entry.file_type().unwrap();
        if ty.is_dir() && !entry.file_name().to_string_lossy().starts_with("cas-ephemeral-") {
            n += actions(&entry.path(), in_actions || entry.file_name() == "actions");
        } else if in_actions && ty.is_file() {
            n += 1;
        }
    }
    n
}

fn copies(groups: usize) {
    let Some(driver) = find_driver_binary() else { return };
    if Command::new("mitts").arg("--version").output().is_err() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let store = tmp.path().join("mitts");
    // An unpacked dependency, as in gated_dependency_tests. This fixture needs no network.
    let dep = tmp.path().join("home/.cargo/registry/src/index.example-0/itoa");
    write(&dep, "Cargo.toml", "[package]\nname = \"itoa\"\nversion = \"1.0.0\"\nedition = \"2021\"\n");
    write(&dep, "src/lib.rs", "pub struct Buffer;\n");
    let mut action_counts = Vec::new();
    for copy in ["a", "b", "c"] {
        let root = tmp.path().join(copy);
        let mut manifest = r#"[package]
name = "app"
version = "0.1.0"
edition = "2021"

[workspace]

[dependencies]
itoa = { path = "../home/.cargo/registry/src/index.example-0/itoa", optional = true }

[features]
first = ["dep:itoa"]
second = ["dep:itoa"]
"#
        .to_string();
        for name in ["first", "second"].into_iter().take(groups) {
            manifest.push_str(&format!("\n[[test]]\nname = \"{name}\"\nrequired-features = [\"{name}\"]\n"));
            write(&root, &format!("tests/{name}.rs"), "#[test] fn check() { let _ = itoa::Buffer; }\n");
        }
        write(&root, "Cargo.toml", &manifest);
        write(&root, "src/lib.rs", "pub fn one() -> u8 { 1 }\n");
        let run = |args: &[&str]| {
            let out = Command::new(env!("CARGO_BIN_EXE_ridx"))
                .args(args)
                .current_dir(&root)
                .env("RIDX_DRIVER_BIN", &driver)
                .env("RIDX_CACHE_DIR", tmp.path().join("cache"))
                .env("MITTS_CACHE_DIR", &store)
                .env("MITTS_SHARE_WORKSPACE_CRATES", "1")
                .env("MITTS_RUSTC_WRAPPER_CACHE", "1")
                .env("CARGO_NET_OFFLINE", "true")
                .output()
                .unwrap();
            let log = format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            assert!(out.status.success(), "{copy}, {args:?}: {log}");
            log
        };
        let index = ["index", ".", "--builder", "mitts"];
        let log = run(&index);
        assert!(log.contains("Extra targets"), "{copy}: {log}");
        let manifest: Value = serde_json::from_slice(&fs::read(root.join("target/ridx/ridx_manifest.json")).unwrap()).unwrap();
        assert_eq!(manifest["not_indexed"], serde_json::json!([]), "{copy}: {log}");
        if copy == "b" {
            // A lookup at the use can succeed from the referring shard even when the dependency's own shard is missing.
            let check = || {
                let def = run(&["def", ".", "itoa::Buffer"]);
                assert!(def.contains("Definition: Buffer") && def.contains("itoa::Buffer"), "{def}");
            };
            check();
            let again = run(&index);
            assert!(again.contains("up to date"), "{again}");
            check();
        }
        action_counts.push(actions(&store, false));
    }
    assert_eq!(action_counts, [0, 0, 0], "persistent actions with {groups} group(s)");
}

#[test]
fn one_group_keeps_the_optional_dependency_but_no_actions() {
    copies(1);
}

#[test]
fn two_groups_keep_the_optional_dependency_but_no_actions() {
    copies(2);
}
