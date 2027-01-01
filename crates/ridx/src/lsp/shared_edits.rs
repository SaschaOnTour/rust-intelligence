/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A second workspace can call an item that the first workspace would delete, or build a
//! struct with fields that only the first workspace would rename.

use super::editing::action_assists::{KIND_CONV_NAMED_STRUCT, KIND_CONV_TUPLE_STRUCT};
use super::editing::{collect_actions, handle_code_action_resolve, safe_delete};
use super::error::{LspError, LspResult};
use super::protocol::{uri_to_path, PositionConverter};
use super::MultiRootWorkspace;
use crate::overlay::OverlayManager;
use serde_json::{json, Value};
use std::path::Path;

pub(super) fn delete(msg: &Value, mr: &MultiRootWorkspace, ov: &OverlayManager, conv: &mut PositionConverter) -> Value {
    let ws = mr.doc_ws(msg);
    let result = safe_delete::handle_safe_delete(msg, ws, ov, conv);
    if result.get("edit").is_none() || mr.len() < 2 && !mr.has_unloaded() {
        return result;
    }
    let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
    let file = ridx_format::canonicalize_cached(Path::new(&uri_to_path(uri)));
    if mr.missing_owner(&[file.clone()].into(), ov).is_some() {
        return json!({"refused": true, "reason": "staleIndex", "remainingUses": []});
    }
    for (_, _, owner) in mr.owners(&file) {
        if ws.is_some_and(|first| std::ptr::eq(first, owner)) {
            continue;
        }
        let other = safe_delete::check_uses(msg, Some(owner), ov, conv);
        if other.get("edit").is_none() {
            return other;
        }
        if other != result {
            return json!({"refused": true, "reason": "staleIndex", "remainingUses": []});
        }
    }
    result
}

fn conversion(action: &Value) -> bool {
    matches!(action["data"]["kind"].as_str(), Some(KIND_CONV_NAMED_STRUCT | KIND_CONV_TUPLE_STRUCT))
}

fn shared(action: &Value, mr: &MultiRootWorkspace, ov: &OverlayManager) -> bool {
    if mr.len() < 2 && !mr.has_unloaded() {
        return false;
    }
    let edit = &action["edit"];
    let changes = edit["changes"].as_object().into_iter().flat_map(|m| m.keys().map(String::as_str));
    let docs = edit["documentChanges"].as_array().into_iter().flatten().filter_map(|d| d["textDocument"]["uri"].as_str());
    let files: std::collections::BTreeSet<_> =
        action["data"]["uri"].as_str().into_iter().chain(changes).chain(docs).map(|u| ridx_format::canonicalize_cached(Path::new(&uri_to_path(u)))).collect();
    files.iter().any(|file| mr.owners(file).nth(1).is_some()) || mr.missing_owner(&files, ov).is_some()
}

pub(super) fn actions(msg: &Value, mr: &MultiRootWorkspace, ov: &OverlayManager, defer: bool) -> LspResult<Value> {
    collect_actions(msg, mr.doc_ws(msg), ov, defer, |action| !conversion(action) || !shared(action, mr, ov))
}

pub(super) fn resolve(msg: &Value, mr: &MultiRootWorkspace, ov: &OverlayManager) -> LspResult<Value> {
    let action = handle_code_action_resolve(msg, mr.resolve_code_action_ws(msg), ov)?;
    if conversion(&msg["params"]) && shared(&action, mr, ov) {
        return Err(LspError::request_failed("Cannot convert a struct shared by several workspaces".to_string()));
    }
    Ok(action)
}
