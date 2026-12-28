/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Compare declarations in the same Rust namespace and owner.

use super::{Rename, K};
use crate::lsp::navigation::declared::{header_of, part_at};
use ridx_format::DefKind;
use ridx_syntax::{use_leaves, NodeId, SyntaxTree, TokenKind as T};

const TYPE: u8 = 1;
const VALUE: u8 = 2;
const MACRO: u8 = 4;

struct Item {
    part_of: Option<usize>,
    scope: NodeId,
    space: u8,
    owner: Option<NodeId>,
}

fn scope(tree: &SyntaxTree<'_>, node: NodeId) -> NodeId {
    tree.ancestors(node).find(|&p| matches!(tree.kind(p), K::BlockExpr | K::ItemList | K::SourceFile)).unwrap_or(tree.root())
}

/// Only tuple and unit structs also bring a value constructor into scope.
fn record(tree: &SyntaxTree<'_>, node: NodeId) -> bool {
    tree.child(node, K::TokenTree).is_some_and(|body| tree.text(body).starts_with('{'))
}

fn imported_record(r: &Rename<'_>, at: usize) -> Option<bool> {
    let def = r.definition(at)?;
    let path = super::super::typed::file_of(&def);
    let text = std::fs::read_to_string(path).ok()?;
    let tree = ridx_syntax::parse(&text);
    let start = super::super::line_start(&text, def.start_line.checked_sub(1)?);
    let offset = start + super::super::places::byte_of_col(text[start..].lines().next()?, def.start_col);
    let node = tree.parent(tree.covering(offset)).filter(|&p| tree.kind(p) == K::Struct)?;
    Some(record(&tree, node))
}

fn item(r: &Rename<'_>, at: usize) -> Option<Item> {
    let tree = &r.tree;
    let node = tree.covering(at);
    let parent = tree.parent(node)?;
    let scope = scope(tree, node);
    let mut owner = None;
    let space = if let Some(import) = std::iter::once(node).chain(tree.ancestors(node)).find(|&n| tree.kind(n) == K::Use) {
        let binds = use_leaves(tree, import).into_iter().any(|leaf| !leaf.is_glob && leaf.alias.or_else(|| leaf.path.last().cloned()).is_some_and(|range| range.start == at));
        if !binds {
            return None;
        }
        match r.kind(at) {
            Some(DefKind::Fn | DefKind::Const | DefKind::Static) => VALUE,
            Some(DefKind::Mod | DefKind::Trait | DefKind::Enum | DefKind::TyAlias | DefKind::Union) => TYPE,
            Some(DefKind::Macro) => MACRO,
            Some(DefKind::Struct) if imported_record(r, at) == Some(true) => TYPE,
            _ => TYPE | VALUE,
        }
    } else if tree.kind(node) == K::Name {
        let space = match tree.kind(parent) {
            K::Fn | K::Const | K::Static => VALUE,
            K::Struct if !record(tree, parent) => TYPE | VALUE,
            K::Module | K::Enum | K::Union | K::TypeAlias | K::Trait | K::Struct => TYPE,
            K::MacroRules => MACRO,
            _ => return None,
        };
        owner = tree.parent(scope).filter(|&p| tree.kind(p) == K::Impl);
        space
    } else {
        let (kind, owner) = part_at(tree, at)?;
        let space = if kind == DefKind::Variant { TYPE | VALUE } else { VALUE };
        return Some(Item { scope: parent, space, owner: None, part_of: Some(owner) });
    };
    Some(Item { scope, space, owner, part_of: None })
}

fn self_type<'a>(tree: &SyntaxTree<'a>, imp: NodeId) -> Option<&'a str> {
    let ty = tree.children(imp).filter(|&c| tree.kind(c).is_type()).last()?;
    Some(&tree.src[tree.range(ty)])
}

fn inherent(tree: &SyntaxTree<'_>, imp: NodeId) -> bool {
    !tree.own_tokens(imp).any(|(_, t)| t.kind == T::For)
}

fn siblings(tree: &SyntaxTree<'_>, a: &Item, b: &Item) -> bool {
    if a.space & b.space == 0 {
        return false;
    }
    if a.scope == b.scope {
        return a.part_of == b.part_of;
    }
    let (Some(x), Some(y)) = (a.owner, b.owner) else { return false };
    inherent(tree, x) && inherent(tree, y) && super::methods::same_type(tree, x, y)
}

/// A new inherent method takes precedence over a trait method even when both calls compile.
fn captures_call(r: &Rename<'_>, imp: NodeId, at: usize) -> bool {
    let t = &r.tree;
    if !inherent(t, imp) {
        return false;
    }
    let node = t.covering(at);
    let Some(call) = t.parent(node).filter(|&n| t.kind(n) == K::MethodCallExpr && t.kind(node) == K::Name) else { return false };
    let Some((ty, _)) = header_of(t, imp) else { return false };
    let Some(receiver) = t.children(call).next() else { return false };
    let recv = t.text(receiver);
    let ty = &t.src[ty];
    if recv == "self" {
        let Some(other) = t.ancestors(call).find(|&p| t.kind(p) == K::Impl) else { return false };
        let Some(there) = self_type(t, other) else { return false };
        let here = self_type(t, imp).unwrap_or(ty);
        let mut base = there.trim_start_matches('&').trim_start();
        if base.starts_with('\'') {
            base = base.split_once(char::is_whitespace).map_or(base, |(_, ty)| ty.trim_start());
        }
        scope(t, imp) == scope(t, other) && base.trim_start_matches("mut ").trim_start() == here
    } else {
        let Some(receiver_type) = r.type_at(receiver_at(t, receiver)) else { return false };
        let base = receiver_type.trim_start_matches('&').trim_start_matches("mut ").split('<').next().unwrap_or_default();
        base.rsplit("::").next() == Some(ty) && super::methods::takes_receiver(t, imp, receiver_type)
    }
}

