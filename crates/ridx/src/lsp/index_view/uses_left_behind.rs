/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A rename of an item that new text declares, where the index has uses of one that is not declared any more where it was: that can be the same,
//! in another file now.

use super::byte_at;
use super::closed::{has_name, Sources};
use super::places::{byte_of_col, character_of, Place};
use super::typed::{can_be_hidden, name_of, Texts};
use crate::lsp::navigation::declared::kind_at;
use crate::lsp::navigation::type_definition_parse::on_disk;
use crate::lsp::position_converter::{Moved, PositionConverter};
use ridx_format::navigation::path_without_generics;
use ridx_format::{raw_names, DefKind, WorkspaceSymbol};
use std::collections::HashSet;

/// The place in `text` of what is at the column `col`, from 1, of its line `line`, from 0.
fn place_of_col(text: &str, line: u32, col: u32) -> Option<Place> {
    let written = text.lines().nth(line as usize)?;
    Some((line, character_of(written, byte_of_col(written, col))))
}

/// The type that has the method or the field `item`. `None` for other items, and where the path does not tell.
fn owner_of(item: &WorkspaceSymbol<'_>) -> Option<String> {
    let is_part = !can_be_hidden(item.kind) && !item.path.contains("<impl ");
    path_without_generics(item.path).rsplit("::").nth(1).filter(|_| is_part).map(str::to_string)
}

/// Whether `before`, the file that declared `item`, still does.
fn is_there(item: &WorkspaceSymbol<'_>, before: &Moved, owner: Option<&str>) -> bool {
    let Some(line) = item.span.start_line().checked_sub(1).filter(|_| !before.now.is_empty()) else { return false };
    // On a line that was changed, something else can have the name.
    let is_it = |at: Place| kind_at(&ridx_syntax::parse(&before.now), byte_at(&before.now, at)) == Some(item.kind);
    let is_changed = || place_of_col(&before.indexed, line, item.span.start_col()).and_then(|at| before.name_now(at)).is_some_and(|(start, _)| is_it(start));
    before.line_now(line).is_some() || (owner.is_none_or(|owner| has_name(&before.now, owner)) && is_changed())
}

impl Sources {
    /// Whether the index has such uses beside the places `renamed`. `now`: the new text that declares a `name` of `kind`.
    pub fn has_uses_left(&mut self, texts: Texts<'_>, (name, kind): (&str, DefKind), now: &str, renamed: &HashSet<(String, Place)>, conv: &mut PositionConverter) -> bool {
        let changed = self.changed(texts.ws, conv);
        let moved = |file: &str| texts.files.get(file).or_else(|| changed.moved.iter().find(|(of, _)| of == file).map(|(_, moved)| moved));
        for item in texts.ws.exact_local_symbols_by_name(name).into_iter().filter(|item| item.kind == kind) {
            let (file, owner) = (name_of(&on_disk(item.resolved_path())), owner_of(&item));
            let is_other = owner.as_ref().is_some_and(|owner| !has_name(now, owner));
            if is_other || moved(&file).is_none_or(|before| is_there(&item, before, owner.as_deref())) {
                continue;
            }
            for used in texts.ws.find_references_at(&file, item.span.start_line(), item.span.start_col()).into_iter().flat_map(|found| found.references) {
                let (file, line) = (name_of(&on_disk(used.resolved_path())), used.span.start_line().saturating_sub(1));
                let (text, line) = match moved(&file) {
                    Some(moved) => (Some(moved.now.clone()), moved.line_now(line)),
                    None => (conv.text_of(&file), Some(line)),
                };
                let Some((text, line)) = text.zip(line) else { continue };
                let Some(at) = place_of_col(&text, line, used.span.start_col()) else { continue };
                // A `use … as` can give it another one.
                let is_named = raw_names::token_at(&text, byte_at(&text, at)).is_some_and(|word| raw_names::of_token(&text[word]) == name);
                if is_named && !renamed.contains(&(file, at)) {
                    return true;
                }
            }
        }
        false
    }
}
