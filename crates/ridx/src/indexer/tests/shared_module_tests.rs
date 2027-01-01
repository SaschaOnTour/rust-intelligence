/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Independent roots which include the same source file without a common manifest.
use super::failed_build_tests::{index_opts, write};
use super::lsp_server::Server;
use super::{lock_indexer_test, new_test_dir, EnvGuard, TestDir};
use crate::indexer::{driver::find_driver_binary, orchestrate::try_run_indexing, session::build_session_index, IndexBuilder};
use crate::lsp::protocol::path_to_uri;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const SHARED: &str = "pub fn take(x: u8) -> u8 { x }\n";
const CALL: &str = "#[path = \"../../shared/x.rs\"] pub mod x;\npub fn f() -> u8 { x::take(1) }\n";

fn packages(names: &[&str]) -> Option<(TestDir, PathBuf)> {
    packages_with(names, |_| CALL)
}

fn packages_with(names: &[&str], source: impl Fn(&str) -> &'static str) -> Option<(TestDir, PathBuf)> {
    let driver = find_driver_binary()?;
    let dir = new_test_dir("ridx_shared_module");
    let root = dir.0.canonicalize().unwrap();
    write(&root, "shared/x.rs", SHARED);
    for name in names {
        let path = root.join(name);
        write(&path, "Cargo.toml", &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"));
        write(&path, "src/lib.rs", source(name));
        let mut opts = index_opts(&path, &root.join("cas"), &driver);
        opts.builder = Some(IndexBuilder::Mitts);
        try_run_indexing(opts).expect("index");
    }
    Some((dir, root))
}

fn uri(path: &Path) -> String {
    path_to_uri(path.to_str().unwrap())
}

fn folder_event(s: &mut Server, folder: &Path, adding: bool) {
    let item = json!({"name":"b","uri":uri(folder)});
    let (added, removed) = if adding { (vec![item], vec![]) } else { (vec![], vec![item]) };
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"added":added,"removed":removed}}}));
}

fn ask(s: &mut Server, method: &str, file: &str, line: u32, declaration: bool) -> Value {
    let col = if line == 0 { 8 } else { CALL.lines().nth(1).unwrap().find("take").unwrap() as u32 + 1 };
    s.send(json!({"method":format!("textDocument/{method}"), "params":{
        "textDocument":{"uri":file},"position":{"line":line,"character":col},"context":{"includeDeclaration":declaration},"newName":"accept"
    }}))
}

#[test]
fn an_unloaded_folder_cannot_have_uses_of_a_local_binding() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a"]) else { return };
    let b = root.join("b");
    write(&b, "Cargo.toml", "[package]\nname = \"b\"\nversion = \"0.1.0\"\n");
    for indexed in [false, true] {
        let mut s = Server::start(&if indexed { root.join("a") } else { b.clone() });
        if indexed {
            folder_event(&mut s, &b, true);
        }
        for (text, name) in [
            ("fn f() { let first = 1; let _ = first; }", "first"),
            ("fn f(first: u8) -> u8 { first }", "first"),
            ("fn f<'first>(x: &'first u8) {}", "first"),
            ("fn f() { 'first: loop { break 'first; } }", "first"),
        ] {
            s.shown.clear();
            let file = s.open_with(&root.join("loose.rs"), text);
            let at = text.find(name).unwrap() + 1;
            let result = s.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":file},"position":{"line":0,"character":at},"newName":"other"}}));
            assert_eq!(result["result"]["changes"][&file].as_array().map(Vec::len), Some(2), "{text} {result}");
            assert!(s.shown.is_empty(), "{:?}", s.shown);
        }
        let item = s.open_with(&root.join("loose.rs"), SHARED);
        let result = ask(&mut s, "rename", &item, 0, true);
        assert!(result.get("error").is_some(), "{result}");
    }
}

