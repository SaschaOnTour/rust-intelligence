/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Uses of an item in code that a `#[cfg(…)]` leaves out, for another platform say. References find them and a rename changes them with the rest,
//! so that the code still compiles there (issue #190). `elsewhere` is a flag that no build here has.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::new_item_tests::with_name;
use crate::lsp::protocol::uri_to_path;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const MANIFEST: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nnet = []\n\n[lib]\ntest = false\n";
const LIB: &str = "macro_rules! cfg_net {
    ($($item:item)*) => { $(#[cfg(feature = \"net\")] $item)* }
}
macro_rules! all_of {
    ($($item:item)*) => { $($item)* }
}
mod sys;
cfg_net! {
    mod net;
}
pub struct «Config» {
    pub «size»: u8,
}
pub trait Runs {
    fn «run»(&self) -> u8;
    #[cfg(elsewhere)]
    fn «stop»(&self) {}
}
impl «Config» {
    pub fn «grow»(&self) -> u8 {
        sys::«here.Handle»::new(self).«run»() + «limit»()
    }
}
pub fn «limit»() -> u8 {
    1
}
all_of! {
    pub fn «made»() -> u8 {
        2
    }
}
#[cfg(elsewhere)]
pub fn far<Config>(config: Config, own: &crate::«Config») -> Config {
    let limit = own.«size» + «made»();
    assert!(limit > 0);
    config
}
pub fn parts() -> u8 {
    #[cfg(elsewhere)]
    let taken = «Config» { «size»: «limit»() };
    #[cfg(not(elsewhere))]
    let taken = «Config» { «size»: 1 };
    taken.«size»
}
pub fn out(#[cfg(elsewhere)] own: u8) -> u8 {
    #![cfg(elsewhere)]
    own + «limit»()
}
#[cfg(test)]
mod tests {
    use super::{«limit», «Config»};

    #[test]
    fn one() {
        let config = «Config» { «size»: «limit»() };
        assert_eq!(config.«grow»(), 3);
    }
}
";
const SYS: &str = "#[cfg(elsewhere)]
mod there;
#[cfg(elsewhere)]
pub use there::«there.Handle»;
#[cfg(not(elsewhere))]
mod here;
#[cfg(not(elsewhere))]
pub use here::«here.Handle»;
";
const HERE: &str = "use crate::{«limit», «made», «Config», Runs};
pub struct «here.Handle»(u8);
impl «here.Handle» {
    pub fn new(config: &«Config») -> «here.Handle» {
        «here.Handle»(config.«size» + «made»())
    }
}
impl Runs for «here.Handle» {
    fn «run»(&self) -> u8 {
        self.0 + «limit»()
    }
}
";
const THERE: &str = "use crate::{«limit», «made», «Config», Runs};
pub struct «there.Handle» {
    raw: u8,
}
impl «there.Handle» {
    pub fn new(config: &«Config») -> «there.Handle» {
        «there.Handle» { raw: config.«size» + «helper»() + «made»() }
    }
}
impl Runs for «there.Handle» {
    fn «run»(&self) -> u8 {
        self.raw + «limit»() + «helper»()
    }
    fn «stop»(&self) {}
}
fn «helper»() -> u8 {
    «limit»()
}
pub fn unknown(of: other::Thing, grow: std::os::nowhere::grow::Of) {
    of.grow();
    grow::made(grow);
    use other::limit;
    limit();
}
";
const NET: &str = "use crate::«Config»;
pub fn sent(config: &«Config») -> u8 {
    config.«grow»() + crate :: «limit»()
}
";
const FILES: [(&str, &str); 5] = [("src/lib.rs", LIB), ("src/sys/mod.rs", SYS), ("src/sys/here.rs", HERE), ("src/sys/there.rs", THERE), ("src/net.rs", NET)];
const NAMES: [&str; 10] = ["Config", "size", "run", "stop", "grow", "limit", "made", "helper", "here.Handle", "there.Handle"];

/// A crate with `files`, whose texts have «marks» around the names that a test looks at, and where the files are.
pub(super) fn project(name: &str, files: &[(&str, &'static str)]) -> Option<(Edited, Vec<(PathBuf, String)>)> {
    project_with(name, &[("Cargo.toml", MANIFEST)], files)
}

/// `file` in the folder `root`, as this system writes a path.
pub(super) fn below(root: &Path, file: &str) -> PathBuf {
    file.split('/').fold(root.to_path_buf(), |folder, part| folder.join(part))
}

pub(super) fn project_with(name: &str, manifests: &[(&str, &str)], files: &[(&str, &'static str)]) -> Option<(Edited, Vec<(PathBuf, String)>)> {
    let plain: Vec<(&str, String)> = files.iter().map(|(file, code)| (*file, with_name(code, "", ""))).collect();
    let written: Vec<(&str, &str)> = manifests.iter().copied().chain(plain.iter().map(|(file, text)| (*file, text.as_str()))).collect();
    let e = Edited::of_files(name, &written)?;
    let root = e.lib.ancestors().nth(2).unwrap().to_path_buf();
    Some((e, files.iter().map(|(file, code)| (below(&root, file), code.to_string())).collect()))
}

/// The bytes of the places that `code` has the name `name` at.
pub(super) fn places(code: &str, name: &str) -> Vec<usize> {
    code.match_indices(&format!("«{name}»")).map(|(at, _)| with_name(&code[..at], "", "").len()).collect()
}

/// Renames each of `names` at all of its places in `files`: each time that changes all of them, and nothing else.
pub(super) fn assert_renamed<'n>(e: &mut Edited, files: &[(PathBuf, String)], names: impl Iterator<Item = &'n str>) {
    assert_renamed_in(e, files, |_| true, names);
}

/// The same at those in the files that `is_asked` holds for.
pub(super) fn assert_renamed_in<'n>(e: &mut Edited, files: &[(PathBuf, String)], is_asked: impl Fn(&Path) -> bool, names: impl Iterator<Item = &'n str>) {
    for name in names {
        let own = name.rsplit('.').next().unwrap();
        for (file, code) in files.iter().filter(|(file, _)| is_asked(file)) {
            for at in places(code, name) {
                let answer = e.ask_at("textDocument/rename", file, at, json!({ "newName": "Changed" }));
                let renamed = e.after(&answer).unwrap_or_else(|| panic!("{name} at {at} of {file:?}: {answer}"));
                for (file, code) in files {
                    let now = renamed.get(file).cloned().unwrap_or_else(|| with_name(code, "", ""));
                    assert_eq!(now, with_name(code, name, "Changed"), "{name} at {at}: {file:?}");
                }
                let prepared = e.ask_at("textDocument/prepareRename", file, at, json!({}));
                assert_eq!(prepared["result"]["placeholder"], own, "{name} at {at} of {file:?}: {prepared}");
            }
        }
    }
}

#[test]
fn a_rename_changes_the_code_for_another_platform() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project("ridx_left_out_rename", &FILES) else { return };
    // The code beside the two `use`s has one name for both items.
    let files: Vec<(PathBuf, String)> = files.into_iter().map(|(file, code)| (file, code.replace("«here.Handle»", "«Handle»").replace("«there.Handle»", "«Handle»"))).collect();
    assert_renamed(&mut e, &files, NAMES.into_iter().filter(|name| !name.contains('.')).chain(["Handle"]));
    // What cannot be told stays, and the client shows where.
    let lib = &files[0].0;
    e.server.shown.clear();
    e.ask("textDocument/rename", lib, "pub fn gr|ow", json!({ "newName": "Changed" }));
    let expected = "Some places were not renamed. A `cfg` leaves that code out here, and `grow` may be the same there: src/sys/there.rs:20.";
    assert_eq!(e.server.shown, [expected]);
}

#[test]
fn references_and_highlights_in_the_code_for_another_platform() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project("ridx_left_out_references", &FILES) else { return };
    let sorted = |mut all: Vec<(PathBuf, [u64; 4])>| {
        all.sort_unstable();
        all
    };
    let expected = |(file, code): &(PathBuf, String), name: &str| {
        let (text, len) = (with_name(code, "", ""), name.rsplit('.').next().unwrap().len());
        let place = |at: usize| (text[..at].matches('\n').count() as u64, text[..at].rsplit('\n').next().unwrap().len() as u64);
        let ranges = places(code, name).into_iter().map(|at| (place(at), place(at + len)));
        ranges.map(|((line, from), (last, to))| (file.clone(), [line, from, last, to])).collect::<Vec<_>>()
    };
    let found = |answer: &Value, asked: &Path| {
        let of = |one: &Value| {
            let file = one["uri"].as_str().map_or_else(|| asked.to_path_buf(), |uri| PathBuf::from(uri_to_path(uri)));
            let place = |end: &str, key: &str| one["range"][end][key].as_u64().unwrap();
            (file, [place("start", "line"), place("start", "character"), place("end", "line"), place("end", "character")])
        };
        sorted(answer["result"].as_array().unwrap_or_else(|| panic!("{answer}")).iter().map(of).collect())
    };
    // The references of a method are those of the implementation that is asked about.
    for name in NAMES.into_iter().filter(|name| !["run", "stop"].contains(name)) {
        let mut all: Vec<_> = files.iter().flat_map(|file| expected(file, name)).collect();
        if name == "there.Handle" {
            // Code that is compiled here names it on the other platform.
            all.extend(expected(&files[0], "here.Handle"));
        }
        let all = sorted(all);
        for (file, code) in &files {
            for at in places(code, name) {
                let answer = e.ask_at("textDocument/references", file, at, json!({ "context": { "includeDeclaration": true } }));
                assert_eq!(found(&answer, file), all, "{name} at {at} of {file:?}");
            }
        }
        let (there, code) = &files[3];
        for at in places(code, name) {
            let answer = e.ask_at("textDocument/documentHighlight", there, at, json!({}));
            assert_eq!(found(&answer, there), sorted(expected(&files[3], name)), "{name} at {at}");
        }
    }
}

/// Code behind a feature uses what is behind those that Cargo turns on with it, and `clone` of a type whose file has other imports then.
const WITH_FEATURES: [(&str, &str); 4] = [
    (
        "src/lib.rs",
        "pub mod shapes;
#[cfg(feature = \"clipboard\")]
mod board;
#[cfg(feature = \"image\")]
pub fn paste(from: &shapes::Shape) -> shapes::Side {
    let board = board::Board::new(from);
    board.shape.«side».«clone»()
}
",
    ),
    (
        "src/shapes.rs",
        "#[cfg(feature = \"clipboard\")]
use crate::board::*;
#[derive(Clone)]
pub struct Shape {
    pub «side»: Side,
}
#[derive(Clone)]
pub struct Side(pub u8);
pub fn copy(of: &Shape) -> Side {
    of.«side».«clone»()
}
",
    ),
    (
        "src/board.rs",
        "use crate::shapes::Shape;
pub struct Board<'a> {
    pub shape: &'a Shape,
}
impl<'a> Board<'a> {
    pub fn new(shape: &'a Shape) -> Self {
        Self { shape }
    }
}
#[cfg(not(feature = \"image\"))]
pub fn alone(board: &Board<'_>) -> u8 {
    board.shape.«side».0
}
",
    ),
    // The index has this one with the feature on, and the library without it.
    ("examples/demo.rs", "fn main() {\n    let of = app::shapes::Shape { «side»: app::shapes::Side(1) };\n    app::paste(&of);\n}\n"),
];

