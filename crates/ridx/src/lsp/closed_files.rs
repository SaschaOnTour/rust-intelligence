/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Documents that are open, and questions about a file that is not. A place in a file that changed on disk since it was indexed is
//! none in the text of the index: for the time of a question such a file is open with the text it has. So is one that is asked about the
//! uses of a name, as only its text tells where a variable is declared, and each that changed and can have uses of an item.

use super::intelligence::completion_edits::item_decl;
use super::is_new_file;
use super::position_converter::{Moved, OnDisk};
use super::protocol::{path_to_uri, uri_to_path, PositionConverter};
use super::reindex::is_cached_source;
use super::MultiRootWorkspace;
use crate::live::closest_folder;
use crate::overlay::{DocumentOverlay, OverlayManager};
use ridx_format::{canonicalize_cached, WorkspaceIndex};
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The requests that ask about places in a file.
const QUESTIONS: &[&str] = &[
    "callHierarchy/incomingCalls",
    "callHierarchy/outgoingCalls",
    "codeAction/resolve",
    "codeLens/resolve",
    "textDocument/codeAction",
    "textDocument/codeLens",
    "textDocument/completion",
    "textDocument/declaration",
    "textDocument/definition",
    "textDocument/documentHighlight",
    "textDocument/hover",
    "textDocument/implementation",
    "textDocument/inlayHint",
    "textDocument/moniker",
    "textDocument/prepareCallHierarchy",
    "textDocument/prepareRename",
    "textDocument/prepareTypeHierarchy",
    "textDocument/references",
    "textDocument/rename",
    "textDocument/semanticTokens/full",
    "textDocument/semanticTokens/full/delta",
    "textDocument/semanticTokens/range",
    "textDocument/signatureHelp",
    "textDocument/typeDefinition",
];

/// Those about the uses of a name.
const ABOUT_USES: &[&str] = &["textDocument/documentHighlight", "textDocument/prepareRename", "textDocument/references", "textDocument/rename"];

/// Whether `file` is a source of a library: the index has the items of that, and nothing of where its code uses them.
pub(super) fn is_of_library(ws: &WorkspaceIndex, file: &str) -> bool {
    let units = ws.resolved_reader_file_ids(file);
    if !units.is_empty() {
        return units.iter().all(|&(unit, _)| ws.is_reader_external(unit));
    }
    is_cached_source(Path::new(file)) || crate_around(ws, file).is_some_and(|unit| ws.is_reader_external(unit))
}

/// The crate that `file` is in by its folder: one that it leaves out is in no list of files.
fn crate_around(ws: &WorkspaceIndex, file: &str) -> Option<usize> {
    closest_folder((0..ws.crate_count()).map(|unit| ws.source_root_at(unit)), &canonicalize_cached(Path::new(file)))
}

/// Whether `file` is a source of one of the crates of `ws`.
pub(super) fn has_source(ws: &WorkspaceIndex, file: &str) -> bool {
    !ws.resolved_reader_file_ids(file).is_empty() || crate_around(ws, file).is_some()
}

/// The document that `msg` asks about.
fn asked_uri(msg: &Value) -> Option<&str> {
    let params = &msg["params"];
    [&params["textDocument"], &params["item"], &params["data"]].into_iter().find_map(|document| document["uri"].as_str())
}

/// The files that `msg` names: the client has their documents, also where the files are gone.
fn asked_files(msg: &Value) -> Vec<String> {
    let params = &msg["params"];
    let mut files: Vec<String> = asked_uri(msg).or_else(|| params["uri"].as_str()).map(uri_to_path).into_iter().collect();
    match msg["method"].as_str() {
        Some("completionItem/resolve") => files.extend(item_decl(params).map(|(file, _)| file)),
        Some("workspace/executeCommand") => files_in(&params["arguments"], &mut files),
        _ => {}
    }
    files
}

/// The files that the edits in `value` are for.
fn files_in(value: &Value, files: &mut Vec<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|item| files_in(item, files)),
        Value::Object(object) => {
            files.extend(object.get("uri").and_then(Value::as_str).map(uri_to_path));
            files.extend(object.get("changes").and_then(Value::as_object).into_iter().flat_map(|changes| changes.keys()).map(|uri| uri_to_path(uri)));
            object.values().for_each(|value| files_in(value, files));
        }
        _ => {}
    }
}

/// Opens the document `uri` with `text`.
pub(super) fn open_document(uri: &str, text: &str, version: i32, mr: &MultiRootWorkspace, ov: &mut OverlayManager) {
    let file = uri_to_path(uri);
    let ws = mr.find_workspace_for_path(Path::new(&file));
    let recorded = ws.and_then(|ws| ws.compiled_hash(&file));
    ov.open_with_source_hash(uri, &file, version, text.to_string(), recorded);
    // Changed on disk since it was indexed: the buffer maps onto the index through the text it was compiled from.
    if ov.get(&file).is_some_and(|document| document.compiled_text.is_none()) {
        if let Some(indexed) = ws.zip(recorded).and_then(|(ws, hash)| ws.source_snapshot(Some(Path::new(&file)), hash)) {
            ov.advance_compiled_baseline(&file, indexed);
        }
    }
    if let Some(ws) = ws {
        super::rebase_new_file(ws, &file, ov);
    }
}

