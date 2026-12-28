/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names of modules in `pub(in crate::shapes)` and in front of the name of a macro: `#[derive(shapes::Draw)]`, `shapes::made!()`. The index has none of them.

use super::found::Found;
use super::givers::place_in;
use super::target::Target;
use super::typed::{Same, Texts, Uses};
use super::uses::{is_keyword, text_of, uri_of};
use super::without_index::{item_at, own_name};
use super::{byte_at, edited, of_index, Asked, IndexView, World};
use crate::lsp::closed_files::is_of_library;
use crate::lsp::error::LspResult;
use crate::lsp::position_converter::Moved;
use ridx_format::{raw_names, DefKind};
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree, Token, TokenKind as T};
use serde_json::Value;
use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

impl IndexView {
    /// `answer`, that to a question about the uses of a name, with those of a module there.
    pub(super) fn with_visibilities(&mut self, msg: &Value, answer: Value, mut world: World<'_>) -> LspResult<Value> {
        let (asked, files) = (Asked::of(msg), edited(world.mr, world.ov));
        let Some((ws, at)) = world.mr.find_workspace_for_path(Path::new(&asked.file)).zip(asked.at) else { return Ok(answer) };
        let text = text_of(&asked, &mut world);
        let Some(word) = raw_names::token_at(&text, byte_at(&text, at)).filter(|_| !is_of_library(ws, &asked.file)) else { return Ok(answer) };
        let (name, texts) = (raw_names::of_token(&text[word.clone()]), Texts { ws, now: world.ov, files: &files });
        let is_module = |def: &ridx_format::ResolvedDefinition<'_>| def.kind == DefKind::Mod && raw_names::is_token_of(name, own_name(def));
        let Some(Ok(def)) = Some(name).filter(|name| !is_keyword(name)).and_then(|_| item_at(&asked, (at, &text, word.start), &texts, false)) else { return Ok(answer) };
        if !is_module(&def) {
            return Ok(answer);
        }
        let target = Target::Indexed(def, HashSet::new(), None);
        let (uses, mut conv, mut found) = (Uses { texts, name, target: &target }, of_index(&files), Found::new(msg, answer));
        for (file, _) in self.sources.of(ws).iter().filter(|(file, _)| found.is_about(file, &asked) && uses.can_be_in(file)).cloned().collect::<Vec<_>>() {
            let is_in_path = |now: &str| now.match_indices(name).any(|(at, _)| matches!(now[at + name.len()..].trim_start().as_bytes(), [b':', b':', ..] | [b')' | b'/', ..]));
            let Some(now) = texts.text_now(&file).filter(|now| is_in_path(now)) else { continue };
            let (in_attributes, places): (Vec<InPath>, Vec<InPath>) = in_paths(&now, name).into_iter().partition(|one| one.is_in_attribute);
            if places.is_empty() && in_attributes.is_empty() {
                continue;
            }
            let places: HashSet<(u32, u32)> = places.into_iter().map(|one| line_and_col(&now, one.path.end - one.len)).collect();
            let moved = files.get(&file).cloned().unwrap_or_else(|| Arc::new(Moved::new(now.to_string(), now.to_string())));
            let mut names = uses.told(&file, &moved, |line, col| places.contains(&(line, col)), &mut conv);
            // An attribute is not parsed. Its path is looked up as that of a type in front of the item.
            if !in_attributes.is_empty() {
                let tree = ridx_syntax::parse(&now);
                for InPath { path, len, .. } in in_attributes {
                    let item = texts.if_written(&file, start_of_item(&tree, path.start), &now[path.clone()]);
                    let same = item.map_or(Same::Unknown, |item| uses.is_target_or_never(item, &mut conv));
                    names.push(((place_in(&now, path.end - len), place_in(&now, path.end)), same));
                }
            }
            names.retain(|(_, same)| *same == Same::Yes);
            found.add((&file, &uri_of(&file, texts.now), &moved), DefKind::Mod, name, names)?;
        }
        Ok(found.value)
    }
}

/// A name in a path: the bytes of the path up to its end, and how long it is.
struct InPath {
    path: Range<usize>,
    len: usize,
    is_in_attribute: bool,
}