#[test]
fn code_behind_a_feature_has_the_features_that_it_turns_on() {
    let _lock = lock_indexer_test();
    let manifest = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\nimage = [\"clipboard\"]\nclipboard = []\n\
                    [[example]]\nname = \"demo\"\nrequired-features = [\"image\"]\n";
    let Some((mut e, files)) = project_with("ridx_left_out_features", &[("Cargo.toml", manifest)], &WITH_FEATURES) else { return };
    assert_renamed(&mut e, &files, ["side"].into_iter());
    // An item of the standard library is used in the same places.
    let (shapes, code) = &files[1];
    let answer = e.ask_at("textDocument/references", shapes, places(code, "clone")[0], json!({ "context": { "includeDeclaration": false } }));
    assert_eq!(e.lines(&answer["result"], shapes, "clone"), ["lib:7", "shapes:10"], "{answer}");
}

#[test]
fn a_module_that_an_example_alone_turns_on() {
    let _lock = lock_indexer_test();
    let app = "[workspace]\nmembers = [\"shapes\"]\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\nmore = [\"shapes/more\"]\n[dependencies]\nshapes = { path = \"shapes\" }\n\
               [[example]]\nname = \"demo\"\nrequired-features = [\"more\"]\n";
    let shapes = "[package]\nname = \"shapes\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\nmore = []\n";
    let files = [
        ("src/lib.rs", "pub fn app() -> u8 {\n    shapes::«limit»()\n}\n"),
        ("shapes/src/lib.rs", "#[cfg(feature = \"more\")]\npub mod more;\nmod empty;\npub fn «limit»() -> u8 {\n    1\n}\n"),
        // The index of the example has the hash of this one.
        ("shapes/src/more/mod.rs", "mod inner;\npub fn run() -> u8 {\n    crate::«limit»() + inner::«deep»()\n}\n"),
        ("shapes/src/more/inner.rs", "pub fn «deep»() -> u8 {\n    crate::«limit»() + crate::empty::far::«farther»()\n}\n"),
        // The index has this one, and nothing in it.
        ("shapes/src/empty.rs", "#[cfg(feature = \"more\")]\npub mod far;\n"),
        ("shapes/src/empty/far.rs", "pub fn «farther»() -> u8 {\n    crate::«limit»()\n}\n"),
        ("examples/demo.rs", "fn main() {\n    shapes::more::run();\n    shapes::«limit»();\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_left_out_example", &[("Cargo.toml", app), ("shapes/Cargo.toml", shapes)], &files) else { return };
    // Twice: what is asked first does not change what is known afterwards.
    for _ in 0..2 {
        assert_renamed(&mut e, &files, ["deep", "limit"].into_iter());
        let (far, code) = &files[5];
        let answer = e.ask_at("textDocument/references", far, places(code, "farther")[0], json!({ "context": { "includeDeclaration": true } }));
        assert_eq!(e.lines(&answer["result"], far, "farther"), ["far:1", "inner:2"], "{answer}");
    }
}
