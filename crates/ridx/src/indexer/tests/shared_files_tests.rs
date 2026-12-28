/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that several crates compile: `tests/common/mod.rs` of the test programs, and what a `#[path]` or a link leads to. Each crate has the items as its own,
//! and in the text they are one.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::new_item_tests::with_name;
use super::uses_left_out_tests::{assert_renamed, places, project_with};
use crate::lsp::protocol::uri_to_path;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n");

const COMMON: &str = "pub mod deep;
pub struct «Helper» {
    pub «size»: u32,
}
impl «Helper» {
    pub const «STEP»: u32 = 2;
    pub fn «grow»(&mut self) {
        self.«size» += «helper»() + «Helper»::«STEP»;
    }
}
pub trait «Shown» {
    type «Out»;
    fn «shown»(&self) -> Self::«Out»;
}
impl «Shown» for «Helper» {
    type «Out» = u32;
    fn «shown»(&self) -> u32 {
        self.«size»
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum «Kind» {
    «Small»,
    «Large»(u32),
}
pub struct «Pair»(pub u32);
pub const «LIMIT»: u32 = 3;
pub fn «helper»() -> u32 {
    crate::«made»(«LIMIT»)
}
macro_rules! twice {
    ($of:expr) => {
        $of + $of
    };
}
pub(crate) use twice;
";
const DEEP: &str = "use super::«helper»;\npub fn «below»() -> u32 {\n    «helper»() + super::«LIMIT»\n}\n";
/// Each program has a function `made` of its own, and the shared file calls it.
const A: &str = "mod common;
use common::{«helper», «Helper», «Shown»};
fn «made»(of: u32) -> u32 {
    of
}
#[test]
fn in_a() {
    let mut one = «Helper» { «size»: common::«LIMIT» };
    one.«grow»();
    let _ = one.«shown»() + «helper»() + common::twice!(1) + common::deep::«below»() + «Helper»::«STEP»;
    let _ = matches!(common::«Kind»::«Large»(1), common::«Kind»::«Small»);
    let _ = common::«Pair»(1).0 + «made»(1);
}
";
const B: &str = "mod common;
use common::«Shown»;
fn «made»(of: u32) -> u32 {
    of + 1
}
struct Own;
impl «Shown» for Own {
    type «Out» = bool;
    fn «shown»(&self) -> bool {
        true
    }
}
#[test]
fn in_b() {
    let mut two = common::«Helper» { «size»: 1 };
    two.«grow»();
    let _ = two.«size» + two.«shown»() + common::«helper»() + common::deep::«below»() + common::twice!(2);
    let _ = (Own.«shown»(), common::«Kind»::«Small» == common::«Kind»::«Large»(common::«Pair»(2).0), common::«Helper»::«STEP»);
}
";
const SHOW: &str = "#[path = \"../tests/common/mod.rs\"]
mod helpers;
fn «made»(of: u32) -> u32 {
    of * 2
}
fn main() {
    let of: helpers::«Helper» = helpers::«Helper» { «size»: helpers::«helper»() };
    println!(\"{}\", helpers::«Shown»::«shown»(&of));
}
";
const FILES: [(&str, &str); 6] =
    [("src/lib.rs", "pub fn app() {}\n"), ("tests/common/mod.rs", COMMON), ("tests/common/deep.rs", DEEP), ("tests/a.rs", A), ("tests/b.rs", B), ("examples/show.rs", SHOW)];
/// What each program calls by a name of the shared file. The references of a member of an implementation are its own.
const SHARED: [&str; 12] = ["Helper", "size", "STEP", "grow", "helper", "Shown", "Kind", "Small", "Large", "Pair", "LIMIT", "below"];

/// A place of an answer: the file, and where the range starts and ends.
type Found = (PathBuf, [u64; 4]);

fn found(answer: &Value, asked: &Path) -> Vec<Found> {
    let of = |one: &Value| {
        let file = one["uri"].as_str().map_or_else(|| asked.to_path_buf(), |uri| PathBuf::from(uri_to_path(uri)));
        let place = |end: &str, key: &str| one["range"][end][key].as_u64().unwrap();
        (file, [place("start", "line"), place("start", "character"), place("end", "line"), place("end", "character")])
    };
    let mut all: Vec<Found> = answer["result"].as_array().unwrap_or_else(|| panic!("{answer}")).iter().map(of).collect();
    all.sort_unstable();
    all
}

fn expected(files: &[(PathBuf, String)], name: &str) -> Vec<Found> {
    let of_file = |(file, code): &(PathBuf, String)| {
        let (text, len) = (with_name(code, "", ""), name.rsplit('.').next().unwrap().len());
        let place = |at: usize| [text[..at].matches('\n').count() as u64, text[..at].rsplit('\n').next().unwrap().len() as u64];
        places(code, name).into_iter().map(|at| (file.clone(), [place(at), place(at + len)].concat().try_into().unwrap())).collect::<Vec<Found>>()
    };
    let mut all: Vec<Found> = files.iter().flat_map(of_file).collect();
    all.sort_unstable();
    all
}

/// Each of `names` has its references and highlights at all of its places in `files`, asked at each one.
fn assert_found(e: &mut Edited, files: &[(PathBuf, String)], names: &[&str]) {
    for name in names {
        let all = expected(files, name);
        for (file, code) in files {
            let there: Vec<Found> = all.iter().filter(|(of, _)| of == file).cloned().collect();
            for at in places(code, name) {
                let answer = e.ask_at("textDocument/references", file, at, json!({ "context": { "includeDeclaration": true } }));
                assert_eq!(found(&answer, file), all, "{name} at {at} of {file:?}");
                let answer = e.ask_at("textDocument/documentHighlight", file, at, json!({}));
                assert_eq!(found(&answer, file), there, "{name} at {at} of {file:?}");
            }
        }
    }
}

#[test]
fn an_item_of_a_shared_file_is_one_in_all_programs() {
    let _lock = lock_indexer_test();
    let Some((mut e, mut files)) = project_with("ridx_shared_file", &[MANIFEST], &FILES) else { return };
    let members = ["shown", "Out", "made"];
    assert_found(&mut e, &files, &SHARED);
    assert_renamed(&mut e, &files, SHARED.into_iter().chain(members));

    // Texts that are not saved: a program, the shared file, and another program that uses what is new there.
    let more = "fn more(of: &mut common::«Helper») -> u32 {\n    of.«grow»();\n    of.«size» + common::«helper»() + «made»(common::«LIMIT»)\n}\n";
    let edited = [
        (4, format!("// A new line.\n{B}{more}")),
        (1, format!("// Another one.\n{COMMON}pub fn «fresh»(of: &«Helper») -> u32 {{\n    of.«size»\n}}\n")),
        (3, A.replace("«made»(1);", "«made»(1) + common::«fresh»(&one);")),
    ];
    for (at, code) in edited {
        files[at].1 = code;
        let (file, code) = files[at].clone();
        e.edit(&file, &with_name(&code, "", ""));
        assert_found(&mut e, &files, &SHARED);
        assert_renamed(&mut e, &files, SHARED.into_iter().chain(members));
    }
    assert_found(&mut e, &files, &["fresh"]);
    assert_renamed(&mut e, &files, ["fresh"].into_iter());
}

/// The answer to a rename that moves files: the texts after its edits, and the files and folders before and after.
fn renamed_and_moved(e: &mut Edited, file: &Path, mark: &str, new_name: &str) -> (BTreeMap<PathBuf, String>, Vec<(PathBuf, PathBuf)>) {
    let answer = e.ask("textDocument/rename", file, mark, json!({ "newName": new_name }));
    let all = answer["result"]["documentChanges"].as_array().unwrap_or_else(|| panic!("{mark}: {answer}"));
    let edits: serde_json::Map<String, Value> = all.iter().filter_map(|change| Some((change["textDocument"]["uri"].as_str()?.to_string(), change["edits"].clone()))).collect();
    let path = |uri: &Value| PathBuf::from(uri_to_path(uri.as_str().unwrap()));
    let moves = all.iter().filter(|change| change["kind"] == "rename").map(|change| (path(&change["oldUri"]), path(&change["newUri"]))).collect();
    (e.after(&json!({ "result": { "changes": edits } })).unwrap(), moves)
}

#[test]
fn a_module_is_renamed_in_all_programs_that_have_its_file() {
    let _lock = lock_indexer_test();
    let common = "pub mod deep;\npub fn helper() -> u32 {\n    1\n}\nmacro_rules! again {\n    () => {\n        $crate::common::helper()\n    };\n}\npub(crate) use again;\n";
    let program = "mod common;\nuse common::deep;\n#[test]\nfn it() {\n    let _ = common::again!() + common::helper() + deep::below();\n}\n";
    let show = "#[path = \"../tests/common/mod.rs\"]\nmod common;\n#[path = r\"../tests/common/deep.rs\"]\nmod below;\nfn main() {\n    println!(\"{}\", common::helper() + below::below());\n}\n";
    let files = [
        ("src/lib.rs", "pub fn app() {}\n"),
        ("tests/common/mod.rs", common),
        ("tests/common/deep.rs", "pub fn below() -> u32 {\n    2\n}\n"),
        ("tests/a.rs", program),
        ("tests/b.rs", program),
        ("examples/show.rs", show),
    ];
    let Some((mut e, files)) = project_with("ridx_shared_module", &[MANIFEST], &files) else { return };
    let path = |file: &str| files.iter().find(|(path, _)| path.ends_with(file)).unwrap().0.clone();
    let moves = vec![(path("tests/common/mod.rs").parent().unwrap().to_path_buf(), path("tests/a.rs").with_file_name("shared"))];
    // The example says by a `#[path]` where the file is, and calls the module as it likes.
    let renamed = |file: &str, text: &str| match file {
        "examples/show.rs" => text.replace("tests/common", "tests/shared").replace("r\"", "\""),
        _ => text.replace("common", "shared"),
    };
    for (file, mark) in [("tests/a.rs", "mod com|mon;"), ("tests/b.rs", "use com|mon::deep"), ("tests/b.rs", "com|mon::helper")] {
        let (texts, moved) = renamed_and_moved(&mut e, &path(file), mark, "shared");
        assert_eq!(moved, moves, "{file} {mark}");
        for (file, text) in &files {
            let own = ["tests/common/mod.rs", "tests/a.rs", "tests/b.rs", "examples/show.rs"].into_iter().find(|own| file.ends_with(own));
            assert_eq!(texts[file], own.map_or(text.clone(), |own| renamed(own, text)), "{mark}: {file:?}");
        }
    }
    // The line of one is not saved.
    let edited = program.replace("mod common;", "// Moved down.\nmod common;");
    e.edit(&path("tests/b.rs"), &edited);
    let (texts, moved) = renamed_and_moved(&mut e, &path("tests/a.rs"), "mod com|mon;", "shared");
    assert_eq!((&texts[&path("tests/b.rs")], moved), (&edited.replace("common", "shared"), moves));
}

#[test]
fn a_name_of_a_shared_file_that_leads_elsewhere_in_another_program() {
    let _lock = lock_indexer_test();
    let files = [
        ("src/lib.rs", "pub fn app() {}\n"),
        ("tests/common/mod.rs", "pub fn run() -> u32 {\n    crate::made(1, 2)\n}\n"),
        ("tests/a.rs", "mod common;\nfn made(one: u32, _: u32) -> u32 {\n    one\n}\n#[test]\nfn it() {\n    common::run();\n}\n"),
        ("tests/b.rs", "mod common;\nuse std::cmp::max as made;\n#[test]\nfn it() {\n    common::run();\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_shared_elsewhere", &[MANIFEST], &files) else { return };
    let (common, a) = (&files[1].0, &files[2].0);
    let expected = format!("Cannot rename 'made': another crate compiles {} too, and there the name in line 2 stands for core::cmp::max", common.display());
    for (file, mark) in [(a, "fn ma|de"), (common, "crate::ma|de")] {
        for method in ["rename", "prepareRename"] {
            let answer = e.ask(&format!("textDocument/{method}"), file, mark, json!({ "newName": "other" }));
            assert_eq!(answer["error"]["message"], expected, "{method} at {mark}: {answer}");
        }
    }
    // Asked at the name that the `use` gives.
    let answer = e.ask("textDocument/rename", &files[3].0, "as ma|de", json!({ "newName": "other" }));
    assert_eq!(answer["error"]["message"], expected.replace("core::cmp::max", "a::made"), "{answer}");
}

const TWO_PACKAGES: (&str, &str) =
    ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"first\", \"second\"]\nresolver = \"2\"\n");

fn package(name: &str, features: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\n{features}\n")
}

/// `src/shared.rs` of the first package is a file of the second one as well. One of them has the feature on.
#[test]
fn a_file_of_two_packages_has_what_either_compiles() {
    let _lock = lock_indexer_test();
    let shared = "pub struct «Part» {
    pub «size»: u32,
}
impl «Part» {
    #[cfg(feature = \"more\")]
    pub fn «grown»(&self) -> u32 {
        self.«size» + 1
    }
    #[cfg(not(feature = \"more\"))]
    pub fn «grown»(&self) -> u32 {
        self.«size» + 2
    }
    pub fn «twice»(&self) -> u32 {
        self.«grown»() * 2
    }
}
";
    let user = |line: &str| format!("{line}\npub fn uses() -> u32 {{\n    let of = shared::«Part» {{ «size»: 1 }};\n    of.«grown»() + of.«twice»() + of.«size»\n}}\n");
    let (first, second) = (user("mod shared;"), user("#[path = \"../../first/src/shared.rs\"]\nmod shared;"));
    let (first, second): (&'static str, &'static str) = (first.leak(), second.leak());
    let manifests = [TWO_PACKAGES, ("first/Cargo.toml", &package("first", "more = []")), ("second/Cargo.toml", &package("second", "default = [\"more\"]\nmore = []"))];
    let files = [("src/lib.rs", ""), ("first/src/lib.rs", first), ("first/src/shared.rs", shared), ("second/src/lib.rs", second)];
    let Some((mut e, files)) = project_with("ridx_shared_packages", &manifests, &files) else { return };
    assert_found(&mut e, &files, &["Part", "size", "twice"]);
    assert_renamed(&mut e, &files, ["Part", "size", "twice", "grown"].into_iter());
    // What only the other package compiles has its uses there.
    let shared = files[2].0.clone();
    let uses = e.ask("textDocument/references", &shared, "\"more\")]\n    pub fn gr|own", json!({ "context": { "includeDeclaration": true } }));
    assert_eq!(e.lines(&uses["result"], &shared, "grown"), ["lib:5", "shared:6", "shared:14"]);
}

/// The library and the program `app`: what has one path in both is not one item.
#[test]
fn a_library_and_a_program_of_one_name_are_two_crates() {
    let _lock = lock_indexer_test();
    let lib = "pub struct «lib.Conf» {\n    pub «lib.size»: u32,\n}\npub trait «lib.Shown» {\n    type «lib.Out»;\n    fn «lib.out»(&self) -> Self::«lib.Out»;\n}\nimpl «lib.Shown» for «lib.Conf» {\n    type «lib.Out» = u32;\n    fn «lib.out»(&self) -> u32 {\n        «lib.run»(self.«lib.size»)\n    }\n}\npub fn «lib.run»(of: u32) -> u32 {\n    of\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it() {\n        super::«lib.run»(1);\n    }\n}\n";
    let main = "struct «main.Conf» {\n    «main.size»: u32,\n}\ntrait «main.Shown» {\n    type «main.Out»;\n    fn «main.out»(&self) -> Self::«main.Out»;\n}\nimpl «main.Shown» for «main.Conf» {\n    type «main.Out» = u8;\n    fn «main.out»(&self) -> u8 {\n        «main.run»(self.«main.size»)\n    }\n}\nfn «main.run»(of: u32) -> u8 {\n    of as u8\n}\nfn main() {\n    let own = «main.Conf» { «main.size»: app::«lib.run»(1) };\n    let other = app::«lib.Conf» { «lib.size»: 1 };\n    let _: (<«main.Conf» as «main.Shown»>::«main.Out», u32) = (own.«main.out»(), app::«lib.Shown»::«lib.out»(&other));\n    println!(\"{}\", own.«main.size» + app::«lib.run»(2));\n}\n";
    let Some((mut e, files)) = project_with("ridx_one_name", &[MANIFEST], &[("src/lib.rs", lib), ("src/main.rs", main)]) else { return };
    assert_found(&mut e, &files, &["lib.Conf", "main.Conf", "lib.size", "main.size", "lib.run", "main.run", "lib.Shown", "main.Shown"]);
    let all = ["Conf", "size", "run", "Shown", "out", "Out"].into_iter().flat_map(|name| [format!("lib.{name}"), format!("main.{name}")]).collect::<Vec<_>>();
    assert_renamed(&mut e, &files, all.iter().map(String::as_str));
}

#[test]
fn what_the_tests_of_a_crate_have_in_place_of_an_item_has_its_own_uses() {
    let _lock = lock_indexer_test();
    let lib = "#[cfg(test)]\npub fn now() -> u32 {\n    1\n}\n#[cfg(not(test))]\npub fn now() -> u32 {\n    2\n}\npub fn later() -> u32 {\n    now() + 1\n}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn it() {\n        super::now();\n    }\n}\n";
    let Some((mut e, files)) = project_with("ridx_in_tests", &[MANIFEST], &[("src/lib.rs", lib), ("src/bin/more.rs", "fn main() {\n    app::now();\n}\n")]) else { return };
    let lib = files[0].0.clone();
    for (mark, expected) in [("not(test))]\npub fn n|ow", ["lib:6", "lib:10", "more:2"]), ("cfg(test)]\npub fn n|ow", ["lib:2", "lib:10", "lib:16"])] {
        let uses = e.ask("textDocument/references", &lib, mark, json!({ "context": { "includeDeclaration": true } }));
        assert_eq!(e.lines(&uses["result"], &lib, "now"), expected, "{mark}");
    }
}

/// A macro of the standard library declares `load` of all atomic types at one place.
#[test]
fn what_a_library_declares_at_one_place_is_not_one() {
    let _lock = lock_indexer_test();
    let lib = "use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};\npub fn one(of: &AtomicU32) -> u32 {\n    of.load(Relaxed)\n}\npub fn two(of: &AtomicUsize) -> usize {\n    of.load(Relaxed)\n}\n#[cfg(elsewhere)]\npub fn both(one: &AtomicU32, two: &AtomicUsize) -> usize {\n    one.load(Relaxed);\n    two.load(Relaxed)\n}\n";
    let Some((mut e, files)) = project_with("ridx_one_place", &[MANIFEST], &[("src/lib.rs", lib), ("src/main.rs", "fn main() {}\n")]) else { return };
    let lib = files[0].0.clone();
    for (mark, expected) in [("-> u32 {\n    of.lo|ad", ["lib:3", "lib:10"]), ("-> usize {\n    of.lo|ad", ["lib:6", "lib:11"])] {
        let uses = e.ask("textDocument/references", &lib, mark, json!({ "context": { "includeDeclaration": false } }));
        assert_eq!(e.lines(&uses["result"], &lib, "load"), expected, "{mark}");
    }
}

/// The second package has the file of the first one by a link.
#[cfg(unix)]
#[test]
fn a_file_behind_a_link_is_one() {
    let _lock = lock_indexer_test();
    let shared = "pub struct «Part» {\n    pub «size»: u32,\n}\npub fn «made»() -> «Part» {\n    «Part» { «size»: 1 }\n}\n";
    let user = "mod shared;\npub fn uses() -> u32 {\n    shared::«made»().«size»\n}\n";
    let manifests = [TWO_PACKAGES, ("first/Cargo.toml", &package("first", "")), ("second/Cargo.toml", &package("second", ""))];
    let files = [("src/lib.rs", ""), ("first/src/lib.rs", user), ("first/src/shared.rs", shared), ("second/src/lib.rs", user), ("second/src/shared.rs", shared)];
    let Some((mut e, mut files)) = project_with("ridx_shared_link", &manifests, &files) else { return };
    let link = files.pop().unwrap().0;
    std::fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("../../first/src/shared.rs", &link).unwrap();
    e.index_again();
    e.texts.insert(link.clone(), with_name(&files[2].1, "", ""));
    // Each place is there once, by either name of the file.
    let real = |found: Vec<Found>| {
        let mut all: Vec<Found> = found.into_iter().map(|(file, place)| (file.canonicalize().unwrap(), place)).collect();
        all.sort_unstable();
        all
    };
    let by_link = (link, files[2].1.clone());
    for name in ["Part", "size", "made"] {
        let all = real(expected(&files, name));
        for (file, code) in files.iter().chain([&by_link]) {
            for at in places(code, name) {
                let answer = e.ask_at("textDocument/references", file, at, json!({ "context": { "includeDeclaration": true } }));
                assert_eq!(real(found(&answer, file)), all, "{name} at {at} of {file:?}");
                let answer = e.ask_at("textDocument/rename", file, at, json!({ "newName": "changed" }));
                let changes = answer["result"]["changes"].as_object().unwrap_or_else(|| panic!("{name} at {at} of {file:?}: {answer}"));
                let edits = changes.iter().flat_map(|(uri, edits)| edits.as_array().unwrap().iter().map(move |edit| json!({ "uri": uri, "range": edit["range"] })));
                assert_eq!(real(found(&json!({ "result": edits.collect::<Vec<_>>() }), file)), all, "{name} at {at} of {file:?}");
                let answer = e.ask_at("textDocument/documentHighlight", file, at, json!({}));
                assert_eq!(found(&answer, file).len(), places(code, name).len(), "{name} at {at} of {file:?}");
            }
        }
    }
}
