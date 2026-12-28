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
const TEST: &str = "mod common;\n\nfn setup()->u32{\n    4\n}\n\n#[test]\nfn test_d(){\n    assert!(common::helper() > 0);\n}\n";

fn uri(s: &Sample, file: &str) -> String {
    path_to_uri(s.root.join(file).to_str().unwrap())
}
fn ask(s: &mut Sample, file: &str, mark: &str, method: &str) -> Value {
    let (line, character) = place(&s.text_of(file), mark);
    let path = uri(s, file);
    s.server.send(json!({"method":format!("textDocument/{method}"),"params":{"textDocument":{"uri":path},"position":{"line":line,"character":character},"context":{"includeDeclaration":true}}}))["result"].clone()
}

fn verify(s: &mut Sample, root: &str, shared: &str, mark: &str, line: u32) {
    let file = uri(s, root);
    let def = ask(s, root, mark, "definition");
    let first = def.get(0).unwrap_or(&def);
    assert_eq!(first["uri"], uri(s, shared), "{mark}: {def}");
    assert_eq!(first["range"]["start"], json!({"line":0,"character":7}));
    let mut places = vec![(shared, "fn |helper")];
    places.push((root, mark));
    if root.starts_with("tests/") {
        places.push(("tests/a.rs", "common::|helper"));
    }
    for (at, m) in places {
        let refs = ask(s, at, m, "references");
        assert_eq!(refs.as_array().into_iter().flatten().filter(|r| r["uri"] == file && r["range"]["start"]["line"] == line).count(), 1, "{refs}");
    }
    let prepared = ask(s, root, mark, "prepareCallHierarchy");
    let item = &prepared[0];
    assert_eq!(item["uri"], uri(s, shared), "{prepared}");
    let incoming = s.server.send(json!({"method":"callHierarchy/incomingCalls","params":{"item":item}}));
    assert!(
        incoming["result"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| c["from"]["uri"] == file && c["fromRanges"].as_array().into_iter().flatten().any(|r| r["start"]["line"] == line)),
        "{incoming}"
    );
}

#[test]
fn a_new_file_in_src_tests_still_sees_the_library() {
    let _lock = lock_indexer_test();
    let lib = "pub struct Config;\nimpl Config { pub fn own()->Self { Self } }\npub fn top() {}\n#[cfg(test)] mod tests;\n";
    let files = [("Cargo.toml", PACKAGE), ("src/lib.rs", lib), ("src/tests/mod.rs", "mod first;\npub fn shared(){}"), ("src/tests/first.rs", "#[test] fn first(){}")];
    let Some(mut s) = Sample::of("ridx_src_tests_module", &files) else { return };
    let file = "src/tests/second.rs";
    s.save(file, Some("use crate::Config;\n#[test] fn more(){crate::top(); super::shared(); let _=Config::own();}"), true);
    for (mark, source) in [("crate::|Config", "src/lib.rs"), ("crate::|top", "src/lib.rs"), ("super::|shared", "src/tests/mod.rs"), ("Config::|own", "src/lib.rs")] {
        let result = ask(&mut s, file, mark, "definition");
        assert_eq!(result.get(0).unwrap_or(&result)["uri"], uri(&s, source), "{mark}: {result}");
    }
}