#[test]
fn external_module_rename_waits_for_an_open_project_without_an_index() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a"]) else { return };
    let mut s = Server::start(&root.join("a"));
    let shared = uri(&root.join("shared/x.rs"));
    let caller = uri(&root.join("a/src/lib.rs"));
    let one = ask(&mut s, "rename", &caller, 1, true);
    assert!(one["result"]["changes"].is_object(), "{one}");
    assert!(s.shown.iter().any(|m| m.contains("x.rs")), "{:?}", s.shown);
    let b = root.join("b");
    write(&b, "Cargo.toml", "[package]\nname = \"b\"\nversion = \"0.1.0\"\n[dependencies]\nmissing = {path = \"missing\"}\n");
    write(&b, "src/lib.rs", CALL);
    folder_event(&mut s, &b, true);
    for (file, line) in [(&shared, 0), (&caller, 1)] {
        let err = ask(&mut s, "rename", file, line, true);
        assert!(err["error"]["message"].as_str().is_some_and(|m| m.contains("no index") && m.contains(b.to_str().unwrap())), "{err}");
        s.shown.clear();
        let refs = ask(&mut s, "references", file, line, true);
        assert_eq!(refs["result"].as_array().map(Vec::len), Some(2), "{refs}");
        assert!(s.shown.iter().any(|m| m.contains("no index")), "{:?}", s.shown);
    }
    folder_event(&mut s, &b, false);
    assert!(ask(&mut s, "rename", &caller, 1, true)["result"]["changes"].is_object());
}

#[test]
fn an_unindexed_folder_does_not_block_renames_of_unrelated_sources() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a"]) else { return };
    let mut s = Server::start(&root.join("a"));
    let b = root.join("b");
    let source = uri(&root.join("a/src/lib.rs"));
    write(&b, "Cargo.toml", "[package]\nname = \"b\"\nversion = \"0.1.0\"\n");
    write(&b, "src/lib.rs", "pub fn foo() {}");
    folder_event(&mut s, &b, true);
    let rename = json!({"method":"textDocument/rename","params":{"textDocument":{"uri":source},"position":{"line":1,"character":7},"newName":"other"}});
    let ok = s.send(rename.clone());
    assert!(ok["result"]["changes"].is_object(), "{ok}");
    for src in ["include!(concat!(env!(\"OUT_DIR\"), \"/proto.rs\"));", "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/src/own.rs\"));", "include!(env!(\"UNKNOWN\"));"] {
        s.shown.clear();
        write(&b, "src/lib.rs", src);
        let answer = s.send(rename.clone());
        assert!(answer["result"]["changes"].is_object(), "{src}: {answer}");
        assert_eq!(!s.shown.is_empty(), src.contains("UNKNOWN"), "{src}: {:?}", s.shown);
    }
    write(&root, "link.rs", "include!(\"a/src/lib.rs\");");
    for link in ["#[path = \"../../a/src/lib.rs\"] mod shared;", "include!(\"../../a/src/lib.rs\");", "include!(\"../../link.rs\");"] {
        write(&b, "src/lib.rs", link);
        let rejected = s.send(rename.clone());
        assert!(rejected["error"]["message"].as_str().is_some_and(|m| m.contains("no index")), "{rejected}");
    }
}

