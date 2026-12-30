/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Files that are open while another program moves or deletes them. The client closes none of them, and may not tell of the change.

use super::failed_build_tests::{index_opts, write};
use super::lsp_server::Server;
use super::*;
use crate::indexer::driver::find_driver_binary;
use crate::indexer::orchestrate::try_run_indexing;
use crate::lsp::protocol::{path_to_uri, uri_to_path};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

mod moved_items;

const LIB: &str = "pub mod caller;\n\npub fn target() -> u8 {\n    2\n}\n";
const CALLER: &str = "pub fn call() -> u8 {\n    crate::target()\n}\n";

/// A workspace whose `src/caller.rs` uses `target`, with its index.
struct Project {
    _dir: TestDir,
    root: PathBuf,
    cas: PathBuf,
    driver: PathBuf,
}

impl Project {
    fn new(name: &str) -> Option<Self> {
        Self::with(name, &[("src/lib.rs", LIB), ("src/caller.rs", CALLER)])
    }

    fn with(name: &str, files: &[(&str, &str)]) -> Option<Self> {
        let driver = find_driver_binary()?;
        let dir = new_test_dir(name);
        // As the answers have it: on Windows a canonical path starts with `\\?\`.
        let root = PathBuf::from(uri_to_path(&path_to_uri(dir.0.canonicalize().unwrap().to_str().unwrap()))).join("ws");
        write(&root, "Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        files.iter().for_each(|(file, text)| write(&root, file, text));
        let project = Self { cas: dir.0.join("cas"), _dir: dir, root, driver };
        project.index();
        Some(project)
    }

    fn index(&self) {
        try_run_indexing(index_opts(&self.root, &self.cas, &self.driver)).expect("index");
    }

    fn move_caller(&self) {
        std::fs::create_dir_all(self.root.join("src/caller")).unwrap();
        std::fs::rename(self.root.join("src/caller.rs"), self.root.join("src/caller/mod.rs")).unwrap();
    }

    fn uri(&self, file: &str) -> String {
        path_to_uri(self.root.join(file).to_str().unwrap())
    }

    /// What `textDocument/{method}` answers at `line:character` of `file`.
    fn ask(&self, server: &mut Server, method: &str, file: &str, at: (u32, u32)) -> Value {
        self.answer(server, method, file, at)["result"].clone()
    }

    fn answer(&self, server: &mut Server, method: &str, file: &str, (line, character): (u32, u32)) -> Value {
        let params = json!({ "textDocument": { "uri": self.uri(file) }, "position": { "line": line, "character": character }, "newName": "goal" });
        server.send(json!({ "method": format!("textDocument/{method}"), "params": params }))
    }

    fn place(&self, uri: &Value, range: &Value) -> String {
        let file = uri_to_path(uri.as_str().unwrap());
        let file = Path::new(&file).strip_prefix(&self.root).unwrap().to_str().unwrap().replace('\\', "/");
        format!("{file}:{}", range["start"]["line"])
    }

    /// `file:line` of the uses of `target`, asked where it is declared.
    fn uses(&self, server: &mut Server) -> Vec<String> {
        let found = self.ask(server, "references", "src/lib.rs", (2, 8));
        let mut uses: Vec<String> = found.as_array().into_iter().flatten().map(|found| self.place(&found["uri"], &found["range"])).collect();
        uses.sort();
        uses
    }

    /// The same of the edits that rename it. No document is named without an edit.
    fn renamed(&self, server: &mut Server) -> Vec<String> {
        let edit = self.ask(server, "rename", "src/lib.rs", (2, 8));
        let places = |(uri, edits): (&Value, &Value)| {
            let edits = edits.as_array().unwrap();
            assert!(!edits.is_empty(), "{edit}");
            edits.iter().map(|edit| self.place(uri, &edit["range"])).collect::<Vec<_>>()
        };
        let mut edits: Vec<String> = edit["changes"].as_object().into_iter().flatten().flat_map(|(uri, edits)| places((&json!(uri), edits))).collect();
        edits.sort();
        if let Some(documents) = edit["documentChanges"].as_array() {
            let mut same: Vec<String> = documents.iter().flat_map(|document| places((&document["textDocument"]["uri"], &document["edits"]))).collect();
            same.sort();
            assert_eq!(same, edits, "{edit}");
        }
        edits
    }

    fn report(&self, server: &mut Server, changes: &[(&str, u8)]) {
        let changes: Vec<Value> = changes.iter().map(|(file, kind)| json!({ "uri": self.uri(file), "type": kind })).collect();
        server.notify(json!({ "method": "workspace/didChangeWatchedFiles", "params": { "changes": changes } }));
    }

    fn type_in_caller(&self, server: &mut Server, text: &str) {
        let document = json!({ "uri": self.uri("src/caller.rs"), "version": 2 });
        // An edit by its range: it counts in the text that the client has.
        let start = json!({ "line": 0, "character": 0 });
        let change = json!({ "range": { "start": start, "end": start }, "text": text });
        server.notify(json!({ "method": "textDocument/didChange", "params": { "textDocument": document, "contentChanges": [change] } }));
    }
}

const BEFORE: [&str; 2] = ["src/caller.rs:1", "src/lib.rs:2"];
const MOVED: [&str; 2] = ["src/caller/mod.rs:1", "src/lib.rs:2"];

#[test]
fn an_open_file_that_was_moved_has_no_uses() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_moved") else { return };
    let mut open = Server::start(&project.root);
    open.open(&project.root.join("src/caller.rs"));
    let mut reported = Server::start(&project.root);
    reported.open(&project.root.join("src/caller.rs"));
    // One that never had the file open.
    let mut closed = Server::start(&project.root);
    for server in [&mut open, &mut reported, &mut closed] {
        assert_eq!(project.uses(server), BEFORE);
    }