#[test]
fn new_integration_test_on_disk() {
    let _lock = lock_indexer_test();
    let Some(mut s) =
        Sample::of("ridx_new_test", &[("Cargo.toml", PACKAGE), ("src/lib.rs", "pub fn f(){}"), ("tests/a.rs", TEST), ("tests/b.rs", TEST), ("tests/common/mod.rs", HELPER)])
    else {
        return;
    };
    let root = "tests/d.rs";
    std::fs::write(s.root.join(root), TEST).unwrap();
    let path = uri(&s, root);
    s.server.notify(json!({"method":"workspace/didChangeWatchedFiles","params":{"changes":[{"uri":path,"type":1}]}}));
    verify(&mut s, root, "tests/common/mod.rs", "common::|helper", 8);
    let (line, character) = place(TEST, "common::|helper");
    let refs = s.server.send(
        json!({"method":"textDocument/references","params":{"textDocument":{"uri":path},"position":{"line":line,"character":character},"context":{"includeDeclaration":false}}}),
    );
    for from in ["tests/a.rs", "tests/b.rs", root] {
        assert!(refs["result"].as_array().into_iter().flatten().any(|r| r["uri"] == uri(&s, from)), "{refs}");
    }
    let more = format!("{TEST}\nfn callback(){{let _p = common::helper;}}\nmod inner {{ mod common {{pub fn helper(){{}}}} fn g(){{common::helper();}} }}\n");
    s.edit(root, more);
    let value = ask(&mut s, root, "_p = common::|helper", "definition");
    let refs = ask(&mut s, "tests/common/mod.rs", "fn |helper", "references");
    let lines: Vec<_> = refs.as_array().into_iter().flatten().filter(|r| r["uri"] == path).map(|r| r["range"]["start"]["line"].as_u64().unwrap()).collect();
    assert!(lines.contains(&8) && lines.contains(&11) && !lines.contains(&12), "{refs}");
    assert_eq!(value.get(0).unwrap_or(&value)["uri"], uri(&s, "tests/common/mod.rs"));
    s.save(root, Some(TEST), true);
    s.index();
    verify(&mut s, root, "tests/common/mod.rs", "common::|helper", 8);
}

#[test]
fn new_binary_only_in_the_editor() {
    let _lock = lock_indexer_test();
    let Some(mut s) = Sample::of("ridx_new_binary", &[("Cargo.toml", PACKAGE), ("src/lib.rs", "pub fn f(){}"), ("src/shared.rs", HELPER)]) else { return };
    s.edit("src/main.rs", "mod shared;\nfn main(){shared::helper();}".to_string());
    verify(&mut s, "src/main.rs", "src/shared.rs", "shared::|helper", 1);
    s.edit("src/main.rs", "mod shared;\nfn main(){crate::shared::helper();\nself::shared::helper();}".to_string());
    verify(&mut s, "src/main.rs", "src/shared.rs", "crate::shared::|helper", 1);
    verify(&mut s, "src/main.rs", "src/shared.rs", "self::shared::|helper", 2);
}

const COMMON:&str="pub mod deep;\npub struct Config {pub size:u32}\nimpl Config {\npub fn fresh()->Config{Config{size:1}}\npub fn total(&self)->u32{self.size}\n}\npub const LIMIT:u32=3;\npub fn helper()->u32{LIMIT}\n";
const CALLS:&str="mod common;\nuse common::{helper, Config};\n#[test]\nfn check(){\nlet made=Config::fresh();\nlet _=made.total()+helper()+common::deep::inner()+common::LIMIT+made.size;\nassert!(common::helper()>0);\n}\n";

fn members(s: &mut Sample, root: &str) {
    for (mark, decl, line) in [
        ("Config::|fresh", "fn |fresh", 3),
        ("=|Config::", "struct |Config", 1),
        ("made.|total", "fn |total", 4),
        ("+|helper()", "fn |helper", 7),
        ("deep::|inner", "fn |inner", 0),
        ("common::|LIMIT", "const |LIMIT", 6),
        ("made.|size", "pub |size", 1),
        ("common::|helper()", "fn |helper", 7),
        ("{|helper", "fn |helper", 7),
    ] {
        let file = if line == 0 { "tests/common/deep.rs" } else { "tests/common/mod.rs" };
        let result = ask(s, root, mark, "definition");
        let d = result.get(0).unwrap_or(&result);
        assert_eq!(d["uri"], uri(s, file), "{root} {mark}: {d}");
        assert_eq!(d["range"]["start"]["line"], line, "{mark}");
        let (l, c) = place(&s.text_of(root), mark);
        let refs = ask(s, file, decl, "references");
        assert_eq!(
            refs.as_array().into_iter().flatten().filter(|r| r["uri"] == uri(s, root) && r["range"]["start"] == json!({"line":l,"character":c})).count(),
            1,
            "{root} {mark}: {refs}"
        );
    }
    let hover = ask(s, root, "made.|total", "hover");
    assert!(hover.to_string().contains("total"), "{hover}");
    let completions = ask(s, root, "common::|helper()", "completion");
    assert!(completions.to_string().contains("helper"), "{completions}");
    let u = uri(s, "tests/common/mod.rs");
    let answer = s.server.send(json!({"method":"textDocument/rename","params":{"textDocument":{"uri":u},"position":{"line":4,"character":7},"newName":"whole"}}));
    assert!(answer.to_string().contains(&uri(s, root)), "{root}: {answer}");
}

