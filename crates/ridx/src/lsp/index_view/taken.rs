/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Check the final edits, including uses added for other configurations and files open in the editor.

mod imports;
mod items;
mod locals;
mod methods;

/// A derive can declare a second type even when nothing uses it.
pub(super) fn generated(ws: &WorkspaceIndex, def: &ridx_format::ResolvedDefinition<'_>, name: &str, ov: &crate::overlay::OverlayManager) -> LspResult<()> {
    let type_name = |kind| matches!(kind, DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::TyAlias | DefKind::Trait | DefKind::Mod);
    if !type_name(def.kind) || def.name == name {
        return Ok(());
    }
    let owner = def.path.rsplit_once("::").map(|(path, _)| path);
    let file = super::typed::file_of(def);
    for symbol in ws.exact_local_symbols_by_name(name) {
        // The library and its test build can record one file under different unit keys.
        if !type_name(symbol.kind) || super::typed::name_of(&symbol.resolved_path()) != file || symbol.path.rsplit_once("::").map(|(path, _)| path) != owner {
            continue;
        }
        let mut line = symbol.span.start_line();
        if let Some(doc) = ov.get(&file) {
            let Some((now, col)) = doc.map_compiled_to_live(line, symbol.span.start_col()) else { continue };
            let at = doc.line_char_col_to_byte(now, col);
            if !symbol.is_macro_expansion && !raw_names::token_at(&doc.text, at).is_some_and(|word| raw_names::is_token_of(&doc.text[word], name)) {
                continue;
            }
            line = now;
        }
        return Err(LspError::request_failed(format!("Cannot rename to {name}: the name is already taken at {file}:{line}")));
    }
    Ok(())
}

use super::found::documents_of;
use super::places::span;
use super::{conditions_around, uri_to_path, World};
use crate::lsp::error::{LspError, LspResult};
use crate::overlay::DocumentOverlay;
use ridx_format::{raw_names, DefKind, WorkspaceIndex};
use ridx_syntax::{SyntaxKind as K, SyntaxTree};
use serde_json::Value;
use std::collections::BTreeSet;

struct Rename<'a> {
    file: &'a str,
    ws: Option<&'a WorkspaceIndex>,
    open: Option<&'a DocumentOverlay>,
    before: &'a str,
    offsets: Vec<(usize, usize)>,
    tree: SyntaxTree<'a>,
    changed: BTreeSet<usize>,
    existing: BTreeSet<usize>,
}

impl Rename<'_> {
    fn indexed(&self, at: usize) -> Option<(u32, u32)> {
        let &(after, before) = self.offsets.get(self.offsets.partition_point(|&(a, _)| a <= at).checked_sub(1)?)?;
        let pos = before + (at - after);
        let prefix = self.before.get(..pos)?;
        let line = prefix.matches('\n').count() as u32 + 1;
        let col = prefix.rsplit('\n').next()?.chars().count() as u32 + 1;
        self.open.map_or(Some((line, col)), |o| o.map_live_to_compiled(line, col))
    }

    fn definition(&self, at: usize) -> Option<ridx_format::ResolvedDefinition<'_>> {
        let (line, col) = self.indexed(at)?;
        self.ws?.find_definition_at(self.file, line, col)
    }

    fn kind(&self, at: usize) -> Option<DefKind> {
        Some(self.definition(at)?.kind)
    }

    fn type_at(&self, at: usize) -> Option<&str> {
        let (line, col) = self.indexed(at)?;
        self.ws?.type_at(self.file, line, col)
    }

    fn together(&self, a: usize, b: usize) -> bool {
        if !self.tree.src.contains("cfg") {
            return true;
        }
        let conditions = |at| conditions_around(&self.tree, at, &Default::default());
        !super::setting::are_apart(&conditions(a), &conditions(b))
    }
}