    project.move_caller();
    // As a client says it that sees the folder. The others are told nothing, and look at the files again after a second.
    project.report(&mut reported, &[("src/caller.rs", 3), ("src/caller/mod.rs", 1)]);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    for (what, server) in [("open", &mut open), ("reported", &mut reported), ("closed", &mut closed)] {
        assert_eq!(project.uses(server), MOVED, "{what}");
        assert_eq!(project.renamed(server), MOVED, "{what}");
        let uri = server.open(&project.root.join("src/caller/mod.rs"));
        server.notify(json!({ "method": "textDocument/didSave", "params": { "textDocument": { "uri": uri } } }));
        assert_eq!(project.uses(server), MOVED, "{what}, the new file is open");
        // The client has the document and can ask about it.
        let definition = project.ask(server, "definition", "src/caller.rs", (1, 12));
        assert_eq!(what != "closed", !definition.is_null(), "{what}: {definition}");
    }
    project.index();
    for (what, server) in [("open", &mut open), ("reported", &mut reported), ("closed", &mut closed)] {
        assert_eq!(project.uses(server), MOVED, "{what}, indexed");
    }
}

#[test]
fn an_open_file_that_was_deleted_counts_again_once_it_is_back() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_back") else { return };
    let caller = project.root.join("src/caller.rs");
    let mut server = Server::start(&project.root);
    server.open(&caller);
    assert_eq!(project.uses(&mut server), BEFORE);

    std::fs::remove_file(&caller).unwrap();
    assert_eq!(project.uses(&mut server), ["src/lib.rs:2"]);
    assert_eq!(project.renamed(&mut server), ["src/lib.rs:2"]);
    write(&project.root, "src/caller.rs", CALLER);
    assert_eq!(project.uses(&mut server), BEFORE);

    // Many programs save by a new file that takes the place of the old one.
    write(&project.root, "src/caller.new", CALLER);
    std::fs::rename(project.root.join("src/caller.new"), &caller).unwrap();
    assert_eq!(project.uses(&mut server), BEFORE);

    // The document is the one it was: an edit goes on from its text.
    std::fs::remove_file(&caller).unwrap();
    assert_eq!(project.uses(&mut server), ["src/lib.rs:2"]);
    server.send(json!({ "method": "workspace/executeCommand", "params": { "command": "ridx.applyEdits", "arguments": [] } }));
    project.type_in_caller(&mut server, "// Mine.\n");
    assert_eq!(project.uses(&mut server), ["src/caller.rs:2", "src/lib.rs:2"]);
}

#[test]
fn a_document_with_unsaved_text_stays_when_its_file_is_gone() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_unsaved") else { return };
    let caller = project.root.join("src/caller.rs");
    let mut server = Server::start(&project.root);
    server.open(&caller);
    project.type_in_caller(&mut server, "// Mine.\n");
    std::fs::remove_file(&caller).unwrap();
    assert_eq!(project.uses(&mut server), ["src/caller.rs:2", "src/lib.rs:2"]);
    assert_eq!(project.renamed(&mut server), ["src/caller.rs:2", "src/lib.rs:2"]);

    // Opened with a text that was never saved.
    let mut restored = Server::start(&project.root);
    restored.open_with(&caller, &format!("// Mine.\n{CALLER}"));
    assert_eq!(project.uses(&mut restored), ["src/caller.rs:2", "src/lib.rs:2"]);
}

