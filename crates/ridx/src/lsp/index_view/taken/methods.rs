/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Inherent methods of a type may be declared in several files, with a different import of the type in each.

use super::super::{byte_at, edited, givers::place_in, setting::are_apart, typed::file_of, typed::Texts, without_index::item_at, Asked, World};
use super::{conditions_around, K};
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::navigation::declared::header_of;
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use ridx_syntax::{use_leaves, NodeId, SyntaxTree};
use std::collections::BTreeSet;
use std::path::Path;

/// The type named by an inherent impl and any concrete type arguments in the header.
fn owner<'a>(texts: &Texts<'a>, file: &str, tree: &SyntaxTree<'_>, at: usize) -> Option<(ResolvedDefinition<'a>, Vec<Argument>)> {
    let text = tree.src;
    let ident = tree.covering(at);
    if tree.kind(ident) != K::Name {
        return None;
    }
    let method = tree.parent(ident).filter(|&node| matches!(tree.kind(node), K::Fn | K::Const | K::TypeAlias))?;
    let imp = tree.parent(tree.parent(method)?).filter(|&node| tree.kind(node) == K::Impl)?;
    let (name, of_trait) = header_of(tree, imp)?;
    if of_trait.is_some() {
        return None;
    }
    let mut args = arguments(tree, imp)?;
    let at = place_in(text, name.start);
    let asked = Asked { uri: String::new(), file: file.to_string(), at: Some(at) };
    let def = item_at(&asked, (at, text, name.start), texts, false)?.ok()?;
    if matches!(def.kind, DefKind::Struct | DefKind::Enum | DefKind::Union) {
        fill_defaults(texts, &def, &mut args);
    }
    Some((def, args))
}

/// S<u8> and S<u8, bool> denote the same type for S<T, U = bool>.
fn fill_defaults(texts: &Texts<'_>, def: &ResolvedDefinition<'_>, args: &mut Vec<Argument>) {
    let Some(place) = texts.on_kept_line(def).or_else(|| texts.place_now(def)) else { return };
    let Some(src) = texts.text_now(&file_of(def)) else { return };
    let t = ridx_syntax::parse(&src);
    let pos = super::super::byte_of_place(&src, &place);
    let Some(params) = t.parent(t.covering(pos)).and_then(|n| t.child(n, K::GenericParamList)) else { return };
    for param in t.children(params).skip(args.len()) {
        if let Some((_, default)) = t.text(param).split_once('=') {
            args.push(Argument::Named(default.split_whitespace().collect(), Vec::new()));
        }
    }
}

/// A parameter can match any type, even inside a type argument such as Vec<T>.
enum Argument {
    Parameter,
    Named(String, Vec<Argument>),
}

fn argument(tree: &SyntaxTree<'_>, node: NodeId, params: &[&str]) -> Argument {
    let text = tree.text(node).trim();
    if params.contains(&text) {
        return Argument::Parameter;
    }
    if let Some(inner) = tree.children(node).find(|&n| tree.kind(n) == K::RefType).or_else(|| (tree.kind(node) == K::RefType).then_some(node)) {
        if let Some(value) = tree.children(inner).find(|&n| tree.kind(n).is_type()) {
            let head = if tree.text(inner).starts_with("&mut ") { "&mut" } else { "&" };
            return Argument::Named(head.into(), vec![argument(tree, value, params)]);
        }
    }
    let Some(list) = tree.descendants(node).find(|&n| tree.kind(n) == K::GenericArgList) else {
        let imports = tree.ancestors(node).find(|&n| matches!(tree.kind(n), K::ItemList | K::BlockExpr | K::SourceFile));
        for import in imports.into_iter().flat_map(|list| tree.children(list)).filter(|&n| tree.kind(n) == K::Use) {
            for leaf in use_leaves(tree, import) {
                if leaf.alias.is_some_and(|alias| &tree.src[alias] == text) {
                    if let Some(last) = leaf.path.last() {
                        return Argument::Named(tree.src[last.clone()].to_string(), Vec::new());
                    }
                }
            }
        }
        return Argument::Named(text.split_whitespace().collect(), Vec::new());
    };
    let head = tree.src[tree.range(node).start..tree.range(list).start].split_whitespace().collect();
    Argument::Named(head, tree.children(list).map(|arg| argument(tree, arg, params)).collect())
}

