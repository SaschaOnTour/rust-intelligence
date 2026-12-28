/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files of several programs while they are edited: names in text that nobody saved, lines that lead to other files, programs that the index does not have, and
//! programs that do not build.

use super::edited_questions_tests::Edited;
use super::failed_build_tests::{index_opts, write};
use super::lock_indexer_test;
use super::lsp_server::Server;
use super::new_item_tests::with_name;
use super::uses_left_out_tests::{assert_renamed, assert_renamed_in, project_with};
use crate::indexer::driver::find_driver_binary;
use crate::indexer::orchestrate::try_run_indexing;
use crate::lsp::protocol::{path_to_uri, uri_to_path};
use serde_json::json;
use std::path::{Path, PathBuf};

const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n");
const COMMON: &str = "pub struct «Helper» {\n    pub «wide»: u32,\n}\npub fn «helper»() -> «Helper» {\n    «Helper» { «wide»: crate::«setup»() }\n}\n";
/// Each program has all of this for itself.
const OWN: &str = "mod common;
pub struct «Conf» {
    pub «size»: u32,
}
impl «Conf» {
    pub fn «run»(&self) -> u32 {
        self.«size»
    }
}
pub fn «make»() -> «Conf» {
    «Conf» { «size»: «setup»() }
}
fn «setup»() -> u32 {
    1
}
fn «later»() {}
#[test]
fn it() {
    «later»();
    assert!(common::«helper»().«wide» + «make»().«run»() > 0);
}
";
const FILES: [(&str, &str); 4] = [("src/lib.rs", ""), ("tests/common/mod.rs", COMMON), ("tests/a.rs", OWN), ("tests/b.rs", OWN)];

impl Edited {
    /// Indexes what is on disk, for a new server without open files.
    pub(super) fn index_again(&mut self) {
        let _ = self.server.send(json!({ "method": "shutdown" }));
        let root = PathBuf::from(uri_to_path(&path_to_uri(self.dir.0.canonicalize().unwrap().to_str().unwrap()))).join("ws");
        try_run_indexing(index_opts(&root, &self.dir.0.join("cas"), &find_driver_binary().unwrap())).expect("index");
        self.server = Server::start(&root);
    }
}

/// Gives the open file `number` the text `code`.
fn edit(e: &mut Edited, files: &mut [(PathBuf, String)], number: usize, code: String) {
    e.edit(&files[number].0, &with_name(&code, "", ""));
    files[number].1 = code;
}

#[test]
fn names_that_are_new_in_a_shared_file_and_in_its_programs() {
    let _lock = lock_indexer_test();
    let Some((mut e, mut files)) = project_with("ridx_shared_new_text", &[MANIFEST], &FILES) else { return };
    let more = "use crate::«Conf»;\npub fn more() -> u32 {\n    crate::«later»();\n    crate::«make»().«run»() + «Conf» { «size»: 2 }.«size»\n}\n";
    edit(&mut e, &mut files, 1, format!("{COMMON}{more}"));
    let names = ["later", "make", "run", "Conf", "size"];
    assert_renamed(&mut e, &files, names.into_iter());
    // A literal in one program has the field of the struct that all have.
    edit(&mut e, &mut files, 3, format!("// Moved down.\n{OWN}#[test]\nfn literal() {{\n    let _ = common::«Helper» {{ «wide»: 5 }};\n}}\n"));
    assert_renamed(&mut e, &files, names.into_iter().chain(["Helper", "wide", "helper", "setup"]));
}

#[test]
fn a_line_that_leads_to_another_file_since() {
    let _lock = lock_indexer_test();
    let program = "mod common;\n#[test]\nfn it() {\n    common::«helper»();\n}\n";
    let common = "pub fn «helper»() -> u32 {\n    1\n}\n";
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", program), ("tests/b.rs", program), ("tests/mine/own.rs", common)];
    let Some((mut e, mut files)) = project_with("ridx_shared_led_away", &[MANIFEST], &files) else { return };
    assert_renamed_in(&mut e, &files[..4], |_| true, ["helper"].into_iter());
    let own = |code: &str| code.replace("«helper»", "«own.helper»");
    edit(&mut e, &mut files, 3, format!("#[path = \"mine/own.rs\"]\n{}", own(program)));
    files[4].1 = own(common);
    assert_renamed(&mut e, &files, ["helper", "own.helper"].into_iter());
    // The module is in the text itself.
    edit(&mut e, &mut files, 3, own(program).replace("mod common;", &format!("mod common {{\n{}}}", own(common))));
    files[4].1 = common.replace(['«', '»'], "");
    assert_renamed(&mut e, &files, ["helper", "own.helper"].into_iter());
}

