/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What is answered while the first index of a workspace is being built (issue #119): a list without an error said that there is nothing.

use super::index_failed_tests::{answers, package, publish_index, Loop};
use super::*;
use crate::lsp::session_index::Snapshot;

const FILE_REQUESTS: [&str; 4] = ["textDocument/references", "textDocument/definition", "textDocument/rename", "textDocument/prepareCallHierarchy"];

/// A request on the function of the package at `root` that waits no time.
fn request(root: &Path, id: u64, method: &str) -> Value {
    let mut params = json!({ "minVersionTimeoutMs": 0, "query": "a", "newName": "b" });
    if method != refusal::SYMBOLS {
        params["textDocument"] = json!({ "uri": format!("file://{}", root.join("src/lib.rs").display()) });
        params["position"] = json!({ "line": 0, "character": 7 });
    }
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

/// `msg` once it has waited: the request, when it is answered from what there is, or the error it got.
fn after_the_wait(session: &mut Loop, msg: Value) -> Result<Value, Value> {
    let (id, mut out) = (msg["id"].clone(), Vec::new());
    assert!(session.intercept(msg, &mut out).is_none(), "it waits");
    let mut ready = session.release(&mut out);
    let goes = ready.pop().and_then(|msg| session.intercept(msg, &mut out));
    match answers(&out).into_iter().find(|answer| answer["id"] == id) {
        Some(answer) => Err(answer["error"].clone()),
        None => Ok(goes.expect("dispatched or answered")),
    }
}

#[test]
fn a_question_that_only_the_index_answers_is_refused_while_there_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(dir.path());
    package(&root);
    let mut session = Loop::new(&root);
    session.lifecycle.reindex.mark_running(&root);
    for (id, method) in (2..).zip(FILE_REQUESTS.into_iter().chain([refusal::SYMBOLS])) {
        let error = after_the_wait(&mut session, request(&root, id, method)).expect_err(method);
        assert_eq!((&error["code"], &error["data"]["reason"], &error["data"]["root"]), (&json!(-32803), &json!("indexBuilding"), &json!(root.display().to_string())), "{method}");
        assert!(error["data"]["buildingForMs"].is_u64(), "{method}: {error}");
    }
    // These have an answer from the text too.
    for (id, method) in (20..).zip(["textDocument/hover", "textDocument/completion"]) {
        assert!(after_the_wait(&mut session, request(&root, id, method)).is_ok(), "{method}");
    }

    // Another workspace of the session has an index: a search in all of them has something to say.
    let other = root.join("other");
    package(&other);
    publish_index(&other);
    assert!(session.mr.add_root(other));
    assert!(session.intercept(request(&root, 30, refusal::SYMBOLS), &mut Vec::new()).is_some());
    assert!(after_the_wait(&mut session, request(&root, 31, FILE_REQUESTS[0])).is_err());
    // The index comes.
    publish_index(&root);
    session.lifecycle.reindex.mark_ended_with(&root, ridx_format::WorkspaceIndex::open(&root).unwrap());
    assert!(session.mr.add_root(root.clone()));
    assert!(session.intercept(request(&root, 32, FILE_REQUESTS[0]), &mut Vec::new()).is_some());
}

/// A search in all workspaces is told that there is no index, like a request on a file, when none has one and none is about to get one.
#[test]
fn a_search_is_refused_after_the_first_index_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(dir.path());
    let (one, two) = (root.join("one"), root.join("two"));
    package(&one);
    package(&two);
    let mut session = Loop::new(&one);
    session.lifecycle.reindex.fail_for_test(&one, "ridx index failed: no driver");
    let mut out = Vec::new();
    assert!(session.intercept(request(&one, 2, refusal::SYMBOLS), &mut out).is_none());
    assert_eq!(answers(&out)[0]["error"]["data"], json!({ "reason": "indexFailed", "root": one.display().to_string(), "error": "ridx index failed: no driver" }));

    session.lifecycle.reindex.mark_running(&two);
    let error = after_the_wait(&mut session, request(&one, 3, refusal::SYMBOLS)).expect_err("the other one is not ready");
    assert_eq!(error["data"]["reason"], "indexBuilding");
    publish_index(&two);
    session.lifecycle.reindex.mark_ended_with(&two, ridx_format::WorkspaceIndex::open(&two).unwrap());
    assert!(session.mr.add_root(two));
    assert!(session.intercept(request(&one, 4, refusal::SYMBOLS), &mut Vec::new()).is_some());
}

