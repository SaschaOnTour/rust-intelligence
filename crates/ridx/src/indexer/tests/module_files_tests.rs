/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Renames of modules. A file or a folder gets another name with its module, and each line that leads there has to lead there afterwards: those of the other
//! programs, paths in strings, and lines that the index has nothing of.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::uses_left_out_tests::project_with;
use crate::lsp::protocol::uri_to_path;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MANIFEST: (&str, &str) = (
    "Cargo.toml",
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nmore = []\n\n[[test]]\nname = \"gated\"\nrequired-features = [\"more\"]\n\n[workspace]\n",
);

/// All the ways to a file. `common` is a folder.
const FILES: [(&str, &str); 12] = [
    ("src/lib.rs", ""),
    ("tests/common/mod.rs", "pub mod deep;\npub fn helper() -> u32 {\n    deep::below()\n}\n"),
    ("tests/common/deep.rs", "pub fn below() -> u32 {\n    2\n}\n"),
    ("tests/a.rs", "mod common;\n#[test]\nfn it() {\n    common::helper();\n}\n"),
    ("tests/path.rs", "#[path = \"common/mod.rs\"]\nmod helpers;\n#[test]\nfn it() {\n    helpers::helper();\n}\n"),
    ("tests/inline.rs", "#[path = \"common\"]\nmod outer {\n    pub mod deep;\n}\n#[test]\nfn it() {\n    outer::deep::below();\n}\n"),
    ("tests/taken.rs", "include!(\"common/deep.rs\");\n#[test]\nfn it() {\n    below();\n}\n"),
    ("tests/text.rs", "#[test]\nfn it() {\n    assert!(include_str!(\"common/deep.rs\").len() > 1);\n}\n"),
    ("tests/made.rs", "macro_rules! mods {\n    ($($name:ident)*) => {\n        $(mod $name;)*\n    };\n}\nmods!(common);\n#[test]\nfn it() {\n    common::helper();\n}\n"),
    ("tests/off.rs", "#[cfg(any())]\nmod common;\n#[test]\nfn it() {}\n"),
    ("tests/gated.rs", "mod common;\n#[test]\nfn it() {\n    common::helper();\n}\n"),
    ("tests/other.rs", "mod own {\n    pub fn common() {}\n}\n#[test]\nfn it() {\n    own::common();\n}\n"),
];

/// The texts after a rename, and the files and folders that it moves.
fn renamed(e: &mut Edited, file: &Path, mark: &str, new_name: &str) -> (BTreeMap<PathBuf, String>, Vec<(PathBuf, PathBuf)>) {
    let answer = e.ask("textDocument/rename", file, mark, json!({ "newName": new_name }));
    let all = answer["result"]["documentChanges"].as_array().unwrap_or_else(|| panic!("{mark}: {answer}"));
    let edits: serde_json::Map<String, Value> = all.iter().filter_map(|change| Some((change["textDocument"]["uri"].as_str()?.to_string(), change["edits"].clone()))).collect();
    let path = |uri: &Value| PathBuf::from(uri_to_path(uri.as_str().unwrap()));
    let moves = all.iter().filter(|change| change["kind"] == "rename").map(|change| (path(&change["oldUri"]), path(&change["newUri"]))).collect();
    (e.after(&json!({ "result": { "changes": edits } })).unwrap(), moves)
}

fn refusal(e: &mut Edited, file: &Path, mark: &str) -> String {
    let answer = e.ask("textDocument/rename", file, mark, json!({ "newName": "shared" }));
    answer["error"]["message"].as_str().unwrap_or_else(|| panic!("{mark}: {answer}")).to_string()
}

