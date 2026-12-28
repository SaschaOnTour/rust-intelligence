/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Navigation before another compiler run.
use super::{kept_settings_tests::Sample, lock_indexer_test, lsp_server::place};
use crate::lsp::protocol::path_to_uri;
use serde_json::{json, Value};

const PACKAGE: &str = "[package]\nname='app'\nversion='0.1.0'\nedition='2021'\n";
const HELPER: &str = "pub fn helper() -> u32 {\n    1\n}\n";

fn uri(s: &Sample, file: &str) -> String {
    path_to_uri(s.root.join(file).to_str().unwrap())
}
fn ask(s: &mut Sample, file: &str, mark: &str, method: &str) -> Value {
    let (line, character) = place(&s.text_of(file), mark);
    let path = uri(s, file);
    s.server.send(json!({"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":path},"position":{"line":line,"character":character},"context":{"includeDeclaration":true}}}))["result"].clone()
}

#[test]
fn an_edited_declaration_from_a_closed_or_open_caller() {
    let _lock = lock_indexer_test();
    let lib = "mod parts;\n\npub fn all() -> u32 {\n    parts::helper()\n}\n";
    let Some(mut s) = Sample::of("ridx_changed_decl", &[("Cargo.toml", PACKAGE), ("src/lib.rs", lib), ("src/parts.rs", HELPER)]) else { return };
    s.edit("src/parts.rs", HELPER.replace("-> ", "->   "));
    for edit in [None, Some(lib.to_owned()), Some(format!("// new\n{lib}"))] {
        if let Some(text) = edit {
            s.edit("src/lib.rs", text);
        }
        let result = ask(&mut s, "src/lib.rs", "parts::|helper", "definition");
        let first = result.get(0).unwrap_or(&result);
        assert_eq!(first["uri"], uri(&s, "src/parts.rs"), "{result}");
        assert_eq!(first["range"]["start"], json!({"line":0,"character":7}));
    }
}

#[test]
#[cfg(unix)]
fn edited_link_uses_the_open_path() {
    let _lock = lock_indexer_test();
    let Some(mut s) = Sample::of("ridx_linked_def", &[("Cargo.toml", PACKAGE), ("src/lib.rs", "pub mod parts;\npub fn f(){parts::helper();}"), ("src/parts.rs", HELPER)]) else {
        return;
    };
    let alias = "src/alias.rs";
    std::os::unix::fs::symlink(s.root.join("src/parts.rs"), s.root.join(alias)).unwrap();
    s.edit(alias, format!("// before\n\n{HELPER}"));
    let result = ask(&mut s, "src/lib.rs", "parts::|helper", "definition");
    let first = result.get(0).unwrap_or(&result);
    assert_eq!(first["range"]["start"]["line"], 2);
    assert_eq!(first["uri"], uri(&s, alias));
}

#[test]
fn an_old_use_is_not_a_declaration() {
    let _lock = lock_indexer_test();
    let lib = "mod parts;\npub fn caller(){parts::foo();}";
    let Some(mut s) = Sample::of("ridx_use_not_def", &[("Cargo.toml", PACKAGE), ("src/lib.rs", lib), ("src/parts.rs", "pub fn foo() { foo(); }")]) else {
        return;
    };
    s.edit("src/parts.rs", "pub fn bar() { foo(); }".into());
    let result = ask(&mut s, "src/lib.rs", "parts::|foo", "definition");
    assert!(result.is_null() || result == json!([]), "{result}");
}

/// The index has no use of these. Asked in a file that it does not have, either, the references without the declaration were empty, and so were the highlights.
#[test]
fn the_first_uses_are_in_a_new_file() {
    let _lock = lock_indexer_test();
    let lib = "pub fn own() -> u8 {\n    1\n}\npub struct Unit;\nimpl Unit {\n    pub fn go(&self) {}\n}\n";
    let Some(mut s) = Sample::of("ridx_first_uses", &[("Cargo.toml", PACKAGE), ("src/lib.rs", lib), ("tests/a.rs", "#[test]\nfn a() {}\n")]) else { return };
    for file in ["tests/a.rs", "tests/new.rs"] {
        s.edit(file, "#[test]\nfn a() {\n    app::own();\n    app::Unit.go();\n}\n".into());
    }
    for (declared, used, line, col) in [("fn |own", "app::|own", 2, 9), ("struct |Unit", "app::|Unit", 3, 9), ("fn |go", "Unit.|go", 3, 14)] {
        let mut answers = Vec::new();
        for (file, mark) in [("src/lib.rs", declared), ("tests/a.rs", used), ("tests/new.rs", used)] {
            let (at, character) = place(&s.text_of(file), mark);
            let params = json!({ "textDocument": { "uri": uri(&s, file) }, "position": { "line": at, "character": character }, "context": { "includeDeclaration": false } });
            let answer = s.server.send(json!({ "method": "textDocument/references", "params": params }))["result"].clone();
            let mut places: Vec<String> = answer.as_array().into_iter().flatten().map(|one| format!("{} {}", one["uri"], one["range"]["start"])).collect();
            places.sort();
            for used_in in ["tests/a.rs", "tests/new.rs"] {
                let place = format!("{} {}", json!(uri(&s, used_in)), json!({ "line": line, "character": col }));
                assert!(places.contains(&place), "{used} asked in {file}: {places:?}");
            }
            answers.push(places);
        }
        assert!(answers.iter().all(|one| *one == answers[0]), "{used}: {answers:?}");
        let found = ask(&mut s, "tests/new.rs", used, "documentHighlight");
        assert_eq!(found[0]["range"]["start"], json!({ "line": line, "character": col }), "{used}: {found}");
    }
}