/// One that names the version it needs is told that no index has it, whatever it asks.
#[test]
fn a_request_for_a_version_ends_with_the_timeout_during_the_first_index() {
    let dir = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(dir.path());
    package(&root);
    let mut session = Loop::new(&root);
    session.lifecycle.reindex.mark_running(&root);
    for (id, method) in (2..).zip([FILE_REQUESTS[0], "textDocument/hover"]) {
        let mut msg = request(&root, id, method);
        msg["params"]["minVersion"] = json!(3);
        let error = after_the_wait(&mut session, msg).expect_err(method);
        assert_eq!((&error["code"], &error["data"]["reason"]), (&json!(-32803), &json!("timeout")), "{method}");
        assert!(error["message"].as_str().unwrap().contains("version 3 of the document"), "{error}");
    }

    // The first index comes, of another text than the one that the request is about.
    let file = root.join("src/lib.rs").display().to_string();
    session.ov.open_document(&format!("file://{file}"), &file, 3, "pub fn typed_since() {}\n".to_string());
    let mut msg = request(&root, 5, FILE_REQUESTS[0]);
    msg["params"]["minVersion"] = json!(3);
    msg["params"]["minVersionTimeoutMs"] = json!(60_000);
    let mut out = Vec::new();
    assert!(session.intercept(msg, &mut out).is_none());
    publish_index(&root);
    session.lifecycle.reindex.mark_ended_with(&root, ridx_format::WorkspaceIndex::open(&root).unwrap());
    assert!(session.mr.add_root(root));
    let ready = session.release(&mut out).pop().expect("there is an index");
    assert!(session.intercept(ready, &mut out).is_none(), "it waits for the version");
    assert!(answers(&out).iter().all(|answer| answer["id"] != 5));
}

/// prod-code (m=29068): the build of the unsaved text had failed, nobody was to build it again, and the request waited out its time.
#[test]
fn a_request_for_unsaved_text_ends_when_its_build_failed() {
    let dir = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(dir.path());
    package(&root);
    // The session needs a published index and has none.
    let mut session = Loop::new(&root);
    let file = root.join("src/lib.rs").display().to_string();
    let text = "pub fn typed() {}\n".to_string();
    session.ov.open_document(&format!("file://{file}"), &file, 1, text.clone());
    let typed = Snapshot { key: file.clone(), path: PathBuf::from(&file), text, instance: session.ov.get(&file).unwrap().instance };
    let held = |id: u64, method: &str, version: i64| {
        let mut msg = request(&root, id, method);
        (msg["params"]["minVersion"], msg["params"]["minVersionTimeoutMs"]) = (json!(version), json!(60_000));
        msg
    };
    let mut out = Vec::new();
    let asked = [held(2, "textDocument/diagnostic", 1), held(3, "textDocument/hover", 1), held(4, "textDocument/hover", 2)];
    asked.into_iter().for_each(|msg| assert!(session.intercept(msg, &mut out).is_none(), "it waits"));
    let started = Instant::now();
    while answers(&out).len() < 2 {
        assert!(started.elapsed() < std::time::Duration::from_secs(30), "still waiting: {:?}", answers(&out));
        session.session.start_due(|_| vec![typed.clone()]);
        assert!(session.release(&mut out).is_empty());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut errors: Vec<(Value, Value)> = answers(&out).into_iter().map(|answer| (answer["id"].clone(), answer["error"]["data"]["reason"].clone())).collect();
    // The build can fail between the looks at the two. The third one waits for an edit.
    errors.sort_by_key(|(id, _)| id.as_u64());
    assert_eq!(errors, [(json!(2), json!("sessionFailed")), (json!(3), json!("sessionFailed"))]);
}

/// No index is to have the text of a document whose file is gone. The next version can be one that the client did not save.
#[test]
fn a_request_for_the_next_version_of_a_document_without_a_file_waits_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = ridx_format::canonicalize_best_effort(dir.path());
    package(&root);
    let mut session = Loop::new(&root);
    session.lifecycle.reindex.mark_running(&root);
    let file = root.join("src/lib.rs");
    let (name, text) = (file.display().to_string(), std::fs::read_to_string(&file).unwrap());
    session.ov.open_document(&format!("file://{name}"), &name, 1, text);
    std::fs::remove_file(&file).unwrap();
    assert!(session.ov.get(&name).unwrap().is_gone());
    let mut out = Vec::new();
    for (id, version) in [(2, 1), (3, 2)] {
        let mut msg = request(&root, id, "textDocument/definition");
        (msg["params"]["minVersion"], msg["params"]["minVersionTimeoutMs"]) = (json!(version), json!(60_000));
        assert!(session.intercept(msg, &mut out).is_none(), "it waits");
    }
    assert!(session.release(&mut out).is_empty());
    let refused: Vec<(Value, Value)> = answers(&out).into_iter().map(|answer| (answer["id"].clone(), answer["error"]["data"]["reason"].clone())).collect();
    assert_eq!(refused, [(json!(2), json!("sessionFailed"))]);
}