/// Apply the edits in order. Keep the offsets of the inserted names separate from those already present.
/// A shorthand can add a field name and a binding in one edit.
fn apply(text: &str, edits: &Value, name: &str, offsets: &mut Vec<(usize, usize)>) -> Option<(String, BTreeSet<usize>)> {
    let mut edits: Vec<_> = edits.as_array()?.iter().filter_map(|e| Some((span(&e["range"])?, e["newText"].as_str()?))).collect();
    edits.sort_unstable();
    let mut changed = BTreeSet::new();
    let mut after = String::with_capacity(text.len());
    let mut from = 0;
    let lines: Vec<_> = std::iter::once(0).chain(text.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let byte = |(line, col): super::Place| {
        let start = *lines.get(line as usize)?;
        Some(start + super::places::byte_of(text[start..].lines().next().unwrap_or_default(), col))
    };
    for ((a, b), replacement) in edits {
        let start = byte(a)?;
        after.push_str(text.get(from..start)?);
        let at = after.len();
        if replacement.strip_prefix('\'') == Some(name) {
            changed.insert(at);
        } else if let Some(word) = raw_names::places(replacement, name).next() {
            changed.insert(at + word.start);
        }
        after.push_str(replacement);
        from = byte(b)?;
        offsets.push((after.len(), from));
    }
    after.push_str(text.get(from..)?);
    Some((after, changed))
}

pub(super) fn check(view: &mut super::IndexView, msg: &Value, answer: &Value, world: &mut World<'_>) -> LspResult<()> {
    let Some(new) = msg["params"]["newName"].as_str() else { return Ok(()) };
    let name = raw_names::of_token(new.trim_start_matches('\''));
    if name == "_" {
        return Err(LspError::request_failed("Cannot rename to `_`: a lone underscore is not an identifier".to_owned()));
    }
    if name.is_empty() {
        return Ok(());
    }
    let asked = super::Asked::of(msg);
    let text = super::uses::text_of(&asked, world);
    let word = asked.at.and_then(|at| raw_names::token_at(&text, super::byte_at(&text, at)));
    if word.is_some_and(|word| raw_names::of_token(&text[word]) == name) {
        return Ok(());
    }
    methods::check(view, &asked, &text, name, world)?;
    imports::check(view, &asked, &text, name, answer, world)?;
    for (uri, edits) in documents_of(answer) {
        let file = uri_to_path(uri);
        let open = world.ov.get(&file);
        let disk;
        let text = match open {
            Some(doc) => &doc.text,
            None => {
                let Some(text) = world.conv.text_of(&file) else { continue };
                disk = text;
                &disk
            }
        };
        if !text.contains(name) || (raw_names::places(text, name).next().is_none() && !text.contains(&format!("'{name}"))) {
            continue;
        }
        let mut offsets = vec![(0, 0)];
        let Some((after, changed)) = apply(text, edits, name, &mut offsets) else { continue };
        let lifetime = changed.first().is_some_and(|&at| after[at..].starts_with('\''));
        let tree = ridx_syntax::parse(&after);
        let existing: BTreeSet<_> = tree
            .tokens
            .iter()
            .filter(|t| {
                let token = t.text(&after);
                token.starts_with('\'') == lifetime && raw_names::of_token(token.trim_start_matches('\'')) == name && !changed.contains(&(t.start as usize))
            })
            .map(|t| t.start as usize)
            .collect();
        if changed.is_empty() || existing.is_empty() {
            continue;
        }
        let ws = world.mr.find_workspace_for_path(std::path::Path::new(&file));
        let rename = Rename { file: &file, ws, open, before: text, offsets, tree, changed, existing };
        if let Some(at) = items::conflict(&rename).or_else(|| locals::capture(&rename, uri, &file)) {
            let line = after[..at].matches('\n').count() + 1;
            return Err(LspError::request_failed(format!("Cannot rename to {new}: the name is already taken at {file}:{line}")));
        }
    }
    Ok(())
}