/// In self.inner.call(), the type at self belongs to the enclosing object.
pub(super) fn receiver_at(tree: &SyntaxTree<'_>, node: NodeId) -> usize {
    if matches!(tree.kind(node), K::FieldExpr | K::MethodCallExpr) {
        if let Some(field) = tree.child(node, K::Name) {
            return tree.range(field).start;
        }
        let range = tree.range(node);
        if let Some(dot) = tree.text(node).rfind('.') {
            let field = &tree.src[range.start + dot + 1..range.end];
            return range.end - field.trim_start().len();
        }
    }
    tree.range(node).start
}

/// An unqualified path already in scope can be supplied by a glob or the prelude.
fn hidden(r: &Rename<'_>, item: &Item, declaration: usize, at: usize) -> bool {
    let t = &r.tree;
    if item.part_of.is_some() {
        return false;
    }
    if let Some(imp) = item.owner {
        return super::methods::has_receiver(t, declaration) && captures_call(r, imp, at);
    }
    if t.parent(item.scope).is_some_and(|p| t.kind(p) == K::Trait) {
        return false;
    }
    let n = t.covering(at);
    if t.kind(n) != K::PathSegment {
        return false;
    }
    let Some(path) = t.parent(n) else { return false };
    if t.range(path).start != at {
        return false;
    }
    let space = match t.parent(path).map(|p| t.kind(p)) {
        Some(K::PathType | K::RecordExpr | K::TypeBound) => TYPE,
        Some(K::PathExpr) if qualified(t, path) => TYPE,
        Some(K::PathExpr) => VALUE,
        _ => return false,
    };
    if item.space & space == 0 || !t.ancestors(n).take_while(|&p| t.kind(p) != K::Module).any(|p| p == item.scope) {
        return false;
    }
    // A block item or explicit import still wins over the renamed item outside that block.
    if r.existing.iter().any(|&other| {
        let Some(inner) = self::item(r, other) else { return false };
        inner.space & space != 0 && inner.part_of.is_none() && t.ancestors(n).take_while(|&p| p != item.scope).any(|p| p == inner.scope) && r.together(at, other)
    }) {
        return false;
    }
    r.kind(at).is_some_and(|kind| {
        matches!(
            kind,
            DefKind::Fn
                | DefKind::Const
                | DefKind::Struct
                | DefKind::Trait
                | DefKind::Enum
                | DefKind::Variant
                | DefKind::VariantCtor
                | DefKind::StructCtor
                | DefKind::Static
                | DefKind::TyAlias
                | DefKind::Mod
                | DefKind::Union
        )
    })
}

/// A turbofish belongs to the preceding segment.
pub(super) fn qualified(t: &SyntaxTree<'_>, path: NodeId) -> bool {
    t.children(path).filter(|&p| t.kind(p) == K::PathSegment).nth(1).is_some()
}

/// A macro input is just tokens. Only compare names the compiler places at the declarations themselves.
fn in_macro<'a>(r: &'a Rename<'_>, at: usize) -> Option<(&'a str, u8)> {
    let t = &r.tree;
    if !t.ancestors(t.covering(at)).any(|p| t.kind(p) == K::MacroCall) {
        return None;
    }
    let def = r.definition(at)?;
    if r.indexed(at)? != (def.start_line, def.start_col) || super::super::typed::file_of(&def) != r.file {
        return None;
    }
    let space = match def.kind {
        DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::Mod | DefKind::TyAlias | DefKind::Trait => TYPE,
        DefKind::AssocConst | DefKind::AssocFn | DefKind::Const | DefKind::Static | DefKind::Fn => VALUE,
        _ => return None,
    };
    Some((def.path.rsplit_once("::").map_or("", |(path, _)| path), space))
}

pub(super) fn conflict(r: &Rename<'_>) -> Option<usize> {
    for &at in &r.changed {
        let t = &r.tree;
        if let Some(param) = t.parent(t.covering(at)).filter(|&p| t.kind(p) == K::TypeParam) {
            if let Some(owner) = t.parent(param).and_then(|list| t.parent(list)) {
                let generic = Item { scope: owner, space: TYPE, owner: None, part_of: None };
                if let Some(&pos) = r.existing.iter().find(|&&p| hidden(r, &generic, at, p) && r.together(at, p)) {
                    return Some(pos);
                }
            }
        }
        if let Some(owner) = in_macro(r, at) {
            if let Some(&pos) = r.existing.iter().find(|&&pos| in_macro(r, pos) == Some(owner) && r.together(at, pos)) {
                return Some(pos);
            }
        }
        let Some(a) = item(r, at) else { continue };
        for &pos in &r.existing {
            let taken = match item(r, pos) {
                Some(b) => siblings(&r.tree, &a, &b),
                None => hidden(r, &a, at, pos),
            };
            if taken && r.together(at, pos) {
                return Some(pos);
            }
        }
    }
    None
}