/// `mod common { … }` with items of the same names in place of `mod common;`. The other program has the file as before.
#[test]
fn a_module_that_gets_its_items_in_the_text() {
    let _lock = lock_indexer_test();
    let common = "pub struct «Conf» {\n    pub «size»: u32,\n}\nimpl «Conf» {\n    pub fn «run»(&self) -> u32 {\n        self.«size»\n    }\n}\npub fn «make»() -> «Conf» {\n    «Conf» { «size»: 1 }\n}\n";
    let program = "mod common;\nuse common::«Conf»;\nfn uses(of: &«Conf») -> u32 {\n    of.«run»() + of.«size»\n}\n#[test]\nfn it() {\n    let one = common::«make»();\n    assert!(uses(&one) + one.«size» > 0);\n}\n";
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", program), ("tests/b.rs", program)];
    let Some((mut e, mut files)) = project_with("ridx_shared_braces", &[MANIFEST], &files) else { return };
    let own = |code: &str| code.replace('«', "«own.");
    edit(&mut e, &mut files, 3, own(program).replace("mod common;", &format!("mod common {{\n{}}}", own(common))));
    assert_renamed(&mut e, &files, ["Conf", "size", "run", "make", "own.Conf", "own.size", "own.run", "own.make"].into_iter());
}

#[test]
fn a_program_that_takes_the_file_in_since() {
    let _lock = lock_indexer_test();
    let files = [FILES[0], FILES[1], FILES[2], FILES[3], ("tests/c.rs", "#[test]\nfn it() {}\n")];
    let Some((mut e, mut files)) = project_with("ridx_shared_new_program", &[MANIFEST], &files) else { return };
    let (common, a) = (files[1].0.clone(), files[2].0.clone());
    edit(&mut e, &mut files, 4, "mod common;\n#[test]\nfn it() {\n    common::«helper»();\n}\n".to_string());
    assert_renamed(&mut e, &files, ["helper"].into_iter());
    // A new one has a `setup` of its own for the shared file.
    edit(&mut e, &mut files, 4, "#[test]\nfn it() {}\n".to_string());
    let new = a.with_file_name("d.rs");
    let text = "mod common;\nfn setup() -> u32 {\n    3\n}\n#[test]\nfn it() {\n    assert!(common::helper().wide > 0);\n}\nmod apart {\n    pub fn setup() {}\n}\n";
    std::fs::write(&new, text).unwrap();
    e.server.notify(json!({ "method": "workspace/didChangeWatchedFiles", "params": { "changes": [{ "uri": path_to_uri(new.to_str().unwrap()), "type": 1 }] } }));
    e.texts.insert(new.clone(), text.to_string());
    for (file, mark) in [(&common, "crate::set|up"), (&a, "fn set|up"), (&new, "fn set|up")] {
        let answer = e.ask("textDocument/rename", file, mark, json!({ "newName": "other" }));
        let expected = format!("Cannot rename `setup`: {} compiles {} too, and has no index that tells what the one in line 5 is there", new.display(), common.display());
        assert_eq!(answer["error"]["message"], expected, "{mark}: {answer}");
    }
    // The one in a module of its own is no `crate::setup`.
    assert_eq!(e.renamed(&new, "pub fn set|up", "other")[&new], text.replace("pub fn setup", "pub fn other"));
}