/// The files that are open for a question while no client has them open, and the open ones that are none for it.
#[derive(Default)]
pub(super) struct ClosedFiles {
    open: Vec<String>,
    /// The documents whose files are gone from disk. The client was told, or not, and did not close them.
    gone: Vec<(String, DocumentOverlay)>,
    /// Those of the last question: the next one is often about the same files.
    last: HashMap<String, DocumentOverlay>,
}

impl ClosedFiles {
    /// Takes the documents out whose files were deleted or moved, until [`Self::close`]: a question is answered as if they were closed. The one that
    /// `msg` asks about stays, as the client has it.
    pub(super) fn set_gone_aside(&mut self, msg: &Value, mr: &mut MultiRootWorkspace, ov: &mut OverlayManager) {
        if msg.get("id").is_none() {
            return;
        }
        let mut files = ov.gone_files();
        if !files.is_empty() {
            let asked: Vec<u64> = asked_files(msg).iter().filter_map(|file| ov.get(file)).map(|document| document.instance).collect();
            files.retain(|file| ov.get(file).is_some_and(|document| !asked.contains(&document.instance)));
        }
        mr.moves.set_gone(files.iter().map(PathBuf::from).collect());
        self.gone.extend(files.into_iter().filter_map(|file| ov.close(&file).map(|document| (file, document))));
    }

    /// Opens the file that `msg` asks about, when no client has it open and the index alone cannot answer. It stays open until
    /// [`Self::close`].
    pub(super) fn open(&mut self, msg: &Value, mr: &MultiRootWorkspace, ov: &mut OverlayManager, conv: &mut PositionConverter) {
        let method = msg["method"].as_str().unwrap_or_default();
        if !QUESTIONS.contains(&method) {
            return;
        }
        let Some(uri) = asked_uri(msg) else { return };
        let file = uri_to_path(uri);
        let Some(ws) = mr.find_workspace_for_path(Path::new(&file)).filter(|_| ov.get(&file).is_none()) else { return };
        let is_recorded = ws.compiled_hash(&file).is_some();
        // One that the index does not have yet is a new module, or none that is known.
        let is_new = !is_recorded && is_new_file(ws, &file, ov);
        // Also of one that no crate compiles.
        let is_about_uses = ABOUT_USES.contains(&method) && (is_recorded || ws.resolved_reader_file_ids(&file).is_empty() || ws.is_only_read(&file));
        let moved = match conv.on_disk(ws, &file) {
            OnDisk::Moved(moved) => Some(moved),
            OnDisk::Unknown => None,
            OnDisk::Indexed if is_new || is_about_uses || is_of_library(ws, &file) => None,
            OnDisk::Indexed => return,
        };
        self.open_file((uri, file), moved, is_new, mr, ov);
    }

    /// Opens `files` too, until [`Self::close`].
    pub(super) fn open_beside(&mut self, files: Vec<String>, mr: &MultiRootWorkspace, ov: &mut OverlayManager, conv: &mut PositionConverter) {
        for file in files {
            let Some(ws) = mr.find_workspace_for_path(Path::new(&file)) else { continue };
            let moved = if let OnDisk::Moved(moved) = conv.on_disk(ws, &file) { Some(moved) } else { None };
            let is_new = moved.is_none();
            self.open_file((&path_to_uri(&file), file.clone()), moved, is_new, mr, ov);
        }
    }

    /// `moved`: the text that it has now, beside the one that was indexed. `is_new`: the index does not have the file yet.
    fn open_file(&mut self, (uri, file): (&str, String), moved: Option<Arc<Moved>>, is_new: bool, mr: &MultiRootWorkspace, ov: &mut OverlayManager) {
        let Some(text) = moved.as_ref().map(|moved| moved.now.clone()).or_else(|| std::fs::read_to_string(&file).ok()) else { return };
        // Where the indexed text is not known, that of the last question can be of an index before.
        let is_of_index = |document: &DocumentOverlay| moved.as_ref().map_or(is_new || !document.is_dirty(), |moved| document.compiled_text.as_ref() == Some(&moved.indexed));
        match self.last.remove(&file).filter(|document| document.text == text && is_of_index(document)) {
            Some(document) => ov.insert_overlay(&file, document),
            None => open_document(uri, &text, DocumentOverlay::NOT_OPEN, mr, ov),
        }
        self.open.push(file);
    }

    pub(super) fn close(&mut self, ov: &mut OverlayManager) {
        if !self.open.is_empty() {
            self.last = self.open.drain(..).filter_map(|file| ov.close(&file).map(|document| (file, document))).collect();
        }
        for (file, document) in self.gone.drain(..) {
            ov.insert_overlay(&file, document);
        }
    }
}
