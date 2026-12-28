/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Both ends of an impl have definitions. A short name only narrows the search.

use super::calls::item_of;
use super::places::{place, place_at, range};
use super::target::Item;
use super::typed::{file_of, Texts};
use super::uses::{text_of, uri_of};
use super::without_index::item_at;
use super::{byte_at, byte_of_place, edited, of_index, Asked, Handler, IndexView, Items, World};
use crate::lsp::error::LspResult;
use crate::lsp::hierarchy::impl_table::{get_or_build_impl_table, ImplTable};
use crate::lsp::navigation::declared::header_of;
use crate::lsp::position_converter::{Moved, PositionConverter};
use crate::lsp::protocol::lsp_symbol_kind;
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use ridx_syntax::SyntaxKind as K;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};

fn is_type(kind: DefKind) -> bool {
    matches!(kind, DefKind::Trait | DefKind::Struct | DefKind::Enum | DefKind::TyAlias | DefKind::Union)
}

fn show(item: Item<'_>, texts: &Texts<'_>, conv: &mut PositionConverter, disk: &mut PositionConverter) -> Option<Value> {
    match item {
        Ok(def) if is_type(def.kind) => item_of(&def, texts, (conv, disk)),
        Ok(_) => None,
        Err(location) => {
            let file = location.file.to_str()?;
            let text = texts.text_now(file)?;
            let name = raw_names::token_at(&text, byte_of_place(&text, &location))?;
            let span = range(place_at(&text, name.start), place_at(&text, name.end));
            let kind = texts.new_at(location.clone()).kind;
            is_type(kind)
                .then(|| json!({"name": raw_names::of_token(&text[name]), "kind": lsp_symbol_kind(kind), "uri":uri_of(file,texts.now), "range":span, "selectionRange":span}))
        }
    }
}

fn same(a: &ResolvedDefinition<'_>, b: &ResolvedDefinition<'_>) -> bool {
    (a.kind, a.start_line, a.start_col) == (b.kind, b.start_line, b.start_col) && file_of(a) == file_of(b)
}

/// Some shards have references but no impl definitions. Resolve both names in the unit of the header.
fn from_references<'a>(texts: &Texts<'a>, table: &ImplTable, def: &ResolvedDefinition<'_>, up: bool, mut add: impl FnMut(Item<'a>)) {
    let ws = texts.ws;
    for usage in ws.find_references(def.path) {
        let path = usage.resolved_path();
        let Some(file) = path.to_str() else { continue };
        if texts.files.contains_key(file) || table.file_ids.contains_key(file) {
            continue;
        }
        let (Some(tr), Some(ty)) = table.get_or_parse_fallback_line(file, usage.span.start_line(), (None, None)) else { continue };
        let header = format!("<{ty} as {tr}>");
        for (unit, _) in ws.resolved_reader_file_ids(file) {
            let Some((ty, tr)) = ws.impl_ends(unit, &header) else { continue };
            let (this, other) = if up { (ty, tr) } else { (tr, ty) };
            if same(&this, def) {
                add(Ok(other));
            }
        }
    }
}

/// An edit can change either end of a multiline header while leaving the first line intact.
fn changed_headers(moved: &Moved) -> HashSet<u32> {
    let tree = ridx_syntax::parse(&moved.indexed);
    let mut changed = HashSet::new();
    for node in tree.descendants(tree.root()).filter(|&node| tree.kind(node) == K::Impl) {
        let start = place_at(tree.src, tree.range(node).start).0;
        let body = tree.child(node, K::ItemList).unwrap_or(node);
        let end = place_at(tree.src, tree.range(body).start).0;
        let kept = moved.line_now(start).is_some_and(|first| (start..=end).all(|line| moved.line_now(line) == Some(first + (line - start))));
        if !kept {
            changed.extend(start + 1..=end + 1);
        }
    }
    changed
}

