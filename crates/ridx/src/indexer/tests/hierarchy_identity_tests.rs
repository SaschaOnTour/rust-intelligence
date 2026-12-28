/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The definition at either end of a type hierarchy edge.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use crate::lsp::protocol::path_to_uri;
use serde_json::json;
use std::path::Path;

fn check(e: &mut Edited, path: &Path, mark: &str, up: bool, expected: &[(&Path, &str, u64)]) {
    let prepared = e.ask("textDocument/prepareTypeHierarchy", path, mark, json!({}));
    let item = &prepared["result"][0];
    assert!(item.is_object(), "{mark}: {prepared}");
    let method = if up { "typeHierarchy/supertypes" } else { "typeHierarchy/subtypes" };
    let answer = e.server.send(json!({"method":method, "params":{"item":item}}));
    let results = answer["result"].as_array().unwrap();
    assert_eq!(results.len(), expected.len(), "{mark}: {answer}");
    for (path, name, line) in expected {
        let uri = path_to_uri(path.to_str().unwrap());
        assert!(results.iter().any(|r| r["uri"] == uri && r["name"] == *name && r["selectionRange"]["start"]["line"] == *line), "{mark}: {answer}");
    }
}

const PACKAGE: &str = "[package]\nname='alpha'\nversion='0.1.0'\nedition='2021'\n";

#[test]
fn same_type_name_in_two_crates() {
    let _lock = lock_indexer_test();
    let alpha = "pub trait First {}\npub struct Config;\nimpl First for Config {}\n";
    let beta = "pub trait Second {}\npub struct Config;\nuse Second as Alias;\nimpl Alias for Config {}\n";
    let files = [
        ("Cargo.toml", "[workspace]\nmembers=['alpha','beta']\nresolver='2'\n"),
        ("alpha/Cargo.toml", PACKAGE),
        ("alpha/src/lib.rs", alpha),
        ("beta/Cargo.toml", &PACKAGE.replace("alpha", "beta")),
        ("beta/src/lib.rs", beta),
    ];
    let Some(mut e) = Edited::of_files("ridx_two_configs", &files) else { return };
    for (file, name) in [(e.lib.clone(), "First"), (e.shapes.clone(), "Second")] {
        check(&mut e, &file, "struct |Config", true, &[(&file, name, 0)]);
        check(&mut e, &file, &format!("trait |{name}"), false, &[(&file, "Config", 1)]);
    }
}

#[test]
fn a_type_and_a_trait_named_config() {
    let _lock = lock_indexer_test();
    let lib = "pub mod types {
    pub struct Config;
    pub trait Store {}
    impl Store for Config {}
}
pub mod traits {
    pub trait Config {}
    pub struct Item;
    impl Config for Item {}
}
";
    let Some(mut e) = Edited::with("ridx_both_configs", lib) else { return };
    let file = e.lib.clone();
    check(&mut e, &file, "struct |Config", false, &[]);
    check(&mut e, &file, "trait |Config", true, &[]);
    check(&mut e, &file, "struct |Config", true, &[(&file, "Store", 2)]);
    check(&mut e, &file, "trait |Config", false, &[(&file, "Item", 7)]);
    e.edit(&file, &lib.replace("Config", "Options"));
    check(&mut e, &file, "for |Options", true, &[(&file, "Store", 2)]);
    check(&mut e, &file, "impl |Options", false, &[(&file, "Item", 7)]);
}

#[test]
fn a_multiline_impl_changes_on_disk() {
    let _lock = lock_indexer_test();
    let lib = "pub mod shapes;\npub trait First {}\npub trait Second {}\npub struct Config;\n";
    let shapes = "use crate::*;\nimpl\n    First\n    // line\n    // line\n    for Config {}\n";
    let files = [("Cargo.toml", PACKAGE), ("src/lib.rs", lib), ("src/shapes.rs", shapes)];
    let Some(mut e) = Edited::of_files("ridx_multiline_impl", &files) else { return };
    let file = e.lib.clone();
    std::fs::write(&e.shapes, shapes.replace("First", "Second")).unwrap();
    check(&mut e, &file, "struct |Config", true, &[(&file, "Second", 2)]);
    check(&mut e, &file, "trait |First", false, &[]);
}

#[test]
fn first_impl_in_the_editor() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Draw {}\npub struct Circle;\n";
    let Some(mut e) = Edited::with("ridx_first_impl", lib) else { return };
    let file = e.lib.clone();
    e.edit(&file, &format!("{lib}impl Draw for Circle {{}}\n"));
    check(&mut e, &file, "struct |Circle", true, &[(&file, "Draw", 0)]);
    check(&mut e, &file, "trait |Draw", false, &[(&file, "Circle", 1)]);
}