#[test]
fn external_module_references_and_rename_follow_both_roots() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a", "b"]) else { return };
    let mut s = Server::start(&root.join("a"));
    let shared = uri(&root.join("shared/x.rs"));
    let a = uri(&root.join("a/src/lib.rs"));
    let b = uri(&root.join("b/src/lib.rs"));
    let one = ask(&mut s, "references", &shared, 0, true);
    assert_eq!(one["result"].as_array().map(Vec::len), Some(2), "{one}");
    let second = uri(&root.join("b"));
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"added":[{"name":"b","uri":second}],"removed":[]}}}));
    s.open(&root.join("shared/x.rs"));
    for (file, line) in [(&shared, 0), (&a, 1), (&b, 1)] {
        for include in [true, false] {
            let refs = ask(&mut s, "references", file, line, include);
            let found = refs["result"].as_array().unwrap();
            assert_eq!(found.len(), if include { 3 } else { 2 }, "{file} {refs}");
            for path in [&a, &b] {
                assert!(found.iter().any(|r| r["uri"] == *path), "{refs}");
            }
        }
        let answer = ask(&mut s, "rename", file, line, true);
        let changes = &answer["result"]["changes"];
        for path in [&a, &b, &shared] {
            assert_eq!(changes[path].as_array().map(Vec::len), Some(1), "{file} {answer}");
            assert_eq!(changes[path][0]["newText"], "accept");
        }
    }
    // A use in a new line still belongs to the second root.
    s.open_with(&root.join("b/src/lib.rs"), &format!("// shifted\n{CALL}"));
    let shifted = ask(&mut s, "rename", &a, 1, true);
    assert_eq!(shifted["result"]["changes"][&b][0]["range"]["start"]["line"], 2, "{shifted}");
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"removed":[{"name":"b","uri":second}],"added":[]}}}));
    let one = ask(&mut s, "references", &shared, 0, true);
    assert_eq!(one["result"].as_array().map(Vec::len), Some(2), "{one}");
}

#[test]
fn external_module_from_a_closed_caller_that_shifted_on_disk() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a", "b"]) else { return };
    let mut s = Server::start(&root.join("a"));
    let b = uri(&root.join("b"));
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"added":[{"name":"b","uri":b}],"removed":[]}}}));
    let caller = root.join("a/src/lib.rs");
    std::fs::write(&caller, format!("// new line\n{CALL}")).unwrap();
    let refs = ask(&mut s, "references", &uri(&caller), 2, true);
    assert_eq!(refs["result"].as_array().map(Vec::len), Some(3), "{refs}");
}

#[test]
fn an_external_module_must_not_capture_another_roots_local_name() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a", "b"]) else { return };
    let mut s = Server::start(&root.join("a"));
    let b = uri(&root.join("b"));
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"added":[{"name":"b","uri":b}],"removed":[]}}}));
    let other = "pub fn take(x: u8) -> u8 { x + 1 }\n";
    s.open_with(&root.join("b/src/lib.rs"), &format!("{CALL}{other}"));
    let answer = ask(&mut s, "rename", &uri(&root.join("a/src/lib.rs")), 1, true);
    let changes = &answer["result"]["changes"][uri(&root.join("b/src/lib.rs"))];
    assert_eq!(changes.as_array().map(Vec::len), Some(1), "{answer}");
    assert_eq!(changes[0]["range"]["start"]["line"], 1);
}

#[test]
fn external_module_buffer_is_checked_by_its_crate() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages(&["a"]) else { return };
    let _cache = EnvGuard::set("RIDX_CACHE_DIR", root.join("cas"));
    let shared = root.join("shared/x.rs");
    let a = root.join("a");
    let buffers = [(shared.clone(), SHARED.replace("take", "accept")), (a.join("src/lib.rs"), CALL.replace("take", "accept"))];
    let out = build_session_index(&a, &root.join("session"), &buffers).expect("compile the changed buffers");
    assert!(out.report.checked.contains(&shared), "{:?}", out.report);
    assert!(!out.report.messages.iter().any(|m| m["level"] == "error"), "{:?}", out.report);
}

#[test]
fn external_module_rename_respects_a_conflict_in_the_other_crate() {
    let _lock = lock_indexer_test();
    let conflict = "#[path = \"../../shared/x.rs\"] pub mod x;\nuse x::take;\nfn accept() {}\npub fn g() -> u8 { take(2) }\n";
    let Some((_dir, root)) = packages_with(&["a", "b"], |n| if n == "b" { conflict } else { CALL }) else { return };
    let mut s = Server::start(&root.join("a"));
    let b = uri(&root.join("b"));
    s.notify(json!({"method":"workspace/didChangeWorkspaceFolders","params":{"event":{"added":[{"name":"b","uri":b}],"removed":[]}}}));
    let answer = ask(&mut s, "rename", &uri(&root.join("a/src/lib.rs")), 1, true);
    assert!(answer.get("result").is_none() && answer["error"]["code"] == -32803, "{answer}");
}

