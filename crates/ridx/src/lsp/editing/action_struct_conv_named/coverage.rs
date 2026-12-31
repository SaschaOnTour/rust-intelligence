/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The index can miss a constructor nested in a generic item. A partial edit then leaves an old call
//! or field read. Decline the conversion unless the index resolves the name to a different item.

use super::{byte_to_line_col, raw_names, ParsedCursorItem, Work, WorkspaceIndex};
use crate::lsp::editing::action_default_scope::enclosing_module_span;
use crate::lsp::editing::action_struct_conv_helpers::{collect_typed_locals, find_impl_body_spans_for, receiver_is_proven_owner, skip_optional_turbofish};
use ridx_format::DefKind;
use ridx_syntax::{SyntaxKind as K, SyntaxTree};
use std::collections::HashSet;

pub(crate) fn may_nest(body: &str) -> bool {
    body.contains("impl") || body.contains("trait")
}

/// A second type with the same name defeats the name check. An impl inside a macro
/// argument is a token tree, so even its `self` would appear to belong to the outer impl.
pub(crate) fn ambiguous_body(body: &str, name: &str) -> bool {
    if !may_nest(body) {
        return false;
    }
    let shadows = ["struct", "enum", "union", "type"].iter().any(|kw| {
        raw_names::keywords(body, kw).any(|p| {
            let rest = body[p + kw.len()..].trim_start();
            !rest.is_empty() && raw_names::is_token_of(&rest[raw_names::typed_at(rest, 0)], name)
        })
    });
    shadows
        || body.contains('!')
            && raw_names::keywords(body, "impl").chain(raw_names::keywords(body, "trait")).any(|p| crate::lsp::editing::action_struct_conv_outside::in_macro_call(body, p))
}

/// In a method one can declare another type and implement it. Its `Self` belongs to the inner item.
/// Only rule out a field when we know it is in such an inner item.
pub(crate) fn owns_self(tree: &SyntaxTree<'_>, at: usize, impls: &[(usize, usize)]) -> Option<bool> {
    let owner = tree.ancestors(tree.covering(at)).find(|&n| matches!(tree.kind(n), K::Impl | K::Trait))?;
    let open = tree.range(tree.child(owner, K::ItemList)?).start;
    let &(start, _) = impls.iter().rev().find(|&&(a, b)| a < at && at < b)?;
    (open >= start).then_some(open == start)
}

/// The text proof knows local types by name. It cannot distinguish two bindings of the same name.
pub(crate) fn unique_locals(doc: &str, masked: &str, (lo, hi): (usize, usize), name: &str) -> HashSet<String> {
    let mut locals = collect_typed_locals(&masked[lo..hi], name);
    if locals.is_empty() {
        return locals;
    }
    let tree = ridx_syntax::parse(doc);
    let mut seen = HashSet::new();
    for pat in tree.descendants(tree.root()).filter(|&id| tree.kind(id) == K::IdentPat) {
        let Some(id) = tree.child(pat, K::Name) else { continue };
        let word = raw_names::of_token(tree.text(id));
        if (lo..hi).contains(&tree.range(id).start) && !seen.insert(word) {
            locals.remove(word);
        }
    }
    locals.retain(|name| seen.contains(name.as_str()));
    locals
}

pub(super) fn complete(masked: &str, item: &ParsedCursorItem, work: &Work, arity: usize, ws: &WorkspaceIndex) -> bool {
    let (lo, hi) = item.enclosing_block.unwrap_or_else(|| enclosing_module_span(masked, item.decl_start_byte));
    let scope = &masked[lo..hi];
    let Some(impls) = find_impl_body_spans_for(&work.src, masked, lo, hi, &item.name) else { return false };
    let tree = std::cell::LazyCell::new(|| ridx_syntax::parse(&work.src));
    let own_impl = |i| owns_self(&tree, i, &impls);
    for name in [&*item.name, "Self"] {
        for at in raw_names::places(scope, name) {
            let start = lo + at.start;
            if start == item.name_byte || (name == "Self" && own_impl(start) != Some(true)) || masked[..start].trim_end().ends_with('.') {
                continue;
            }
            let (_, end) = skip_optional_turbofish(&work.src, masked, lo + at.end);
            let next = masked[end..].trim_start();
            if next.starts_with('(') && !work.ctors.iter().any(|&(_, open)| open == masked.len() - next.len()) {
                let (line, col) = byte_to_line_col(&work.src, &work.starts, start);
                let other = ws.find_definition_at(&work.shown, line, col);
                if !other.is_some_and(|d| d.name == name && matches!(d.kind, DefKind::Fn | DefKind::AssocFn | DefKind::Variant | DefKind::VariantCtor)) {
                    return false;
                }
            }
        }
    }
    let locals = collect_typed_locals(scope, &item.name);
    for (offset, _) in scope.match_indices('.') {
        let dot = lo + offset;
        let tail = masked[dot + 1..].trim_start();
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 || masked[..dot].ends_with('.') || !tail[..digits].parse::<usize>().is_ok_and(|idx| idx < arity) {
            continue;
        }
        if receiver_is_proven_owner(masked, lo, dot, || own_impl(dot), &locals) == Some(true) && !work.edits.iter().any(|e| e.0 == masked.len() - tail.len()) {
            return false;
        }
    }
    true
}
