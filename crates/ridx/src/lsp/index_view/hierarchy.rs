/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Resolve the declaration on each side of an impl. A short name only narrows the search.

use super::calls::item_of;
use super::places::{place, place_at, range};
use super::target::Item;
use super::typed::{file_of, Texts};
use super::uses::{text_of, uri_of};
use super::without_index::item_at;
use super::{byte_at, byte_of_place, edited, of_index, Asked, Handler, IndexView, Items, World};
use crate::lsp::error::LspResult;
use crate::lsp::hierarchy::impl_table::{get_or_build_impl_table, ImplTable};
use crate::lsp::navigation::declared::{header_of, trait_in_header};
use crate::lsp::navigation::impl_line::self_type_of;
use crate::lsp::position_converter::{Moved, PositionConverter};
use crate::lsp::protocol::lsp_symbol_kind;
use ridx_format::{raw_names, DefKind, ResolvedDefinition, WorkspaceIndex};
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree};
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
fn from_references<'a>(texts: &Texts<'a>, table: &ImplTable, def: &ResolvedDefinition<'_>, up: bool, item: &Value, mut add: impl FnMut(Item<'a>)) -> Vec<Value> {
    let mut sites = Vec::new();
    let mut written = BTreeMap::new();
    let ws = texts.ws;
    let by_name = if up { &table.by_target_short } else { &table.by_trait_short };
    let recorded: HashSet<_> = by_name
        .get(def.name)
        .into_iter()
        .flatten()
        .map(|&idx| {
            let imp = &table.impls[idx as usize];
            (imp.file_id, imp.line)
        })
        .collect();
    for usage in ws.find_references(def.path) {
        let path = usage.resolved_path();
        let Some(file) = path.to_str() else { continue };
        if texts.files.contains_key(file) {
            continue;
        }
        if table.file_ids.get(file).is_some_and(|id| recorded.contains(&(*id, usage.span.start_line()))) {
            continue;
        }
        let line = usage.span.start_line();
        if table.get_or_parse_fallback_line(file, line, (None, None)).0.is_none() {
            continue;
        }
        let Some((text, headers)) = written.entry(path.clone()).or_insert_with(|| {
            let text = texts.text_now(file)?;
            let headers = written_types(&text, &uri_of(file, texts.now), item);
            Some((text, headers))
        }) else {
            continue;
        };
        let Some(header) = headers.get(&line.saturating_sub(1)) else { continue };
        let units = ws.resolved_reader_file_ids(file);
        let (this, other) = if up { (header.ty, Some(header.tr)) } else { (Some(header.tr), header.ty) };
        for unit in &units {
            // A shared header can resolve to a different pair in each crate.
            let resolve = |at| {
                let (line, col) = super::visibilities::line_and_col(text, at);
                let mut found = ws.resolve_definitions_in(std::slice::from_ref(unit), file, &[(line + 1, col)]);
                found.pop()?.map(Ok).or_else(|| if units.len() == 1 { texts.target_at(file, text, at) } else { None })
            };
            if !matches!(this.and_then(resolve), Some(Ok(ref d)) if same(d, def)) {
                continue;
            }
            if let Some(end) = other.and_then(resolve) {
                add(end);
            } else if !up {
                sites.push(header.value.clone());
            }
        }
    }
    sites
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

fn parameter(tree: &SyntaxTree<'_>, node: NodeId, ty: &str) -> bool {
    let Some(generics) = tree.child(node, K::GenericParamList) else { return false };
    tree.children(generics).filter(|&n| tree.kind(n) == K::TypeParam).filter_map(|n| tree.child(n, K::Name)).any(|n| &tree.src[tree.range(n)] == ty)
}

fn site(tree: &SyntaxTree<'_>, node: NodeId, uri: &str, parent: &Value, text: &str, base: usize) -> Option<Value> {
    let ty = self_type_of(tree, node)?;
    let span = range(place_at(text, base + ty.start), place_at(text, base + ty.end));
    Some(json!({"name":&tree.src[ty],"kind":23,"uri":uri,"range":span,"selectionRange":span,"data":{"implSite":true,"parent":parent}}))
}

fn nominal(tree: &SyntaxTree<'_>, node: NodeId) -> Option<usize> {
    // Only a path names the self type. The Foo in [Foo] names its element.
    let mut outer = tree.children(node).filter(|&n| tree.kind(n).is_type()).last()?;
    while tree.kind(outer) == K::ParenType {
        outer = tree.children(outer).find(|&n| tree.kind(n).is_type())?;
    }
    if tree.kind(outer) != K::PathType {
        return None;
    }
    let (ty, _) = header_of(tree, node)?;
    (!parameter(tree, node, &tree.src[ty.clone()])).then_some(ty.start)
}

#[derive(Clone)]
struct Header {
    ty: Option<usize>,
    tr: usize,
    value: Value,
}

/// Compiler anchors can be on any line of the header.
fn written_types(text: &str, uri: &str, parent: &Value) -> BTreeMap<u32, Header> {
    let tree = ridx_syntax::parse(text);
    let mut all = BTreeMap::new();
    let mut collect = |tree: &SyntaxTree<'_>, base| {
        for node in tree.descendants(tree.root()).filter(|&node| tree.kind(node) == K::Impl) {
            let Some(value) = site(tree, node, uri, parent, text, base) else { continue };
            let Some(tr) = trait_in_header(tree, node) else { continue };
            let header = Header { ty: nominal(tree, node).map(|at| base + at), tr: base + tr.start, value };
            let start = place_at(text, base + tree.range(node).start).0;
            let end = tree.child(node, K::ItemList).map_or(start, |body| place_at(text, base + tree.range(body).start).0);
            for line in start..=end {
                all.insert(line, header.clone());
            }
        }
    };
    collect(&tree, 0);
    // Tokio's cfg_net! takes whole items. Only an indexed impl can select a site here.
    for call in tree.descendants(tree.root()).filter(|&node| tree.kind(node) == K::MacroCall) {
        let Some(tokens) = tree.child(call, K::TokenTree) else { continue };
        let bytes = tree.range(tokens);
        let Some(inner) = text.get(bytes.start + 1..bytes.end.saturating_sub(1)).filter(|s| s.contains("impl")) else { continue };
        collect(&ridx_syntax::parse(inner), bytes.start + 1);
    }
    all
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
        if item["data"]["implSite"] == true {
            return Ok(if up && item["data"]["parent"]["kind"] == 11 { json!([item["data"]["parent"]]) } else { json!([]) });
        }
        let Some((ws, at)) = world.mr.item_ws(msg).zip(place(&item["selectionRange"]["start"])) else {
            return self.items(msg, world, handler);
        };
        let mut files = edited(world.mr, world.ov);
        let changed = self.sources.changed(ws, world.conv);
        files.extend(changed.moved.iter().filter(|(file, _)| world.ov.get(file).is_none()).cloned());
        let asked = Asked::of(msg);
        let text = text_of(&asked, &mut world);
        if ws.resolved_reader_file_ids(&asked.file).is_empty() {
            files.entry(asked.file.clone()).or_insert_with(|| std::sync::Arc::new(Moved::unindexed(text.clone())));
        }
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
        let mut sites = Vec::new();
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
            sites.extend(from_references(&texts, &table, def, up, item, &mut add));
            let by_name = if up { &table.by_target_short } else { &table.by_trait_short };
            let mut headers = BTreeMap::new();
            let mut sources = BTreeMap::new();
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
                if (up && !ty.as_ref().is_some_and(|ty| same(ty, def))) || (!up && !same(&tr, def)) {
                    continue;
                }
                if ty.is_none() || WorkspaceIndex::impl_paths(path).is_some_and(|(name, _)| !name.contains("::")) {
                    let Some(file) = file.to_str() else { continue };
                    let mut line = imp.line.saturating_sub(1);
                    if let Some(moved) = files.get(file) {
                        let Some(now) = moved.line_now(line) else { continue };
                        line = now;
                    }
                    let written =
                        sources.entry(imp.file_id).or_insert_with(|| texts.text_now(file).map(|text| written_types(&text, &uri_of(file, texts.now), item)).unwrap_or_default());
                    if let Some(header) = written.get(&line) {
                        if header.ty.is_none() || ty.is_none() {
                            if !up {
                                sites.push(header.value.clone());
                            }
                            continue;
                        }
                    }
                }
                if up {
                    add(Ok(tr));
                } else if let Some(ty) = ty {
                    add(Ok(ty));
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
                let Some(tr) = trait_in_header(&tree, node) else { continue };
                let ty = nominal(&tree, node);
                let (this, other) = if up { (ty, Some(tr.start)) } else { (Some(tr.start), ty) };
                let Some(this) = this else { continue };
                let resolve = |at| if moved.is_unindexed { texts.named_at(file, text, at) } else { texts.target_at(file, text, at) };
                let matches = match (resolve(this), &target) {
                    (Some(Ok(a)), Ok(b)) => same(&a, b),
                    (Some(Err(a)), Err(b)) => (&a.file, a.line, a.col) == (&b.file, b.line, b.col),
                    _ => false,
                };
                if matches {
                    if let Some(end) = other.and_then(resolve) {
                        add(end);
                    } else if !up {
                        sites.extend(site(&tree, node, &uri_of(file, texts.now), item, text, 0));
                    }
                }
            }
        }
        for site in sites {
            results.insert((site["uri"].as_str().unwrap_or_default().to_owned(), place(&site["selectionRange"]["start"])), site);
        }
        Ok(Value::Array(results.into_values().collect()))
    }
}