/// The first program does not build, and has the shared module under another name. A new function was added to the file, below all that it had.
#[test]
fn what_is_new_since_a_program_was_built_last() {
    let _lock = lock_indexer_test();
    let common = "pub trait «Shown» {\n    fn «shown»(&self) -> u32;\n}\npub struct «Helper»;\nimpl «Shown» for «Helper» {\n    fn «shown»(&self) -> u32 {\n        1\n    }\n}\n";
    let program = |module: &str, end: &str| {
        format!("#[path = \"common/mod.rs\"]\nmod {module};\nuse {module}::«Shown»;\n#[test]\nfn it() {{\n    assert!({module}::«Helper».«shown»() > 0);\n{end}}}\n")
    };
    let (first, second) = (program("one", ""), program("two", ""));
    let files = [("src/lib.rs", "".to_string()), ("tests/common/mod.rs", common.to_string()), ("tests/a.rs", first), ("tests/b.rs", second)];
    let files: Vec<(&str, &'static str)> = files.into_iter().map(|(file, text)| (file, &*text.leak())).collect();
    let Some((mut e, mut files)) = project_with("ridx_shared_added", &[MANIFEST], &files) else { return };
    files[1].1 = format!("{common}pub fn «fresh»() {{}}\n");
    files[2].1 = program("one", "    one::«fresh»(;\n");
    for (file, code) in &files[1..3] {
        let text = with_name(code, "", "");
        write(file.parent().unwrap(), file.file_name().unwrap().to_str().unwrap(), &text);
        e.texts.insert(file.clone(), text);
    }
    e.index_again();
    let common = files[1].0.clone();
    for (mark, line) in [("trait Sho|wn", 5), ("fn sho|wn(&self) -> u32;", 6)] {
        let answer = e.ask("textDocument/implementation", &common, mark, json!({}));
        let lines: Vec<u64> = answer["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|one| one["range"]["start"]["line"].as_u64().or(one["targetSelectionRange"]["start"]["line"].as_u64()).unwrap() + 1)
            .collect();
        assert_eq!(lines, [line], "{mark}: {answer}");
    }
    assert_renamed_in(&mut e, &files, |file| file == common, ["Shown", "shown", "Helper"].into_iter());
    let answer = e.ask("textDocument/definition", &files[2].0, "one::fre|sh", json!({}));
    let one = answer["result"].as_array().map_or(&answer["result"], |all| &all[0]);
    assert_eq!(one["uri"].as_str(), Some(path_to_uri(common.to_str().unwrap()).as_str()), "{answer}");
}

/// New text of the shared file has another type in one program, and the same one in the other.
#[test]
fn a_method_that_is_another_one_in_one_of_the_programs() {
    let _lock = lock_indexer_test();
    let common = "use crate::old::Own;\npub fn go(own: &Own) {\n    own.run();\n}\n";
    let own = "mod common;\nmod old {\n    pub struct Own;\n    impl Own {\n        pub fn run(&self) {}\n    }\n}\nmod new {\n    NEW\n}\n#[test]\nfn it() {\n    common::go(&crate::new::Own);\n    old::Own.run();\n    new::Own.run();\n}\n";
    let (a, b) = (own.replace("NEW", "pub struct Own;\n    impl Own {\n        pub fn run(&self) {}\n    }"), own.replace("NEW", "pub use crate::old::Own;"));
    let saved = |text: &str| -> &'static str { text.replace("go(&crate::new", "go(&crate::old").leak() };
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", saved(&a)), ("tests/b.rs", saved(&b))];
    let Some((mut e, files)) = project_with("ridx_shared_method", &[MANIFEST], &files) else { return };
    e.edit(&files[1].0, &common.replace("old", "new"));
    e.edit(&files[2].0, &a);
    e.edit(&files[3].0, &b);
    let of = |e: &mut Edited, file: &Path, mark: &str| {
        let answer = e.ask("textDocument/references", file, mark, json!({ "context": { "includeDeclaration": false } }));
        let all = answer["result"].as_array().unwrap().iter().map(|one| (uri_to_path(one["uri"].as_str().unwrap()), one["range"]["start"]["line"].as_u64().unwrap() + 1));
        let mut all: Vec<String> = all.map(|(file, line)| format!("{}:{line}", file.replace('\\', "/").rsplit("tests/").next().unwrap())).collect();
        all.sort();
        all
    };
    // That of the old module is none of the shared file in the first program, and is in the second one.
    assert_eq!(of(&mut e, &files[2].0, "old::Own.r|un"), ["a.rs:17"]);
    assert_eq!(of(&mut e, &files[3].0, "old::Own.r|un"), ["b.rs:14", "b.rs:15", "common/mod.rs:3"]);
}

/// The shared file has another text since, and one of the programs does not build: its index is of the text before.
#[test]
fn a_program_with_an_error_has_an_older_text_of_the_file() {
    let _lock = lock_indexer_test();
    let Some((mut e, mut files)) = project_with("ridx_shared_error", &[MANIFEST], &FILES) else { return };
    files[1].1 = format!("// One line.\n// And one more.\npub fn added() {{}}\n{COMMON}");
    files[3].1 = OWN.replace("assert!(common::", "let _ = common::«helper»(;\n    assert!(common::");
    for (file, code) in [&files[1], &files[3]] {
        let text = with_name(code, "", "");
        write(file.parent().unwrap(), file.file_name().unwrap().to_str().unwrap(), &text);
        e.texts.insert(file.clone(), text);
    }
    e.index_again();
    let is_whole = |file: &Path| !file.ends_with("b.rs");
    assert_renamed_in(&mut e, &files, is_whole, ["helper", "Helper", "wide", "setup"].into_iter());
    // Definitions lead to the text of now, also from the program with the error.
    let shared = files[1].0.clone();
    for (file, mark) in [(files[2].0.clone(), "assert!(common::hel|per"), (files[3].0.clone(), "assert!(common::hel|per")] {
        let answer = e.ask("textDocument/definition", &file, mark, json!({}));
        let one = answer["result"].as_array().map_or(&answer["result"], |all| &all[0]);
        assert_eq!((one["uri"].as_str(), one["range"]["start"]["line"].as_u64()), (Some(path_to_uri(shared.to_str().unwrap()).as_str()), Some(6)), "{answer}");
    }
}

/// Each rename is followed by another one, with no index run between.
#[test]
fn one_rename_after_the_other() {
    let _lock = lock_indexer_test();
    let lib = "pub mod parts;\npub fn all() -> u32 {\n    parts::helper().size\n}\n";
    let parts = "pub struct Helper {\n    pub size: u32,\n}\npub fn helper() -> Helper {\n    Helper { size: 1 }\n}\n";
    let Some((mut e, files)) = project_with("ridx_one_after_the_other", &[MANIFEST], &[("src/lib.rs", lib), ("src/parts.rs", parts)]) else { return };
    let (lib_file, parts_file) = (files[0].0.clone(), files[1].0.clone());
    for (mark, new_name) in [("struct Hel|per", "Aid"), ("pub si|ze", "length")] {
        for (file, text) in e.renamed(&parts_file, mark, new_name) {
            if e.texts[&file] != text {
                e.edit(&file, &text);
            }
        }
    }
    let now = parts.replace("Helper", "Aid").replace("size", "length");
    assert_eq!((&e.texts[&parts_file], &e.texts[&lib_file]), (&now, &lib.replace("size", "length")));
    // The file of a module gets another name, and nobody has it open.
    e.server.notify(json!({ "method": "textDocument/didClose", "params": { "textDocument": { "uri": path_to_uri(parts_file.to_str().unwrap()) } } }));
    let new = parts_file.with_file_name("pieces.rs");
    std::fs::write(&parts_file, &now).unwrap();
    std::fs::rename(&parts_file, &new).unwrap();
    let event = |file: &Path, kind: u32| json!({ "uri": path_to_uri(file.to_str().unwrap()), "type": kind });
    e.server.notify(json!({ "method": "workspace/didChangeWatchedFiles", "params": { "changes": [event(&parts_file, 3), event(&new, 1)] } }));
    e.texts.remove(&parts_file);
    e.texts.insert(new.clone(), now.clone());
    let edited = e.texts[&lib_file].replace("parts", "pieces");
    e.edit(&lib_file, &edited);
    for (file, mark) in [(&lib_file, "pieces::hel|per"), (&new, "fn hel|per")] {
        let renamed = e.renamed(file, mark, "made");
        assert_eq!((&renamed[&new], &renamed[&lib_file]), (&now.replace("helper", "made"), &edited.replace("helper", "made")), "{mark}");
    }
}
