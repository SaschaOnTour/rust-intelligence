/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Code that a `#[cfg(…)]` leaves out, while files, targets and flags change around it: a server that was asked before knows the uses there are now.
//! `elsewhere` is a flag that no build here has.

use super::kept_settings_tests::Sample;
use super::lock_indexer_test;
use super::lsp_server::place;
use crate::lsp::protocol::path_to_uri;
use serde_json::{json, Value};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

fn ask(sample: &mut Sample, method: &str, (file, mark): (&str, &str), more: Value) -> Value {
    let (path, text) = (sample.root.join(file), sample.text_of(file));
    let (line, character) = place(&text, mark);
    let mut params = json!({ "textDocument": { "uri": path_to_uri(path.to_str().unwrap()) }, "position": { "line": line, "character": character } });
    params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    sample.server.send(json!({ "method": format!("textDocument/{method}"), "params": params }))["result"].clone()
}

/// The places in `answer`: `src/lib.rs:2`.
fn places(answer: &Value, file: &str) -> Vec<String> {
    let of = |one: &Value| {
        let file = one["uri"].as_str().map_or(file, |uri| uri.rsplit("/ws/").next().unwrap());
        format!("{file}:{}", one["range"]["start"]["line"].as_u64().unwrap() + 1)
    };
    let mut all: Vec<String> = answer.as_array().into_iter().flatten().map(of).collect();
    all.sort();
    all
}

/// Those that the edits of a rename are at.
fn edited(renamed: &Value) -> Vec<String> {
    places(&json!(edits_of(renamed)), "")
}

fn edits_of(renamed: &Value) -> Vec<Value> {
    let in_changes = renamed["changes"].as_object().into_iter().flatten().map(|(uri, edits)| (uri.as_str(), edits));
    let of_document = |document: &'_ Value| Some((document["textDocument"]["uri"].as_str()?.to_string(), document["edits"].clone()));
    let in_documents: Vec<(String, Value)> = renamed["documentChanges"].as_array().into_iter().flatten().filter_map(of_document).collect();
    let edits = in_changes.chain(in_documents.iter().map(|(uri, edits)| (uri.as_str(), edits)));
    let mut all: Vec<Value> =
        edits.flat_map(|(uri, edits)| edits.as_array().into_iter().flatten().map(move |edit| json!({ "uri": uri, "range": edit["range"], "newText":edit["newText"] }))).collect();
    all.sort_by_cached_key(Value::to_string);
    all
}

fn uses(sample: &mut Sample, at: (&str, &str)) -> Vec<String> {
    places(&ask(sample, "references", at, json!({ "context": { "includeDeclaration": false } })), at.0)
}

#[test]
fn a_name_in_a_test_macro_reaches_other_library_features() {
    let _lock = lock_indexer_test();
    let manifest = format!("{MANIFEST}[features]\nmore=[]\n");
    let files = [
        ("Cargo.toml", manifest.as_str()),
        ("src/lib.rs", "pub struct Vector;\npub fn keep(_: Vector) {}\n#[cfg(feature=\"more\")] mod more;\n"),
        ("src/more.rs", "pub fn other(_: crate::Vector) {}\n"),
        ("tests/api.rs", "#[macro_use] mod support;\nuse app::Vector;\n#[test] fn test(){make!();}\n"),
        ("tests/support/mod.rs", "macro_rules! make {\n () => { let _: Vector = Vector; };\n}\n"),
    ];
    let Some(mut sample) = Sample::of("ridx_feature_in_macro", &files) else { return };
    let declaration = ("src/lib.rs", "struct |Vector");
    let rename = |s: &mut Sample, at| {
        let answer = ask(s, "rename", at, json!({"newName":"Direction"}));
        edits_of(&answer)
    };
    let expected = rename(&mut sample, declaration);
    assert_eq!(places(&json!(expected), ""), ["src/lib.rs:1", "src/lib.rs:2", "src/more.rs:1", "tests/api.rs:2", "tests/support/mod.rs:2", "tests/support/mod.rs:2"]);
    let refs = uses(&mut sample, declaration);
    assert!(refs.iter().any(|one| one == "src/more.rs:1"));
    for at in [("src/lib.rs", "_: |Vector"), ("tests/api.rs", "app::|Vector"), ("tests/support/mod.rs", ": |Vector")] {
        assert_eq!(rename(&mut sample, at), expected, "{at:?}");
        assert_eq!(uses(&mut sample, at), refs, "{at:?}");
    }
    let file = "tests/support/mod.rs";
    sample.edit(file, format!("// unsaved\n{}", sample.text_of(file)));
    let in_macro = (file, ": |Vector");
    let edits = rename(&mut sample, declaration);
    assert!(places(&json!(edits), "").iter().any(|one| one == "src/more.rs:1"));
    assert_eq!(rename(&mut sample, in_macro), edits);
    assert_eq!(uses(&mut sample, in_macro), uses(&mut sample, declaration));
}