#[test]
fn an_editor_can_keep_line_ends_and_a_byte_order_mark_otherwise() {
    let _lock = lock_indexer_test();
    for (name, on_disk) in [("ridx_gone_crlf", CALLER.replace('\n', "\r\n")), ("ridx_gone_bom", format!("\u{feff}{CALLER}"))] {
        let Some(project) = Project::with(name, &[("src/lib.rs", LIB), ("src/caller.rs", &on_disk)]) else { return };
        let mut server = Server::start(&project.root);
        server.open_with(&project.root.join("src/caller.rs"), CALLER);
        project.move_caller();
        assert_eq!(project.uses(&mut server), MOVED, "{name}");
        assert_eq!(project.renamed(&mut server), MOVED, "{name}");
    }
}

#[test]
fn a_text_that_the_editor_took_from_disk_is_saved() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_reloaded") else { return };
    let mut server = Server::start(&project.root);
    server.open(&project.root.join("src/caller.rs"));
    write(&project.root, "src/caller.rs", &format!("// Theirs.\n{CALLER}"));
    project.type_in_caller(&mut server, "// Theirs.\n");
    project.report(&mut server, &[("src/caller.rs", 2)]);
    project.move_caller();
    let moved = ["src/caller/mod.rs:2", "src/lib.rs:2"];
    assert_eq!(project.uses(&mut server), moved);
    assert_eq!(project.renamed(&mut server), moved);
}

#[test]
fn a_folder_in_the_place_of_a_file_is_no_file() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_folder") else { return };
    let mut server = Server::start(&project.root);
    server.open(&project.root.join("src/caller.rs"));
    project.move_caller();
    std::fs::create_dir(project.root.join("src/caller.rs")).unwrap();
    assert_eq!(project.uses(&mut server), MOVED);
    assert_eq!(project.renamed(&mut server), MOVED);
}

/// The texts that were indexed are kept beside the index, and can be missing there.
#[test]
fn a_file_that_is_gone_has_no_uses_where_its_indexed_text_is_not_known() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_no_text") else { return };
    let mut server = Server::start(&project.root);
    server.open(&project.root.join("src/caller.rs"));
    std::fs::remove_dir_all(project.root.join("target/ridx/sources")).unwrap();
    project.move_caller();
    assert_eq!(project.uses(&mut server), MOVED);
    assert_eq!(project.renamed(&mut server), MOVED);
}

#[test]
fn a_request_that_names_a_document_has_its_text() {
    let _lock = lock_indexer_test();
    let caller = format!("/// Calls it.\n{CALLER}");
    let Some(project) = Project::with("ridx_gone_named", &[("src/lib.rs", LIB), ("src/caller.rs", &caller)]) else { return };
    let mut server = Server::start(&project.root);
    let uri = server.open(&project.root.join("src/caller.rs"));
    std::fs::remove_file(project.root.join("src/caller.rs")).unwrap();
    for method in ["textDocument/content", "workspace/textDocumentContent"] {
        assert_eq!(server.send(json!({ "method": method, "params": { "uri": uri } }))["result"]["text"], caller, "{method}");
    }

    let start = json!({ "line": 0, "character": 0 });
    let edits = json!([{ "range": { "start": start, "end": start }, "newText": "// New.\n" }]);
    for edit in [json!({ "changes": { uri.as_str(): edits } }), json!({ "documentChanges": [{ "textDocument": { "uri": uri, "version": 1 }, "edits": edits }] })] {
        let asked = server.send(json!({ "method": "workspace/executeCommand", "params": { "command": "ridx.applyEdits", "arguments": [edit] } }));
        assert_eq!(asked["method"], "workspace/applyEdit", "{asked}");
    }

    let item = json!({ "label": "call", "kind": 3, "data": { "ridxDecl": { "file": project.root.join("src/caller.rs"), "line": 2 } } });
    let resolved = server.send(json!({ "method": "completionItem/resolve", "params": item }));
    assert!(resolved["result"]["documentation"].to_string().contains("Calls it."), "{resolved}");
}

/// The client took over nothing of what another program wrote: its document is as it was read.
#[test]
fn a_document_stays_saved_when_another_program_writes_its_file() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_written") else { return };
    let mut server = Server::start(&project.root);
    server.open(&project.root.join("src/caller.rs"));
    write(&project.root, "src/caller.rs", &format!("// Theirs.\n{CALLER}"));
    project.report(&mut server, &[("src/caller.rs", 2)]);
    project.move_caller();
    let moved = ["src/caller/mod.rs:2", "src/lib.rs:2"];
    assert_eq!(project.uses(&mut server), moved);
    assert_eq!(project.renamed(&mut server), moved);
}