fn arguments(tree: &SyntaxTree<'_>, imp: NodeId) -> Option<Vec<Argument>> {
    let ty = tree.children(imp).filter(|&n| tree.kind(n).is_type()).last()?;
    let generic = tree.child(imp, K::GenericParamList);
    let params = generic.into_iter().flat_map(|list| tree.children(list)).filter_map(|p| tree.child(p, K::Name)).map(|n| tree.text(n)).collect::<Vec<_>>();
    let list = tree.descendants(ty).find(|&n| tree.kind(n) == K::GenericArgList);
    Some(list.into_iter().flat_map(|list| tree.children(list)).map(|arg| argument(tree, arg, &params)).collect())
}

fn overlap(a: &[Argument], b: &[Argument]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| match (x, y) {
            (Argument::Named(a, xs), Argument::Named(b, ys)) => a == b && overlap(xs, ys),
            _ => true,
        })
}

pub(super) fn same_type(tree: &SyntaxTree<'_>, a: NodeId, b: NodeId) -> bool {
    let header = |imp| {
        let ty = tree.children(imp).filter(|&n| tree.kind(n).is_type()).last()?;
        let name = header_of(tree, imp)?.0;
        let mut scopes = tree.ancestors(imp).filter(|&n| matches!(tree.kind(n), K::Module | K::BlockExpr));
        let mut path = tree.src[tree.range(ty).start..name.end].trim_start_matches("self::");
        while let Some(rest) = path.strip_prefix("super::") {
            if tree.kind(scopes.next()?) != K::Module {
                return None;
            }
            path = rest;
        }
        Some(((scopes.next(), path), arguments(tree, imp)?))
    };
    header(a).zip(header(b)).is_some_and(|((x, xa), (y, ya))| x == y && overlap(&xa, &ya))
}

fn associated(kind: DefKind) -> bool {
    matches!(kind, DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy)
}

fn takes(args: &[Argument], ty: &str) -> bool {
    if args.is_empty() || !ty.contains('<') {
        return true;
    }
    let src = format!("type Receiver = {ty};");
    let t = ridx_syntax::parse(&src);
    let Some(list) = t.descendants(t.root()).find(|&n| t.kind(n) == K::GenericArgList) else {
        return true;
    };
    overlap(args, &t.children(list).map(|n| argument(&t, n, &[])).collect::<Vec<_>>())
}

pub(super) fn takes_receiver(tree: &SyntaxTree<'_>, imp: NodeId, ty: &str) -> bool {
    arguments(tree, imp).is_none_or(|args| takes(&args, ty))
}

pub(super) fn has_receiver(tree: &SyntaxTree<'_>, at: usize) -> bool {
    tree.parent(tree.covering(at)).and_then(|function| tree.child(function, K::ParamList)).is_some_and(|list| tree.child(list, K::SelfParam).is_some())
}

