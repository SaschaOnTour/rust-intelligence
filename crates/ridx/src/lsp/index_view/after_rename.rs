/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A rename can change every spelling that leads to a method without changing its receiver.
//! Use the compiler's choice only while the texts are exactly the edits we returned.

use super::closed::{id_of, IndexId};
use super::places::{byte_of, place, position, span, Place};
use super::uses::text_of;
use super::{byte_at, edited, of_index, Asked, Files, Handler, IndexView, World};
use crate::lsp::position_converter::Moved;
use crate::lsp::protocol::uri_to_path;
use ridx_format::{raw_names, DefKind};
use serde_json::Value;
use std::collections::BTreeMap;

type Lines = BTreeMap<u32, Vec<u32>>;

pub(super) struct Rename {
    index: IndexId,
    old: String,
    new: String,
    starts: BTreeMap<String, Lines>,
}

impl Rename {
    pub(super) fn of(msg: &Value, answer: &Value, world: &mut World<'_>) -> Option<Self> {
        let index = id_of(world.mr.doc_ws(msg)?);
        let asked = Asked::of(msg);
        let text = text_of(&asked, world);
        let old = &text[raw_names::token_at(&text, byte_at(&text, asked.at?))?];
        let new = msg["params"]["newName"].as_str()?;
        if old == new || new.is_empty() || new.contains(['\r', '\n']) || answer.get("documentChanges").is_some() || old.starts_with("r#") || new.starts_with("r#") {
            return None;
        }
        let mut starts = BTreeMap::new();
        for (uri, edits) in answer["changes"].as_object()? {
            let mut lines = Lines::new();
            for edit in edits.as_array()? {
                let ((line, col), (end, to)) = span(&edit["range"])?;
                if edit["newText"] != new || line != end || to.checked_sub(col)? != old.encode_utf16().count() as u32 {
                    return None;
                }
                lines.entry(line).or_default().push(col);
            }
            for columns in lines.values_mut() {
                columns.sort_unstable();
            }
            starts.insert(uri_to_path(uri), lines);
        }
        Some(Self { index, old: old.into(), new: new.into(), starts })
    }

    fn matches(&self, file: &str, moved: &Moved) -> bool {
        let Some(lines) = self.starts.get(file) else { return false };
        if moved.is_unindexed {
            return false;
        }
        let mut rest = moved.now.as_str();
        let mut edits = lines.iter().peekable();
        for (line, text) in moved.indexed.split_inclusive('\n').enumerate() {
            let mut from = 0;
            if let Some((_, cols)) = edits.next_if(|(n, _)| **n == line as u32) {
                for &col in cols {
                    let at = byte_of(text, col);
                    if from > at || !text[at..].starts_with(&self.old) {
                        return false;
                    }
                    let Some(after) = rest.strip_prefix(&text[from..at]).and_then(|s| s.strip_prefix(&self.new)) else { return false };
                    rest = after;
                    from = at + self.old.len();
                }
            }
            let Some(after) = rest.strip_prefix(&text[from..]) else { return false };
            rest = after;
        }
        rest.is_empty() && edits.next().is_none()
    }

    /// Move a UTF-16 position in either direction. Inside a renamed token its first column suffices.
    fn shift(&self, file: &str, (line, col): Place, forward: bool) -> (Place, bool) {
        let Some(columns) = self.starts.get(file).and_then(|lines| lines.get(&line)) else { return ((line, col), false) };
        let old = self.old.encode_utf16().count() as i64;
        let new = self.new.encode_utf16().count() as i64;
        let mut delta = 0;
        for &at in columns {
            let (start, width) = if forward { (i64::from(at), old) } else { (i64::from(at) + delta, new) };
            if i64::from(col) < start {
                break;
            }
            if i64::from(col) < start + width {
                return ((line, if forward { (i64::from(at) + delta) as u32 } else { at }), true);
            }
            delta += new - old;
        }
        ((line, (i64::from(col) + if forward { delta } else { -delta }) as u32), false)
    }

    fn translate(&self, value: &mut Value, file: &str, forward: bool) {
        if let Some(at) = place(value) {
            *value = position(self.shift(file, at, forward).0);
            return;
        }
        let own = value.get("uri").or_else(|| value.get("from")?.get("uri")).and_then(Value::as_str).map(uri_to_path);
        let file = own.as_deref().unwrap_or(file);
        if let Some(object) = value.as_object_mut() {
            if let Some(at) = object.get("selectionRange").and_then(span).map(|s| s.0) {
                if self.shift(file, at, forward).1 {
                    let name = if forward { &self.new } else { &self.old };
                    object.insert("name".into(), Value::String(name.clone()));
                    object.remove("detail");
                }
            }
            for child in object.values_mut() {
                self.translate(child, file, forward);
            }
        } else if let Some(rows) = value.as_array_mut() {
            for row in rows {
                self.translate(row, file, forward);
            }
        }
    }
}

impl IndexView {
    pub(super) fn after_rename(&mut self, msg: &Value, world: &mut World<'_>, handler: &Handler<'_>) -> Option<Value> {
        let rename = self.rename.as_ref()?;
        let asked = Asked::of(msg);
        let ws = world.mr.doc_ws(msg).or_else(|| world.mr.item_ws(msg))?;
        if id_of(ws) != rename.index || !rename.starts.contains_key(&asked.file) {
            return None;
        }
        let mut files: Files = edited(world.mr, world.ov);
        let changed = self.sources.changed(ws, world.conv);
        if changed.files().any(|file| !rename.starts.contains_key(file)) || !changed.targets.is_empty() {
            return None;
        }
        files.extend(changed.moved.iter().filter(|(file, _)| world.ov.get(file).is_none()).cloned());
        if files.len() != rename.starts.len() || !files.iter().all(|(file, moved)| rename.matches(file, moved)) {
            return None;
        }
        let mut question = msg.clone();
        rename.translate(&mut question["params"], &asked.file, false);
        if let Some((line, col)) = place(&question["params"]["position"]) {
            let line = line.checked_add(1)?;
            let col = of_index(&files).utf16_col_to_char_col(&asked.file, line, col);
            let def = ws.find_definition_at(&asked.file, line, col)?;
            if def.kind != DefKind::AssocFn {
                return None;
            }
            // Unexpanded bodies need the regular search in the texts.
            if msg["method"] == "textDocument/references" && !self.in_macros.files(ws, def.name, world.conv).is_empty() {
                return None;
            }
        } else if question["params"]["item"]["kind"] != 6 {
            return None;
        }
        let answer = self.ask(&question, files, world, handler);
        let rename = self.rename.as_ref()?;
        if answer.files.len() != rename.starts.len() {
            return None;
        }
        let mut value = answer.value.ok()?;
        if value.as_array()?.is_empty() {
            return None;
        }
        rename.translate(&mut value, &asked.file, true);
        Some(value)
    }
}