#[test]
fn all_lines_that_lead_to_a_module_go_with_it() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project_with("ridx_module_lines", &[MANIFEST], &FILES) else { return };
    let path = |file: &str| files.iter().find(|(path, _)| path.ends_with(file)).unwrap().0.clone();
    let check = |e: &mut Edited, (file, mark): (&str, &str), (old, new): (&str, &str), moves: &[(PathBuf, PathBuf)]| {
        let (texts, moved) = renamed(e, &path(file), mark, new);
        assert_eq!(moved, moves, "{file} {mark}");
        for (of, _) in &files {
            let text = &e.texts[of];
            let expected = if of.ends_with("tests/other.rs") { text.clone() } else { text.replace(old, new) };
            assert_eq!(texts[of], expected, "{file} {mark}: {of:?}");
        }
    };
    let tests = path("tests/a.rs").parent().unwrap().to_path_buf();
    let folder = [(tests.join("common"), tests.join("shared"))];
    let file = [(tests.join("common/deep.rs"), tests.join("common/low.rs"))];
    for at in [("tests/a.rs", "mod com|mon;"), ("tests/a.rs", "com|mon::helper"), ("tests/made.rs", "mods!(com|mon)")] {
        check(&mut e, at, ("common", "shared"), &folder);
    }
    for at in [("tests/common/mod.rs", "mod de|ep;"), ("tests/common/mod.rs", "de|ep::below"), ("tests/inline.rs", "outer::de|ep")] {
        check(&mut e, at, ("deep", "low"), &file);
    }
    // Lines that nobody saved.
    for (file, before, after) in [
        ("tests/path.rs", "\"common/mod.rs\"", "r\"./common/mod.rs\""),
        ("tests/other.rs", "mod own {", "#[path = \"common/deep.rs\"]\nmod lone;\nmod own {"),
        ("tests/a.rs", "mod common;", "// Moved down.\npub(crate) mod common;"),
    ] {
        let file = path(file);
        let text = e.texts[&file].replace(before, after);
        e.edit(&file, &text);
    }
    let (texts, moved) = renamed(&mut e, &path("tests/a.rs"), "mod com|mon;", "shared");
    assert_eq!(moved, folder);
    let new = |file: &str| texts[&path(file)].lines().take(2).collect::<Vec<_>>().join(" ");
    assert_eq!(new("tests/a.rs"), "// Moved down. pub(crate) mod shared;");
    assert_eq!((new("tests/path.rs"), new("tests/other.rs")), ("#[path = \"./shared/mod.rs\"] mod helpers;".to_string(), "#[path = \"shared/deep.rs\"] mod lone;".to_string()));
}

/// The modules of one that is written with braces are in a folder of its name.
#[test]
fn a_module_with_braces_has_a_folder() {
    let _lock = lock_indexer_test();
    let files = [
        ("src/lib.rs", "pub mod http {\n    pub mod client;\n}\npub fn go() -> u32 {\n    http::client::one()\n}\n"),
        ("src/http/client.rs", "pub fn one() -> u32 {\n    1\n}\n"),
        ("tests/gated.rs", ""),
    ];
    let Some((mut e, files)) = project_with("ridx_module_braces", &[MANIFEST], &files) else { return };
    let lib = &files[0].0;
    for mark in ["mod ht|tp", "ht|tp::client"] {
        let (texts, moved) = renamed(&mut e, lib, mark, "web");
        assert_eq!(moved, [(lib.with_file_name("http"), lib.with_file_name("web"))], "{mark}");
        assert_eq!(texts[lib], files[0].1.replace("http", "web"), "{mark}");
    }
}

/// Modules that the call of a macro declares are beside the file, or in the folder of the module around the call.
#[test]
fn modules_that_a_macro_declares() {
    let _lock = lock_indexer_test();
    let one = "pub fn one() -> u32 {\n    1\n}\n";
    let files = [
        ("src/lib.rs", "macro_rules! mods {\n    ($($name:ident)*) => {\n        $(pub mod $name;)*\n    };\n}\nmods!(part);\npub mod outer {\n    mods!(inner);\n}\npub fn go() -> u32 {\n    part::one() + outer::inner::one()\n}\n"),
        ("src/part.rs", one),
        ("src/outer/inner.rs", one),
        ("src/outer/part.rs", one),
        ("tests/gated.rs", ""),
    ];
    let Some((mut e, files)) = project_with("ridx_module_made", &[MANIFEST], &files) else { return };
    let lib = &files[0].0;
    // It has the name already.
    assert_eq!(e.renamed(lib, "mods!(pa|rt)", "part")[lib], files[0].1);
    for (mark, name, file) in [("mods!(pa|rt)", "part", 1), ("pa|rt::one", "part", 1), ("mods!(in|ner)", "inner", 2), ("outer::in|ner", "inner", 2)] {
        let (texts, moved) = renamed(&mut e, lib, mark, "other");
        assert_eq!(moved, [(files[file].0.clone(), files[file].0.with_file_name("other.rs"))], "{mark}");
        assert_eq!(texts[lib], files[0].1.replace(name, "other"), "{mark}");
    }
}

