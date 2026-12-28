/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A glob can bring the new name into a file with no edits.
use super::super::{
    edited,
    typed::{Texts, Uses},
    without_index::item_at,
    Asked, IndexView, World,
};
use super::{documents_of, uri_to_path, K};
use crate::lsp::error::{LspError, LspResult};
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use ridx_syntax::{use_leaves, NodeId, SyntaxTree};
use std::path::Path;

fn type_item(kind: DefKind) -> bool {
    matches!(kind, DefKind::Struct | DefKind::Enum | DefKind::Trait | DefKind::Union | DefKind::TyAlias | DefKind::Mod)
}

fn prelude(name: &str) -> bool {
    matches!(
        name,
        "String"
            | "Vec"
            | "Option"
            | "Result"
            | "Box"
            | "Copy"
            | "Clone"
            | "Default"
            | "Send"
            | "Sync"
            | "From"
            | "Into"
            | "Iterator"
            | "IntoIterator"
            | "AsRef"
            | "AsMut"
            | "Drop"
            | "PartialEq"
            | "Eq"
            | "Ord"
            | "PartialOrd"
            | "ToString"
            | "ToOwned"
            | "Sized"
            | "TryFrom"
            | "TryInto"
            | "FromIterator"
    )
}

fn conflict(file: &str, text: &str, pos: usize, name: &str) -> LspError {
    let line = text[..pos].matches('\n').count() + 1;
    LspError::request_failed(format!("Cannot rename to {name}: the name is already taken at {file}:{line}"))
}

fn from_glob(t: &SyntaxTree<'_>, scope: NodeId, name: &str, file: &str, texts: &Texts<'_>, target: &ResolvedDefinition<'_>, root_use: bool) -> Option<usize> {
    let mut brings = None;
    let mut other = None;
    let mut shadows = Vec::new();
    for node in t.children(scope) {
        if t.kind(node) != K::Use {
            if matches!(t.kind(node), K::Struct | K::Enum | K::Trait | K::TypeAlias | K::Union | K::Module)
                && t.child(node, K::Name).is_some_and(|n| raw_names::is_token_of(t.text(n), name))
            {
                shadows.push(t.range(node).start);
            }
            continue;
        }
        let at = t.range(node).start;
        for leaf in use_leaves(t, node) {
            if !leaf.is_glob {
                if leaf.alias.or_else(|| leaf.path.last().cloned()).is_some_and(|r| raw_names::is_token_of(&t.src[r], name)) {
                    shadows.push(at);
                }
                continue;
            }
            let prefix = leaf.path.iter().map(|r| &t.src[r.clone()]).collect::<Vec<_>>().join("::");
            let resolve = |n: &str| texts.if_written(file, at, &format!("{prefix}::{n}")).and_then(Result::ok);
            if resolve(target.name).is_some_and(|def| texts.ws.is_same_declaration(&def, target)) {
                brings = Some(at);
            } else if let Some(def) = resolve(name).filter(|def| type_item(def.kind)) {
                other = Some((at, def));
            }
        }
    }
    let at = brings?;
    let cond = |pos| super::conditions_around(t, pos, &Default::default());
    let apart = |a, b| super::super::setting::are_apart(&cond(a), &cond(b));
    if shadows.iter().any(|&s| !apart(at, s)) {
        return None;
    }
    if let Some((other, _)) = &other {
        // Two globs can supply the same name until something actually names it.
        if root_use
            && scope == t.root()
            && !apart(at, *other)
            && texts.if_written(file, at, &format!("crate::{}", target.name)).and_then(Result::ok).is_some_and(|d| texts.ws.is_same_declaration(&d, target))
        {
            return Some(*other);
        }
    }
    if !prelude(name) && other.is_none() {
        return None;
    }
    raw_names::places(t.src, name).map(|word| word.start).find(|&pos| {
        let n = t.covering(pos);
        if t.kind(n) != K::PathSegment || !t.ancestors(n).take_while(|&p| t.kind(p) != K::Module).any(|p| p == scope) {
            return false;
        }
        let Some(path) = t.parent(n) else { return false };
        if t.range(path).start != pos
            || !t
                .parent(path)
                .is_some_and(|p| matches!(t.kind(p), K::PathType | K::Path | K::TypeBound | K::RecordExpr) || (t.kind(p) == K::PathExpr && t.text(path).contains("::")))
        {
            return false;
        }
        if apart(at, pos) {
            return false;
        }
        texts.target_at(file, t.src, pos).and_then(Result::ok).is_some_and(|d| {
            type_item(d.kind)
                && (other.as_ref().is_some_and(|(start, def)| !apart(*start, pos) && !apart(at, *start) && texts.ws.is_same_declaration(def, &d))
                    || (prelude(name) && (d.path.starts_with("std::") || d.path.starts_with("alloc::") || d.path.starts_with("core::") || d.file.contains("/library/"))))
        })
    })
}

pub(super) fn check(view: &mut IndexView, asked: &Asked, text: &str, name: &str, answer: &serde_json::Value, world: &mut World<'_>) -> LspResult<()> {
    let Some((ws, at)) = world.mr.find_workspace_for_path(Path::new(&asked.file)).zip(asked.at) else { return Ok(()) };
    if !prelude(name) && !ws.exact_local_symbols_by_name(name).iter().any(|s| type_item(s.kind)) {
        return Ok(());
    }
    let Some(word) = raw_names::token_at(text, super::super::byte_at(text, at)) else { return Ok(()) };
    let files = edited(world.mr, world.ov);
    let texts = Texts { ws, now: world.ov, files: &files };
    let Some(Ok(target)) = item_at(asked, (at, text, word.start), &texts, true) else { return Ok(()) };
    if !type_item(target.kind) || !raw_names::is_token_of(&text[word], target.name) {
        return Ok(());
    }
    let root_use = documents_of(answer).into_iter().any(|(uri, edits)| {
        let f = uri_to_path(uri);
        let Some(src) = texts.text_now(&f) else { return false };
        edits.as_array().into_iter().flatten().filter_map(|e| super::span(&e["range"])).any(|(from, _)| src[..super::super::byte_at(&src, from)].trim_end().ends_with("crate::"))
    });
    let indexed = texts.target_of(Ok(target.clone()));
    let uses = Uses { texts, name: target.name, target: &indexed };
    for (file, _) in view.sources.of(ws).iter().filter(|(file, _)| uses.can_be_in(file)) {
        let Some(src) = texts.text_now(file) else { continue };
        if !src.contains('*') || !src.contains("use") || (!src.contains(name) && !(root_use && src.contains("pub use"))) {
            continue;
        }
        let t = ridx_syntax::parse(&src);
        for scope in t.descendants(t.root()).filter(|&n| matches!(t.kind(n), K::SourceFile | K::ItemList | K::BlockExpr)) {
            if let Some(pos) = from_glob(&t, scope, name, file, &texts, &target, root_use) {
                return Err(conflict(file, &src, pos, name));
            }
        }
    }
    Ok(())
}