#[test]
fn tests_that_go_away() {
    let _lock = lock_indexer_test();
    let test = "#[test]\nfn works() { assert!(app::count() > 0); }\n";
    let store = "pub fn held() -> usize { 3 }\n#[cfg(elsewhere)]\npub fn there() -> usize { crate::count() + 1 }\n";
    let files = [
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "mod store;\npub fn count() -> usize { store::held() }\n"),
        ("src/store.rs", store),
        ("tests/aa.rs", test),
        ("tests/bb.rs", test),
    ];
    let Some(mut sample) = Sample::of("ridx_left_out_tests_gone", &files) else { return };
    let asked = ("src/lib.rs", "fn |count");
    assert_eq!(uses(&mut sample, asked), ["src/store.rs:3", "tests/aa.rs:2", "tests/bb.rs:2"]);
    sample.save("tests/aa.rs", None, true);
    sample.save("tests/bb.rs", None, true);
    sample.index();
    // The library is another one of the units now.
    assert_eq!(uses(&mut sample, asked), ["src/store.rs:3"]);
}

#[test]
fn a_build_script_sets_another_flag() {
    let _lock = lock_indexer_test();
    let script = |flag: &str| format!("fn main() {{\n    println!(\"cargo::rustc-check-cfg=cfg(modern)\");\n    println!(\"cargo::rustc-{flag}\");\n}}\n");
    let way = |condition: &str| format!("pub fn one() -> u32 {{ 1 }}\n#[cfg({condition})]\npub fn way() -> u32 {{ crate::base() }}\n");
    let (first, old, new) = (script("env=NONE=1"), way("not(modern)"), way("modern"));
    let lib = "mod old;\nmod new;\npub fn base() -> u32 { old::one() + new::one() }\n";
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", lib), ("src/old.rs", &old), ("src/new.rs", &new), ("build.rs", &first)];
    let Some(mut sample) = Sample::of("ridx_left_out_flag", &files) else { return };
    for flag in ["env=NONE=1", "cfg=modern", "env=NONE=1"] {
        sample.save("build.rs", Some(&script(flag)), true);
        sample.index();
        assert_eq!(uses(&mut sample, ("src/lib.rs", "fn |base")), ["src/new.rs:3", "src/old.rs:3"], "{flag}");
    }
}

#[test]
fn an_open_module_that_a_save_leaves_out() {
    let _lock = lock_indexer_test();
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", "mod part;\npub fn base() {}\n"), ("src/part.rs", "pub fn own() { crate::base() }\npub fn other() { own() }\n")];
    let Some(mut sample) = Sample::of("ridx_left_out_open", &files) else { return };
    sample.edit("src/part.rs", files[2].1.to_string());
    for lib in [files[1].1, "#[cfg(elsewhere)]\nmod part;\npub fn base() {}\n"] {
        sample.save("src/lib.rs", Some(lib), true);
        sample.index();
        assert_eq!(uses(&mut sample, ("src/lib.rs", "fn |base")), ["src/part.rs:1"], "{lib}");
        let marked = ask(&mut sample, "documentHighlight", ("src/part.rs", "fn |own"), json!({}));
        assert_eq!(places(&marked, "src/part.rs"), ["src/part.rs:1", "src/part.rs:2"], "{lib}");
    }
}