#[test]
fn external_module_included_as_source_reports_its_own_errors() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages_with(&["a"], |_| "include!(\"../../shared/x.rs\");\npub fn f() -> u8 { take(1) }\n") else { return };
    let _cache = EnvGuard::set("RIDX_CACHE_DIR", root.join("cas"));
    let shared = root.join("shared/x.rs");
    let mut s = Server::start(&root.join("a"));
    let refs = ask(&mut s, "references", &uri(&shared), 0, true);
    assert_eq!(refs["result"].as_array().map(Vec::len), Some(2), "{refs}");
    let buffers = [(shared.clone(), SHARED.replace("{ x }", "{ false }"))];
    let out = build_session_index(&root.join("a"), &root.join("bad"), &buffers).expect("compile include");
    assert!(out.report.messages.iter().any(|m| m["code"]["code"] == "E0308"), "{:?}", out.report);
}

#[test]
fn another_roots_uses_prevent_a_deletion_or_a_partial_struct_conversion() {
    let _lock = lock_indexer_test();
    let Some(driver) = find_driver_binary() else { return };
    let dir = new_test_dir("ridx_shared_delete");
    let root = dir.0.canonicalize().unwrap();
    let (a, b) = (root.join("a"), root.join("b"));
    let shared = a.join("src/x.rs");
    write(&a, "src/x.rs", "pub fn take() {}\npub struct S { pub x: u8 }\npub struct T(pub u8);\n");
    write(&a, "src/lib.rs", "pub mod x;\n");
    write(&b, "src/lib.rs", "#[path = \"../../a/src/x.rs\"] pub mod x;\npub fn f() { x::take(); let _ = x::S { x: 2 }; let _ = x::T(2); }\n");
    for (folder, name) in [(&a, "a"), (&b, "b")] {
        write(folder, "Cargo.toml", &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"));
        let mut opts = index_opts(folder, &root.join("cas"), &driver);
        opts.builder = Some(IndexBuilder::Mitts);
        try_run_indexing(opts).expect("index");
    }
    let mut s = Server::start(&a);
    let shared = s.open(&shared);
    let delete = json!({"method":"ridx/safeDelete","params":{"textDocument":{"uri":shared},"position":{"line":0,"character":8}}});
    assert!(s.send(delete.clone())["result"]["edit"].is_object());
    let convert = |v: &Value| matches!(v["title"].as_str(), Some("Convert to tuple struct" | "Convert to named struct"));
    let actions = |s: &mut Server, line: u32| {
        let at = json!({"line":line,"character":11});
        let answer = s.send(json!({"method":"textDocument/codeAction","params":{"textDocument":{"uri":shared},"range":{"start":at,"end":at},"context":{"diagnostics":[]}}}));
        let actions = answer["result"].as_array().expect("code actions succeed");
        assert!(actions.iter().any(|a| a["data"]["id"] == "generate_impl"), "{answer}");
        actions.clone()
    };
    let action = actions(&mut s, 1).into_iter().find(convert).expect("one root");
    let missing = root.join("missing");
    write(&missing, "Cargo.toml", "[package]\nname = \"missing\"\nversion = \"0.1.0\"\n");
    write(&missing, "src/lib.rs", "include!(\"../../a/src/x.rs\");\n");
    folder_event(&mut s, &missing, true);
    assert_eq!(s.send(delete.clone())["result"]["reason"], "staleIndex");
    assert!(!actions(&mut s, 1).iter().any(convert));
    folder_event(&mut s, &missing, false);
    folder_event(&mut s, &b, true);
    let rejected = s.send(delete);
    assert_eq!(rejected["result"]["reason"], "used", "{rejected}");
    assert_eq!(rejected["result"]["remainingUses"][0]["uri"], uri(&b.join("src/lib.rs")));
    for line in [1, 2] {
        assert!(!actions(&mut s, line).iter().any(convert));
    }
    let late = s.send(json!({"method":"codeAction/resolve","params":action}));
    assert_eq!(late["error"]["code"], -32803, "{late}");

    folder_event(&mut s, &b, false);
    let dependent = root.join("dependent");
    write(&dependent, "Cargo.toml", "[package]\nname = \"dependent\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\na = { path = \"../a\" }\n");
    write(&dependent, "src/lib.rs", "pub fn run() { a::x::take(); let _ = a::x::S { x: 2 }; }\n");
    let mut opts = index_opts(&dependent, &root.join("cas"), &driver);
    opts.builder = Some(IndexBuilder::Mitts);
    try_run_indexing(opts).expect("index dependent");
    folder_event(&mut s, &dependent, true);
    let answer = s.send(json!({"method":"ridx/safeDelete","params":{"textDocument":{"uri":shared},"position":{"line":0,"character":8}}}));
    assert!(answer["result"]["refused"] == true, "{answer}");
    assert!(!actions(&mut s, 1).iter().any(convert));
}

#[test]
fn closing_a_saved_link_does_not_lose_the_other_owner() {
    let _lock = lock_indexer_test();
    let Some((_dir, root)) = packages_with(&["a", "b"], |name| if name == "a" { CALL } else { "pub fn empty() {}" }) else { return };
    let mut s = Server::start(&root.join("a"));
    folder_event(&mut s, &root.join("b"), true);
    let b = root.join("b/src/lib.rs");
    let uri_b = s.open_with(&b, CALL);
    std::fs::write(&b, CALL).unwrap();
    s.notify(json!({"method":"textDocument/didSave","params":{"textDocument":{"uri":uri_b}}}));
    s.notify(json!({"method":"textDocument/didClose","params":{"textDocument":{"uri":uri_b}}}));
    let result = ask(&mut s, "rename", &uri(&root.join("a/src/lib.rs")), 1, true);
    assert!(result.get("error").is_some() || result["result"]["changes"][&uri_b].is_array(), "{result}");
}

#[test]
fn a_conversion_also_checks_the_files_of_the_callers() {
    let _lock = lock_indexer_test();
    let Some(driver) = find_driver_binary() else { return };
    let dir = new_test_dir("ridx_shared_constructor");
    let root = dir.0.canonicalize().unwrap();
    write(&root, "a/src/shared.rs", "pub fn make() -> crate::S { crate::S { x: 1 } }\n");
    for name in ["a", "b"] {
        let package = root.join(name);
        write(&package, "Cargo.toml", &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"));
        let prefix = if name == "a" { "" } else { "#[path = \"../../a/src/shared.rs\"] " };
        write(&package, "src/lib.rs", &format!("pub struct S {{ pub x: u8 }}\n{prefix}pub mod shared;\n"));
        let mut opts = index_opts(&package, &root.join("cas"), &driver);
        opts.builder = Some(IndexBuilder::Mitts);
        try_run_indexing(opts).expect("index");
    }
    let mut s = Server::start(&root.join("a"));
    let source = s.open(&root.join("a/src/lib.rs"));
    let query = json!({"method":"textDocument/codeAction","params":{"textDocument":{"uri":source},
        "range":{"start":{"line":0,"character":11},"end":{"line":0,"character":11}},"context":{"diagnostics":[]}}});
    let first = s.send(query.clone());
    let convert = |a: &Value| a["title"] == "Convert to tuple struct";
    let mut deferred = first["result"].as_array().and_then(|list| list.iter().find(|a| convert(a))).unwrap_or_else(|| panic!("{first}")).clone();
    deferred.as_object_mut().unwrap().remove("edit");
    folder_event(&mut s, &root.join("b"), true);
    let second = s.send(query);
    let list = second["result"].as_array().expect("code actions succeed");
    assert!(!list.iter().any(convert) && !list.is_empty(), "{second}");
    let result = s.send(json!({"method":"codeAction/resolve","params":deferred}));
    assert!(result.get("error").is_some(), "{result}");
}