#[test]
fn members_in_a_new_test_and_an_edited_one() {
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", PACKAGE),
        ("src/lib.rs", "pub fn f(){}"),
        ("tests/z.rs", CALLS),
        ("tests/a.rs", "#[test] fn unrelated(){}"),
        ("tests/common/mod.rs", COMMON),
        ("tests/common/deep.rs", "pub fn inner()->u32{2}"),
    ];
    let Some(mut s) = Sample::of("ridx_new_test_members", &files) else { return };
    s.edit("tests/d.rs", CALLS.into());
    members(&mut s, "tests/d.rs");
    s.edit("tests/a.rs", CALLS.into());
    members(&mut s, "tests/a.rs");
    s.edit("tests/common/mod.rs", format!("{COMMON}\npub fn latest(){{}}"));
    s.edit("tests/d.rs", format!("{CALLS}\nfn now(){{common::latest();}}"));
    let latest = ask(&mut s, "tests/d.rs", "common::|latest", "definition");
    assert_eq!(latest.get(0).unwrap_or(&latest)["uri"], uri(&s, "tests/common/mod.rs"));
}

#[test]
fn module_by_path_in_another_package() {
    let _lock = lock_indexer_test();
    let files = [
        ("Cargo.toml", "[workspace]\nmembers=['app','other']\nresolver='2'\n"),
        ("app/Cargo.toml", PACKAGE),
        ("app/src/lib.rs", "pub fn f(){}"),
        ("other/Cargo.toml", "[package]\nname='other'\nversion='0.1.0'\nedition='2021'"),
        ("other/src/lib.rs", "pub fn other(){}"),
        ("other/tests/a.rs", CALLS),
        ("other/tests/common/mod.rs", COMMON),
        ("other/tests/common/deep.rs", "pub fn inner()->u32{2}"),
    ];
    let Some(mut s) = Sample::of("ridx_new_cross", &files) else { return };
    let root = "app/tests/d.rs";
    let common = "other/tests/common/mod.rs";
    s.edit(root, format!("#[path=\"../../other/tests/common/mod.rs\"] {CALLS}"));
    let result = ask(&mut s, root, "made.|total", "definition");
    assert_eq!(result.get(0).unwrap_or(&result)["uri"], uri(&s, common));
    let refs = ask(&mut s, common, "fn |total", "references");
    assert!(refs.as_array().into_iter().flatten().any(|r| r["uri"] == uri(&s, root)), "{refs}");
}

#[test]
fn a_programs_type_and_the_librarys_type() {
    let _lock = lock_indexer_test();
    let files = [("Cargo.toml", PACKAGE), ("src/lib.rs", "pub mod common;\npub struct Config;"), ("src/common/mod.rs", COMMON), ("src/common/deep.rs", "pub fn inner()->u32{2}")];
    let Some(mut s) = Sample::of("ridx_new_bin_and_lib", &files) else { return };
    for (file, path) in [("src/bin/tool.rs", "../common/mod.rs"), ("examples/show.rs", "../src/common/mod.rs")] {
        s.edit(file, format!("#[path=\"{path}\"] mod common;\nfn main(){{\nlet _:app::Config=app::Config;\nlet _:common::Config=common::Config::fresh();\n}}"));
        for (mark, where_, other) in [("_:app::|Config", "src/lib.rs", 3), ("_:common::|Config", "src/common/mod.rs", 2)] {
            let result = ask(&mut s, file, mark, "definition");
            assert_eq!(result.get(0).unwrap_or(&result)["uri"], uri(&s, where_), "{file} {result}");
            let refs = ask(&mut s, file, mark, "references");
            assert!(!refs.as_array().into_iter().flatten().any(|r| r["uri"] == uri(&s, file) && r["range"]["start"]["line"] == other), "{refs}");
        }
    }
}