#[test]
fn a_new_module_that_the_editor_took_from_disk_is_saved() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::with("ridx_gone_new", &[("src/lib.rs", &LIB.replace("pub mod caller;", ""))]) else { return };
    for is_reported_first in [false, true] {
        _ = std::fs::remove_dir_all(project.root.join("src/caller"));
        write(&project.root, "src/lib.rs", LIB);
        write(&project.root, "src/caller.rs", CALLER);
        let mut server = Server::start(&project.root);
        ["src/lib.rs", "src/caller.rs"].iter().for_each(|file| _ = server.open(&project.root.join(file)));
        write(&project.root, "src/caller.rs", &format!("// Theirs.\n{CALLER}"));
        if is_reported_first {
            project.report(&mut server, &[("src/caller.rs", 2)]);
        }
        project.type_in_caller(&mut server, "// Theirs.\n");
        if !is_reported_first {
            project.report(&mut server, &[("src/caller.rs", 2)]);
        }
        project.move_caller();
        let moved = ["src/caller/mod.rs:2", "src/lib.rs:2"];
        assert_eq!(project.uses(&mut server), moved, "{is_reported_first}");
        assert_eq!(project.renamed(&mut server), moved, "{is_reported_first}");
    }
}

/// Only the file of the call, only that of the declaration, both or none is open.
#[test]
fn a_definition_is_found_whatever_is_open() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\n\npub fn target() -> u8 {\n    caller::call()\n}\n";
    let Some(project) = Project::with("ridx_gone_opened", &[("src/lib.rs", lib), ("src/caller.rs", CALLER)]) else { return };
    project.move_caller();
    for opened in [vec![], vec!["src/lib.rs"], vec!["src/caller/mod.rs"], vec!["src/lib.rs", "src/caller/mod.rs"]] {
        let mut server = Server::start(&project.root);
        opened.iter().for_each(|file| _ = server.open(&project.root.join(file)));
        for method in ["definition", "declaration"] {
            let found = project.ask(&mut server, method, "src/lib.rs", (3, 14));
            assert!(found.is_object(), "{opened:?}, {method}: {found}");
            assert_eq!(project.place(&found["uri"], &found["range"]), "src/caller/mod.rs:0", "{opened:?}, {method}");
        }
        let edit = project.ask(&mut server, "rename", "src/lib.rs", (3, 14));
        let mut files: Vec<String> = edit["changes"].as_object().unwrap().iter().map(|(uri, edits)| project.place(&json!(uri), &edits[0]["range"])).collect();
        files.sort();
        assert_eq!(files, ["src/caller/mod.rs:0", "src/lib.rs:3"], "{opened:?}: {edit}");
    }
}

#[test]
fn a_definition_is_found_through_imports_and_modules() {
    let _lock = lock_indexer_test();
    let caller = "pub fn call() -> u8 {\n    2\n}\npub mod inside {\n    pub fn deep() -> u8 {\n        2\n    }\n}\n";
    let cases = [
        ("ridx_gone_import", "pub mod caller;", "use caller::call;", "call()", Some(0)),
        ("ridx_gone_glob", "pub mod caller;", "use caller::*;", "call()", Some(0)),
        ("ridx_gone_nested", "pub mod caller;", "", "caller::inside::deep()", Some(4)),
        // The line leads to the old file alone.
        ("ridx_gone_path", "#[path = \"caller.rs\"] pub mod caller;", "", "caller::call()", None),
    ];
    for (name, module, import, used, line) in cases {
        let lib = format!("{module}\n{import}\npub fn inv() -> u8 {{\n    {used}\n}}\n");
        let Some(project) = Project::with(name, &[("src/lib.rs", &lib), ("src/caller.rs", caller)]) else { return };
        // The texts that were indexed can be missing.
        for has_texts in [true, false] {
            if !has_texts {
                std::fs::remove_dir_all(project.root.join("target/ridx/sources")).unwrap();
                std::fs::rename(project.root.join("src/caller/mod.rs"), project.root.join("src/caller.rs")).unwrap();
            }
            let mut server = Server::start(&project.root);
            ["src/lib.rs", "src/caller.rs"].iter().for_each(|file| _ = server.open(&project.root.join(file)));
            let at = (3, 4 + used.rfind('(').unwrap() as u32 - 1);
            assert!(project.ask(&mut server, "definition", "src/lib.rs", at).is_object(), "{name}");
            project.move_caller();
            let found = project.ask(&mut server, "definition", "src/lib.rs", at);
            let place = found.is_object().then(|| project.place(&found["uri"], &found["range"]));
            assert_eq!(place, line.map(|line| format!("src/caller/mod.rs:{line}")), "{name}, {has_texts}");
        }
    }
}