/// The file that has its name is another module.
#[test]
fn a_module_that_a_macro_declares_without_a_file() {
    let _lock = lock_indexer_test();
    let lib = "macro_rules! empty {\n    ($name:ident) => {\n        pub mod $name {}\n    };\n}\nempty!(part);\n#[path = \"part.rs\"]\npub mod other;\n";
    let files = [("src/lib.rs", lib), ("src/part.rs", "pub fn one() {}\n"), ("tests/gated.rs", "")];
    let Some((mut e, files)) = project_with("ridx_module_made_empty", &[MANIFEST], &files) else { return };
    let answer = e.ask("textDocument/rename", &files[0].0, "empty!(pa|rt)", json!({ "newName": "bare" }));
    assert!(answer["result"]["documentChanges"].as_array().is_none_or(|all| all.iter().all(|change| change["kind"] != "rename")), "{answer}");
    assert_eq!(e.after(&answer).unwrap()[&files[0].0], lib.replace("empty!(part)", "empty!(bare)"));
}

/// `mod child;` in the file is one of the library, and beside it for the program that takes it in by its path.
#[test]
fn one_line_that_leads_to_two_files() {
    let _lock = lock_indexer_test();
    let child = "pub fn one() -> u32 {\n    1\n}\n";
    let files = [
        ("src/lib.rs", "pub mod outer;\n"),
        ("src/outer.rs", "pub mod child;\npub fn top() -> u32 {\n    child::one()\n}\n"),
        ("src/outer/child.rs", child),
        ("src/child.rs", child),
        ("tests/a.rs", "#[path = \"../src/outer.rs\"]\nmod outer;\n#[test]\nfn it() {\n    outer::top();\n}\n"),
        ("tests/gated.rs", ""),
    ];
    let Some((mut e, files)) = project_with("ridx_module_two_files", &[MANIFEST], &files) else { return };
    let (texts, mut moved) = renamed(&mut e, &files[1].0, "mod chi|ld", "part");
    moved.sort();
    let own = |file: &Path| (file.to_path_buf(), file.with_file_name("part.rs"));
    let mut expected = vec![own(&files[2].0), own(&files[3].0)];
    expected.sort();
    assert_eq!((moved, &texts[&files[1].0]), (expected, &files[1].1.replace("child", "part")));
}

#[test]
fn a_file_that_a_manifest_names_stays() {
    let _lock = lock_indexer_test();
    let manifest = MANIFEST.1.replace("[workspace]", "[[test]]\nname = \"run\"\npath = \"tests/common/run.rs\"\n\n[workspace]");
    let files = [
        ("src/lib.rs", ""),
        ("tests/common/mod.rs", "pub fn helper() {}\n"),
        ("tests/common/run.rs", "#[test]\nfn it() {}\n"),
        ("tests/a.rs", "mod common;\n#[test]\nfn it() {\n    common::helper();\n}\n"),
        ("tests/gated.rs", ""),
    ];
    let Some((mut e, files)) = project_with("ridx_module_manifest", &[("Cargo.toml", manifest.as_str())], &files) else { return };
    let message = refusal(&mut e, &files[3].0, "mod com|mon");
    let run = PathBuf::from("tests").join("common").join("run.rs");
    let expected = format!("has a target in its file {}", run.display());
    assert!(message.starts_with("Cannot rename the module: ") && message.ends_with(&expected), "{message}");
    // Cargo does not read a manifest that names a missing package.
    let own = files[0].0.ancestors().nth(2).unwrap().join("Cargo.toml");
    std::fs::write(&own, manifest.replace("[workspace]", "[workspace]\nmembers = [\"gone\"]")).unwrap();
    let message = refusal(&mut e, &files[3].0, "mod com|mon");
    assert!(message.starts_with("Cannot rename the module: ") && message.ends_with(&expected), "{message}");
}

/// The second program has the folder by a link, whose name is that of the module.
#[cfg(unix)]
#[test]
fn a_line_that_a_link_leads_on_from_stands_in_the_way() {
    let _lock = lock_indexer_test();
    let program = "mod common;\n#[test]\nfn it() {\n    common::helper();\n}\n";
    let files = [
        ("src/lib.rs", ""),
        ("tests/common/mod.rs", "pub fn helper() {}\n"),
        ("tests/a.rs", program),
        ("tests/b/main.rs", program),
        ("tests/gated.rs", ""),
        ("tests/b/common/mod.rs", "pub fn helper() {}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_module_link", &[MANIFEST], &files) else { return };
    let b = files[3].0.clone();
    std::fs::remove_dir_all(b.with_file_name("common")).unwrap();
    std::os::unix::fs::symlink("../common", b.with_file_name("common")).unwrap();
    e.index_again();
    assert_eq!(refusal(&mut e, &files[2].0, "mod com|mon"), format!("Cannot rename the module: line 1 of {} leads to its file, too", b.display()));
}
