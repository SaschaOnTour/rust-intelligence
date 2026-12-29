/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The diagnostics of an open project while another program moves one of its files.

use super::Server;
use ridx::indexer::{find_driver_binary, try_run_indexing, IndexBuilder, IndexOptions};
use serde_json::json;

/// The compiler found the module at both places (`E0761`) as soon as the client had asked for the diagnostics of the old document.
#[test]
fn test_the_diagnostics_of_a_document_whose_file_was_moved_are_no_error_elsewhere() {
    if find_driver_binary().is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let (root, cache) = (dir.join("shop"), dir.join("cache"));
    std::fs::create_dir_all(root.join("src/caller")).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    let (lib, caller) = ("pub mod caller;\n", "pub fn call() {}\n");
    for (file, text) in [("src/lib.rs", lib), ("src/caller.rs", caller)] {
        std::fs::write(root.join(file), text).unwrap();
    }
    try_run_indexing(IndexOptions { path: root.clone(), builder: Some(IndexBuilder::Cargo), cache_dir: Some(cache.clone()), ..Default::default() }).expect("index");

    let mut server = Server::start(&root, &cache);
    server.settled();
    let uri = |file: &str| ridx::lsp::protocol::path_to_uri(root.join(file).to_str().unwrap());
    for (file, text) in [("src/caller.rs", caller.to_string()), ("src/lib.rs", format!("{lib}// typed\n"))] {
        let document = json!({ "uri": uri(file), "languageId": "rust", "version": 1, "text": text });
        server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    }
    let params = |file: &str| json!({ "textDocument": { "uri": uri(file) }, "minVersion": 1, "minVersionTimeoutMs": 120_000 });
    // Asked for while the file is there, too.
    assert_eq!(server.answer("textDocument/diagnostic", params("src/caller.rs"))["result"]["items"], json!([]));
    std::fs::rename(root.join("src/caller.rs"), root.join("src/caller/mod.rs")).unwrap();
    let answer = server.answer("textDocument/diagnostic", params("src/caller.rs"));
    assert_eq!(answer["error"]["data"]["detail"], "notInAnyCrate", "{answer}");
    // The index has the text of this document, and none will have that of the next one.
    let mut symbol = params("src/caller.rs");
    symbol["position"] = json!({ "line": 0, "character": 8 });
    let answer = server.answer("textDocument/definition", symbol.clone());
    assert!(answer["result"].is_object(), "{answer}");
    let late = root.join("src/late.rs");
    server.write(&late, "pub fn late() {}\n");
    let document = json!({ "uri": uri("src/late.rs"), "languageId": "rust", "version": 1, "text": "pub fn late() {}\n" });
    server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    server.answer("textDocument/documentSymbol", json!({ "textDocument": { "uri": uri("src/late.rs") } }));
    std::fs::remove_file(&late).unwrap();
    symbol["textDocument"]["uri"] = json!(uri("src/late.rs"));
    let answer = server.answer("textDocument/definition", symbol);
    assert_eq!(answer["error"]["data"]["reason"], "sessionFailed", "{answer}");
    let document = json!({ "uri": uri("src/lib.rs"), "version": 2 });
    server.send(
        json!({ "jsonrpc": "2.0", "method": "textDocument/didChange", "params": { "textDocument": document, "contentChanges": [{ "text": format!("{lib}// typed again\n") }] } }),
    );
    let mut asked = params("src/lib.rs");
    asked["minVersion"] = json!(2);
    let answer = server.answer("textDocument/diagnostic", asked);
    assert_eq!(answer["result"]["items"], json!([]), "{answer}");
}
