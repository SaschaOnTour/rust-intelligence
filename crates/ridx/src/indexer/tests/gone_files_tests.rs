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
        let driver = find_driver_binary()?;
        let dir = new_test_dir(name);
        let root = dir.0.canonicalize().unwrap().join("ws");
        write(&root, "Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        write(&root, "src/lib.rs", LIB);
        write(&root, "src/caller.rs", CALLER);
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
    fn ask(&self, server: &mut Server, method: &str, file: &str, (line, character): (u32, u32)) -> Value {
        let params = json!({ "textDocument": { "uri": self.uri(file) }, "position": { "line": line, "character": character }, "newName": "goal" });
        server.send(json!({ "method": format!("textDocument/{method}"), "params": params }))["result"].clone()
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

    /// The same of the edits that rename it.
    fn renamed(&self, server: &mut Server) -> Vec<String> {
        let edit = self.ask(server, "rename", "src/lib.rs", (2, 8));
        let files = edit["changes"].as_object().into_iter().flatten();
        let mut edits: Vec<String> =
            files.flat_map(|(uri, edits)| edits.as_array().unwrap().iter().map(|edit| self.place(&json!(uri), &edit["range"])).collect::<Vec<_>>()).collect();
        edits.sort();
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