#[test]
fn a_closed_file_that_changes_with_nobody_telling() {
    let _lock = lock_indexer_test();
    let there = "pub fn own() { crate::base() }\n";
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", "#[cfg(elsewhere)]\nmod there;\npub fn base() {}\n"), ("src/there.rs", there)];
    let Some(mut sample) = Sample::of("ridx_left_out_untold", &files) else { return };
    for text in [there.to_string(), format!("// One line more.\n{there}")] {
        sample.save("src/there.rs", Some(&text), false);
        let found = ask(&mut sample, "definition", ("src/there.rs", "crate::|base"), json!({}));
        assert_eq!(places(&if found.is_array() { found } else { json!([found]) }, ""), ["src/lib.rs:3"], "{text}");
        assert!(ask(&mut sample, "hover", ("src/there.rs", "crate::|base"), json!({})).to_string().contains("pub fn base()"), "{text}");
    }
}

#[test]
fn a_file_that_a_path_names_is_made_beside_a_folder() {
    let _lock = lock_indexer_test();
    let lib = "#[cfg(elsewhere)]\n#[path = \"os/win.rs\"]\nmod sys;\npub fn base() {}\n";
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", lib), ("src/os/win/mod.rs", "pub fn none() {}\n")];
    let Some(mut sample) = Sample::of("ridx_left_out_path", &files) else { return };
    assert!(uses(&mut sample, ("src/lib.rs", "fn |base")).is_empty());
    sample.save("src/os/win.rs", Some("pub fn own() { crate::base() }\n"), true);
    assert_eq!(uses(&mut sample, ("src/lib.rs", "fn |base")), ["src/os/win.rs:1"]);
}

/// Each configuration has a line of its own for one file.
#[test]
fn a_module_that_two_lines_declare() {
    let _lock = lock_indexer_test();
    let lib =
        "#[cfg(not(elsewhere))]\nmod part;\n#[cfg(elsewhere)]\npub mod part;\npub fn own() -> u8 { part::one() }\n#[cfg(elsewhere)]\npub fn there() -> u8 { crate::part::one() }\n";
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", lib), ("src/part.rs", "pub fn one() -> u8 { 1 }\npub fn two() -> u8 { super::part::one() }\n")];
    let Some(mut sample) = Sample::of("ridx_left_out_two_lines", &files) else { return };
    for at in
        [("src/lib.rs", ")]\nmod |part"), ("src/lib.rs", "pub mod |part"), ("src/lib.rs", "own() -> u8 { |part"), ("src/lib.rs", "crate::|part"), ("src/part.rs", "super::|part")]
    {
        let renamed = ask(&mut sample, "rename", at, json!({ "newName": "piece" }));
        assert_eq!(edited(&renamed), ["src/lib.rs:2", "src/lib.rs:4", "src/lib.rs:5", "src/lib.rs:7", "src/part.rs:2"], "{at:?}: {renamed}");
    }
    assert!(sample.server.shown.is_empty(), "{:?}", sample.server.shown);
}

#[test]
fn a_new_example_is_renamed_as_the_editor_has_it() {
    let _lock = lock_indexer_test();
    let example = "fn main() {\n    app::limit();\n}\n";
    let files = [("Cargo.toml", MANIFEST), ("src/lib.rs", "pub fn limit() {}\n"), ("src/other.rs", "")];
    let Some(mut sample) = Sample::of("ridx_left_out_example", &files) else { return };
    sample.save("examples/show.rs", Some(example), true);
    sample.edit("examples/show.rs", format!("//! Shows it.\n\n{example}"));
    let renamed = ask(&mut sample, "rename", ("src/lib.rs", "fn |limit"), json!({ "newName": "most" }));
    assert_eq!(edited(&renamed), ["examples/show.rs:4", "src/lib.rs:1"]);
}
