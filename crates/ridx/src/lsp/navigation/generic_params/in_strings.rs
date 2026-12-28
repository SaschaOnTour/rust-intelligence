/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The parameters that the strings of attributes name: `T` in `#[serde(bound = "T: Serialize")]`, `'a` in `#[serde(borrow = "'a")]`.

use super::{places, Kind, Places, Scope, Text};
use crate::overlay::DocumentOverlay;
use ridx_format::{format_string, raw_names, WorkspaceIndex};
use ridx_syntax::{is_ident_continue_char, NodeId, SyntaxKind as K, Token, TokenKind as T};
use std::ops::Range;

impl Text<'_, '_> {
    /// The strings in the attributes of `item` where its parameter `name` is known, and in those of the fields and variants of a type, or of the items of an `impl` or
    /// a trait. A comment is none.
    fn strings_of(&self, item: NodeId, name: &str) -> Vec<Token> {
        let siblings: Vec<NodeId> = self.tree.parent(item).map_or(Vec::new(), |outer| self.tree.children(outer).take_while(|&node| node != item).collect());
        // In a block they stand in front of the item.
        let first = siblings.into_iter().rev().take_while(|&node| self.tree.kind(node) == K::Attr).last().unwrap_or(item);
        // The body of a function has none, and the items of an `impl` are looked at one by one.
        let members = self.tree.child(item, K::ItemList);
        let end = members.or_else(|| self.tree.child(item, K::BlockExpr)).map_or(self.tree.node(item).end, |body| self.tree.node(body).first);
        let tokens = &self.tree.tokens[self.tree.node(first).first as usize..end as usize];
        let mut code = tokens.iter().filter(|token| !token.is_trivia()).peekable();
        let (mut depth, mut last, mut key, mut is_text, mut found) = (0, None, "", false, Vec::new());
        while let Some(token) = code.next() {
            match token.kind {
                T::LBracket if depth > 0 || last == Some(T::Hash) => {
                    if depth == 0 {
                        is_text = code.peek().is_some_and(|name| matches!(name.text(self.tree.src), "doc" | "path" | "cfg" | "deprecated" | "must_use"));
                    }
                    depth += 1;
                }
                T::RBracket if depth > 0 => depth -= 1,
                // `#[cfg_attr(docs, doc = "…")]` has text, too.
                T::Str | T::RawStr if depth > 0 && !is_text && !(last == Some(T::Eq) && matches!(key, "doc" | "path" | "reason")) => found.push(*token),
                T::Ident => key = token.text(self.tree.src),
                _ => {}
            }
            last = Some(token.kind);
        }
        for member in members.into_iter().flat_map(|members| self.tree.children(members)).filter(|&member| self.tree.kind(member).is_item()) {
            let has_own = self.tree.child(member, K::GenericParamList).is_some_and(|list| self.declared_in(list, name).is_some());
            found.extend(if has_own { Vec::new() } else { self.strings_of(member, name) });
        }
        found
    }

    /// The places of the parameter `name` of `item` in them, as far as the text tells that it is one: a type between braces, and a lifetime.
    pub(super) fn in_strings(&self, (item, kind): (NodeId, Kind), name: &str) -> Vec<Range<usize>> {
        let of = |token: Token| -> Vec<Range<usize>> {
            let (text, start) = (token.text(self.tree.src), token.start as usize);
            let is_whole = |at: &usize| !text[at + name.len()..].starts_with(|next: char| is_ident_continue_char(next) || next == '\'');
            let found: Vec<Range<usize>> = match kind {
                Kind::Type => format_string::names(text).into_iter().filter(|place| raw_names::of_token(&text[place.clone()]) == name).collect(),
                Kind::Lifetime => text.match_indices(name).map(|(at, _)| at).filter(is_whole).map(|at| at..at + name.len()).collect(),
                _ => Vec::new(),
            };
            found.into_iter().map(|place| start + place.start..start + place.end).collect()
        };
        self.strings_of(item, name).into_iter().flat_map(of).collect()
    }

    /// The parameter that byte `at` names in such a string, and where it does.
    pub(super) fn named_in_string(&self, at: usize) -> Option<(Scope, Range<usize>)> {
        let node = self.tree.covering(at);
        let place = raw_names::token_at(self.tree.src, at + usize::from(self.tree.src[at..].starts_with('\'')))?;
        let place = place.start - usize::from(self.tree.src[..place.start].ends_with('\''))..place.end;
        let name = raw_names::of_token(&self.tree.src[place.clone()]);
        let attribute = self.up(node).find(|&node| self.tree.kind(node) == K::Attr);
        // In a block the item stands behind it.
        let behind =
            attribute.and_then(|attribute| self.tree.children(self.tree.parent(attribute)?).skip_while(|&node| node != attribute).find(|&node| self.tree.kind(node) != K::Attr));
        let items = behind.into_iter().chain(self.up(node)).filter(|&node| self.tree.kind(node).is_item());
        let scopes = items.filter_map(|node| {
            let (kind, declared) = self.declared_in(self.tree.child(node, K::GenericParamList)?, name)?;
            Some(Scope { node, kind, declared })
        });
        let scope = scopes.into_iter().next()?;
        self.in_strings((scope.node, scope.kind), name).contains(&place).then_some((scope, place))
    }
}

/// `found` with the places that the index knows in the strings of attributes. The compiler has read what a macro made of these.
pub(in crate::lsp) fn with_known(ws: Option<&WorkspaceIndex>, document: &DocumentOverlay, mut found: Places) -> Places {
    let Some(ws) = ws else { return found };
    let (line, col) = document.byte_to_char_line_col(found.declared.start);
    let Some(declared) = document.map_live_to_compiled(line, col) else { return found };
    let known = ws.uses_of_parameter(&ws.resolved_reader_file_ids(&document.file_path), declared);
    let name = document.text[found.declared.clone()].to_string();
    let now = known.into_iter().filter_map(|(line, col)| document.map_compiled_to_live(line, col)).map(|(line, col)| document.line_char_col_to_byte(line, col));
    let is_there = |place: &Range<usize>| document.text.get(place.clone()) == Some(&*name) && document.is_opaque(place.start) && !found.all.contains(place);
    let more: Vec<Range<usize>> = now.map(|at| at..at + name.len()).filter(is_there).collect();
    found.all.extend(more);
    found.all.sort_by_key(|place| place.start);
    found
}

/// The places of the parameter that byte `at` names in a string, which the index knows.
pub(in crate::lsp) fn known_at(ws: Option<&WorkspaceIndex>, document: &DocumentOverlay, at: usize) -> Option<Places> {
    let (ws, name) = (ws?, raw_names::token_at(&document.text, at).filter(|name| document.is_opaque(name.start))?);
    let (line, col) = document.byte_to_char_line_col(name.start);
    let (line, col) = ws.parameter_declared_at(&ws.resolved_reader_file_ids(&document.file_path), document.map_live_to_compiled(line, col)?)?;
    let (line, col) = document.map_compiled_to_live(line, col)?;
    let found = places(&document.text, document.line_char_col_to_byte(line, col))?;
    (document.text[found.declared.clone()] == document.text[name]).then_some(found)
}