pub(super) fn check(view: &mut super::super::IndexView, asked: &Asked, text: &str, name: &str, world: &mut World<'_>) -> LspResult<()> {
    let Some((ws, at)) = world.mr.find_workspace_for_path(Path::new(&asked.file)).zip(asked.at) else { return Ok(()) };
    let Some(word) = raw_names::token_at(text, byte_at(text, at)) else { return Ok(()) };
    let (line, col) = place_in(text, word.start);
    let col = world.ov.get(&asked.file).map_or_else(|| world.conv.utf16_col_to_char_col(&asked.file, line + 1, col), |o| o.utf16_col_to_char_col(line + 1, col));
    let indexed = world.ov.get(&asked.file).map_or(Some((line + 1, col)), |o| o.map_live_to_compiled(line + 1, col));
    if indexed.and_then(|(l, c)| ws.find_definition_at(&asked.file, l, c)).is_some_and(|def| !associated(def.kind)) {
        return Ok(());
    }
    let mut candidates: BTreeSet<_> = view.left_out.files(ws, &mut view.sources, name).into_iter().collect();
    for symbol in ws.exact_local_symbols_by_name(name).into_iter().filter(|s| associated(s.kind)) {
        candidates.insert(symbol.resolved_path().to_string_lossy().into_owned());
        candidates.extend(ws.find_references(symbol.path).into_iter().map(|r| r.resolved_path().to_string_lossy().into_owned()));
    }
    candidates.extend(world.ov.open_file_paths().into_iter().filter(|file| world.ov.get(file).is_some_and(|o| o.is_dirty() && o.text.contains(name))));
    if candidates.is_empty() {
        return Ok(());
    }
    let files = edited(world.mr, world.ov);
    let texts = Texts { ws, now: world.ov, files: &files };
    let Some(Ok(def)) = item_at(asked, (at, text, word.start), &texts, true) else { return Ok(()) };
    if !associated(def.kind) || raw_names::is_token_of(def.name, name) {
        return Ok(());
    }
    if def.is_macro_expansion {
        // A macro expansion can supply the whole impl. Its body is not an impl in the source tree.
        if let Some((owner, _)) = def.path.rsplit_once("::") {
            let path = format!("{owner}::{name}");
            // Filter before deduplication: the test and library builds share the same expansion span.
            for s in ws.exact_symbols_filtered(name, |reader| def.reader_idx == Some(reader)) {
                if s.path != path || s.unit_key != def.unit_key || !s.is_macro_expansion || !associated(s.kind) || (s.kind == DefKind::AssocTy) != (def.kind == DefKind::AssocTy) {
                    continue;
                }
                let file = super::super::typed::name_of(&s.resolved_path());
                let mut line = s.span.start_line();
                if let Some(doc) = world.ov.get(&file) {
                    let Some((live, _)) = doc.map_compiled_to_live(line, s.span.start_col()) else {
                        continue;
                    };
                    line = live;
                }
                return Err(LspError::request_failed(format!("Cannot rename to {name}: the name is already taken at {file}:{line}")));
            }
        }
    }
    let file = file_of(&def);
    let Some(source) = texts.text_now(&file) else { return Ok(()) };
    let Some(place) = texts.on_kept_line(&def).or_else(|| texts.place_now(&def)) else { return Ok(()) };
    let start = super::super::byte_of_place(&source, &place);
    let tree = ridx_syntax::parse(&source);
    let Some((target, args)) = owner(&texts, &file, &tree, start) else { return Ok(()) };
    let method = has_receiver(&tree, start);
    let mut conditions = conditions_around(&tree, start, view.left_out.macros());
    conditions.extend(view.left_out.around(&file));
    for other in &candidates {
        let Some(src) = texts.text_now(other) else { continue };
        let other_tree = ridx_syntax::parse(&src);
        for word in raw_names::places(&src, name) {
            let pos = word.start;
            let node = other_tree.covering(pos);
            let parent = other_tree.parent(node).map(|p| other_tree.kind(p));
            if (parent == Some(K::TypeAlias)) != (def.kind == DefKind::AssocTy) {
                continue;
            }
            if let Some((second, other_args)) = owner(&texts, other, &other_tree, pos) {
                if !ws.is_same_declaration(&target, &second) || !overlap(&args, &other_args) {
                    continue;
                }
            } else {
                if !method {
                    continue;
                }
                let Some(call) = other_tree.parent(node).filter(|&p| other_tree.kind(p) == K::MethodCallExpr && other_tree.kind(node) == K::Name) else { continue };
                let Some(receiver) = other_tree.children(call).next() else { continue };
                let (line, col) = place_in(&src, super::items::receiver_at(&other_tree, receiver));
                let Some((l, c)) = world.ov.get(other).map_or_else(
                    || Some((line + 1, world.conv.utf16_col_to_char_col(other, line + 1, col))),
                    |o| o.map_live_to_compiled(line + 1, o.utf16_col_to_char_col(line + 1, col)),
                ) else {
                    continue;
                };
                let Some(ty) = ws.type_at(other, l, c) else { continue };
                let base = ty.trim_start_matches('&').trim_start_matches("mut ").split('<').next().unwrap_or_default();
                if !target.path.ends_with(base) || base.rsplit("::").next() != Some(target.name) || !takes(&args, ty) {
                    continue;
                }
                if base == target.name && file_of(&target) != *other && ws.exact_local_symbols_by_name(base).iter().any(|s| s.kind == target.kind && s.path != target.path) {
                    continue;
                }
            }
            let mut there = conditions_around(&other_tree, pos, view.left_out.macros());
            there.extend(view.left_out.around(other));
            if !are_apart(&conditions, &there) {
                let line = place_in(&src, pos).0 + 1;
                return Err(LspError::request_failed(format!("Cannot rename to {name}: the name is already taken at {other}:{line}")));
            }
        }
    }
    Ok(())
}