/// The names `name` in `pub(in …)`s of `text`, those of fields among them, and in the paths of macros: of attributes, of derives and of calls.
fn in_paths(text: &str, name: &str) -> Vec<InPath> {
    let tokens: Vec<Token> = ridx_syntax::lex(text).into_iter().filter(|token| !token.is_trivia()).collect();
    let kind = |at: usize| tokens.get(at).map(|token| token.kind);
    let before = |at: usize, number: usize| at.checked_sub(number).and_then(kind);
    let is_segment = |at: usize| kind(at + 1) == Some(T::Colon) && kind(at + 2) == Some(T::Colon);
    let (mut found, mut is_in_visibility, mut depth, mut behind_lints) = (Vec::new(), false, 0, 0);
    for (at, token) in tokens.iter().enumerate() {
        // How many brackets are open in an attribute.
        match token.kind {
            T::LBracket if depth > 0 || before(at, 1) == Some(T::Hash) || (before(at, 1), before(at, 2)) == (Some(T::Bang), Some(T::Hash)) => depth += 1,
            T::RBracket if depth > 0 => depth -= 1,
            T::In => is_in_visibility = (before(at, 1), before(at, 2)) == (Some(T::LParen), Some(T::Pub)),
            T::RParen => is_in_visibility = false,
            _ => {}
        }
        // `clippy::needless_return` is in no module `clippy`.
        if depth > 0
            && at >= behind_lints
            && matches!(token.text(text), "allow" | "deny" | "expect" | "forbid" | "warn")
            && kind(at + 1) == Some(T::LParen)
            && before(at, 1) != Some(T::Colon)
        {
            behind_lints = (at..tokens.len()).find(|&at| tokens[at].kind == T::RParen).unwrap_or(tokens.len());
        }
        if at < behind_lints || !raw_names::is_token_of(token.text(text), name) || !is_in_visibility && !is_segment(at) {
            continue;
        }
        let mut last = at;
        while is_segment(last) {
            last += 3;
        }
        let is_call = kind(last + 1) == Some(T::Bang) && matches!(kind(last + 2), Some(T::LParen | T::LBracket | T::LBrace));
        if is_in_visibility || depth > 0 || is_call {
            let mut first = at;
            while first >= 3 && is_segment(first - 3) {
                first -= 3;
            }
            // `::foo` is a crate.
            if (before(first, 1), before(first, 2)) == (Some(T::Colon), Some(T::Colon)) {
                first -= 2;
            }
            found.push(InPath { path: tokens[first].start as usize..token.end as usize, len: token.text(text).len(), is_in_attribute: depth > 0 && !is_in_visibility });
        }
    }
    found
}

/// Where the item starts that has the byte `at` in an attribute.
fn start_of_item(tree: &SyntaxTree<'_>, at: usize) -> usize {
    let node = tree.covering(at);
    let is_start = |node: &NodeId| tree.kind(*node).is_item() || tree.kind(*node) == K::Attr && tree.parent(*node).is_some_and(|outer| tree.kind(outer) == K::BlockExpr);
    std::iter::once(node).chain(tree.ancestors(node)).find(is_start).map_or(tree.src.len(), |node| tree.range(node).start)
}

/// The line of the byte `at` of `text`, from 0, and its column in characters, from 1.
pub(super) fn line_and_col(text: &str, at: usize) -> (u32, u32) {
    let start = text[..at].rfind('\n').map_or(0, |end| end + 1);
    (text[..at].matches('\n').count() as u32, text[start..at].chars().count() as u32 + 1)
}

#[cfg(test)]
mod tests {
    use super::in_paths;

    #[test]
    fn modules_in_paths_that_the_index_has_not() {
        let text = "pub(in crate::a::b) fn f() {}\n#[derive(a::Draw, x::a::b::Two)]\nstruct A { pub(in a) a: a::B, #[a::attr(a, a::c)] b: u8 }\n#![a::inner]\nfn g() { a::made!(a::x); x::a :: more![1]; a::call(); if a::B != a { } }\n";
        let shown =
            |name: &str| -> Vec<String> { in_paths(text, name).into_iter().map(|one| format!("{}{}", if one.is_in_attribute { "#" } else { "" }, &text[one.path])).collect() };
        assert_eq!(shown("a"), ["crate::a", "#a", "#x::a", "a", "#a", "#a", "#a", "a", "x::a"]);
        assert_eq!(shown("b"), ["crate::a::b", "#x::a::b"]);
        assert!(shown("made").is_empty() && shown("Draw").is_empty());
        // A lint is in no module, and what stands behind the list of them can be.
        let text = "#[allow(clippy::all)]\n#[cfg_attr(x, warn(clippy::pedantic), derive(clippy::Draw))]\nstruct A;\n";
        assert_eq!(in_paths(text, "clippy").into_iter().map(|one| one.path.start).collect::<Vec<_>>(), [text.rfind("clippy").unwrap()]);
        // An attribute macro can have the name of a lint level.
        assert_eq!(in_paths("#[macros::warn(tools::Empty)]\nstruct A;\n", "tools").len(), 1);
    }
}