impl IndexView {
    pub(super) fn prepare_type(&mut self, msg: &Value, mut world: World<'_>, handler: &Handler<'_>) -> LspResult<Value> {
        let Items { value, files, .. } = self.items_and_files(msg, World { mr: world.mr, ov: &mut *world.ov, conv: &mut *world.conv }, handler);
        let (known, asked) = (value?, Asked::of(msg));
        if files.is_empty() || !known.as_array().is_some_and(Vec::is_empty) {
            return Ok(known);
        }
        let Some((ws, at)) = world.mr.doc_ws(msg).zip(asked.at) else { return Ok(known) };
        let text = text_of(&asked, &mut world);
        let texts = Texts { ws, now: world.ov, files: &files };
        let item = item_at(&asked, (at, &text, byte_at(&text, at)), &texts, false);
        let shown = item.and_then(|item| show(item, &texts, &mut of_index(&files), world.conv));
        Ok(Vec::from_iter(shown).into())
    }

    pub(super) fn related(&mut self, msg: &Value, mut world: World<'_>, up: bool, handler: &Handler<'_>) -> LspResult<Value> {
        let item = &msg["params"]["item"];
        let Some((ws, at)) = world.mr.item_ws(msg).zip(place(&item["selectionRange"]["start"])) else {
            return self.items(msg, world, handler);
        };
        let mut files = edited(world.mr, world.ov);
        let changed = self.sources.changed(ws, world.conv);
        files.extend(changed.moved.iter().filter(|(file, _)| world.ov.get(file).is_none()).cloned());
        let asked = Asked::of(msg);
        let text = text_of(&asked, &mut world);
        let texts = Texts { ws, now: world.ov, files: &files };
        let byte = byte_at(&text, at);
        let Some(token) = raw_names::token_at(&text, byte) else { return Ok(json!([])) };
        if item["name"] != raw_names::of_token(&text[token]) {
            return Ok(json!([]));
        }
        let target = if files.contains_key(&asked.file) {
            item_at(&asked, (at, &text, byte), &texts, false)
        } else {
            let col = world.conv.utf16_col_to_char_col(&asked.file, at.0 + 1, at.1);
            ws.find_definition_at(&asked.file, at.0 + 1, col).map(Ok)
        };
        let Some(target) = target else {
            return Ok(json!([]));
        };
        let mut results = BTreeMap::new();
        let mut conv = of_index(&files);
        let mut add = |other| {
            if let Some(value) = show(other, &texts, &mut conv, world.conv) {
                let key = (value["uri"].as_str().unwrap_or_default().to_owned(), place(&value["selectionRange"]["start"]));
                results.insert(key, value);
            }
        };
        if let Ok(def) = &target {
            if !is_type(def.kind) || up == (def.kind == DefKind::Trait) {
                return Ok(json!([]));
            }
            let table = get_or_build_impl_table(ws);
            from_references(&texts, &table, def, up, &mut add);
            let by_name = if up { &table.by_target_short } else { &table.by_trait_short };
            let mut headers = BTreeMap::new();
            for &idx in by_name.get(def.name).into_iter().flatten() {
                let imp = &table.impls[idx as usize];
                let file = &table.files[imp.file_id as usize];
                if let Some(moved) = files.get(file.to_string_lossy().as_ref()) {
                    if moved.line_now(imp.line.saturating_sub(1)).is_none() || headers.entry(imp.file_id).or_insert_with(|| changed_headers(moved)).contains(&imp.line) {
                        continue;
                    }
                }
                let (unit, offset) = table.origins[idx as usize];
                let path = ws.readers()[unit as usize].get_str(offset);
                let Some((ty, tr)) = ws.impl_ends(unit as usize, path) else { continue };
                let (this, other) = if up { (ty, tr) } else { (tr, ty) };
                if same(&this, def) {
                    add(Ok(other));
                }
            }
        }
        for (file, moved) in &files {
            let text = &moved.now;
            if !text.contains("impl") {
                continue;
            }
            let tree = ridx_syntax::parse(text);
            for node in tree.descendants(tree.root()).filter(|&node| tree.kind(node) == K::Impl) {
                let Some((ty, Some(tr))) = header_of(&tree, node) else { continue };
                let (this, other) = if up { (ty, tr) } else { (tr, ty) };
                let matches = match (texts.target_at(file, text, this.start), &target) {
                    (Some(Ok(a)), Ok(b)) => same(&a, b),
                    (Some(Err(a)), Err(b)) => (&a.file, a.line, a.col) == (&b.file, b.line, b.col),
                    _ => false,
                };
                if let Some(end) = matches.then(|| texts.target_at(file, text, other.start)).flatten() {
                    add(end);
                }
            }
        }
        Ok(Value::Array(results.into_values().collect()))
    }
}
