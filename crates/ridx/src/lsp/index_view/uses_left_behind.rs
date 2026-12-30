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

use super::closed::{has_name, Sources};
use super::givers::place_in;
use super::places::{byte_of_col, character_of, Place};
use super::target::New;
use super::typed::{can_be_hidden, file_of, is_member, name_of, Texts};
use super::{byte_at, byte_of_place};
use crate::live::new_files::other_place_of;
use crate::lsp::navigation::declared::{declared_at, kind_at, trait_of, Declared, OfTrait};
use crate::lsp::navigation::live_db_for;
use crate::lsp::navigation::type_definition_parse::on_disk;
use crate::lsp::position_converter::{Moved, PositionConverter};
use crate::overlay::{has_no_file, DocumentOverlay};
use ridx_format::navigation::path_without_generics;
use ridx_format::{raw_names, DefKind, WorkspaceReference, WorkspaceSymbol};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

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

/// What the path of an item that new text declares would be in the index, with the name of its crate in front.
enum NewPath {
    Whole(String),
    /// One with the path of its trait in it, or that of its type: `<shapes::Square as Area>::size`, `shapes::Square::size`.
    With(String),
}

impl NewPath {
    /// That of what is declared at the byte `at` of `text`, the file `file`. `None` when it is not known.
    fn of(texts: Texts<'_>, file: &str, text: &str, at: usize) -> Option<Self> {
        let tree = ridx_syntax::parse(text);
        let declared = declared_at(&tree, at)?;
        let owner = match (trait_of(&tree, at), &declared.of_impl) {
            (Some(OfTrait::Declared(of) | OfTrait::Implements(of)), _) => of,
            (None, Some((of, _))) => of.start,
            (None, None) => return whole(texts, file, &declared).map(Self::Whole),
        };
        let owner = match texts.named_at(file, text, owner)? {
            Ok(def) => raw_names::shown(&path_without_generics(&texts.ws.full_path(&def))).into_owned(),
            Err(place) => {
                let file = name_of(&place.file);
                let text = texts.text_now(&file)?;
                whole(texts, &file, &declared_at(&ridx_syntax::parse(&text), byte_of_place(&text, &place))?)?
            }
        };
        Some(Self::With(owner))
    }

    /// Whether `item` of the index has it. Its own path has no crate in front.
    fn is_of(&self, item: &WorkspaceSymbol<'_>) -> bool {
        let path = raw_names::shown(item.path);
        let below = |own: &str| own.split_once("::").filter(|(krate, _)| *krate == item.crate_name).map(|(_, below)| below.to_string());
        let has = |owner: &str| {
            path.match_indices(owner).any(|(at, _)| {
                let is_part = |next: char| next.is_alphanumeric() || matches!(next, '_' | ':');
                !path[..at].ends_with(is_part) && !path[at + owner.len()..].starts_with(|next| is_part(next) && next != ':')
            })
        };
        match self {
            // A macro with `#[macro_export]` is at the root of the crate, wherever it stands.
            Self::Whole(own) => below(own).is_some_and(|own| own == path || (item.kind == DefKind::Macro && !path.contains("::"))),
            Self::With(owner) => has(owner) || below(owner).is_some_and(|owner| has(&owner)),
        }
    }
}

/// The path of what `file` declares, and is in no `impl`.
fn whole(texts: Texts<'_>, file: &str, declared: &Declared<'_>) -> Option<String> {
    let module = live_db_for(texts.ws).lock().unwrap_or_else(|e| e.into_inner()).module_of(texts.ws, file, Some(texts.now))?;
    Some(std::iter::once(module.as_str()).chain(declared.names.iter().copied()).collect::<Vec<_>>().join("::"))
}

/// Whether another new text accounts for the indexed item.
fn is_elsewhere(texts: Texts<'_>, item: &WorkspaceSymbol<'_>, files: &[(&str, &Moved)]) -> bool {
    files.iter().any(|(file, moved)| {
        let tree = ridx_syntax::parse(&moved.now);
        let is_kind = |at: usize| declared_at(&tree, at).is_some_and(|declared| declared.kind == item.kind);
        raw_names::places(&moved.now, raw_names::of_token(item.name))
            .any(|name| is_kind(name.start) && NewPath::of(texts, file, &moved.now, name.start).is_some_and(|path| path.is_of(item)))
    })
}

/// Whether `before`, the file that declared `item`, still does.
fn is_there(item: &WorkspaceSymbol<'_>, before: &Moved, owner: Option<&str>) -> bool {
    let Some(line) = item.span.start_line().checked_sub(1).filter(|_| !before.now.is_empty()) else { return false };
    // On a line that was changed, something else can have the name.
    let is_it = |at: Place| kind_at(&ridx_syntax::parse(&before.now), byte_at(&before.now, at)) == Some(item.kind);
    let is_changed = || place_of_col(&before.indexed, line, item.span.start_col()).and_then(|at| before.name_now(at)).is_some_and(|(start, _)| is_it(start));
    before.line_now(line).is_some() || (owner.is_none_or(|owner| has_name(&before.now, owner)) && is_changed())
}

/// A call can move to another line when the editor wraps it. If its old line
/// is gone, check the changed lines for an occurrence the edits don't cover.
fn left_in_changes(texts: Texts<'_>, (file, moved): (&str, &Moved), (name, new): (&str, &New<'_>), old: (&str, u32, u32), renamed: &HashSet<(String, Place)>) -> bool {
    if !moved.now.contains(name) {
        return false;
    }
    let parsed = OnceCell::new();
    ridx_syntax::lex(&moved.now).iter().any(|token| {
        if !raw_names::is_token_of(token.text(&moved.now), name) {
            return false;
        }
        let byte = token.start as usize;
        if new.kind == DefKind::Fn && is_member(&moved.now, byte) {
            return false;
        }
        let at = place_in(&moved.now, byte);
        if !moved.is_new(at.0) || renamed.contains(&(file.to_owned(), at)) {
            return false;
        }
        // A new local binding can have the same spelling as the removed call.
        if new.kind != DefKind::Field {
            let doc = texts.now.get(file).unwrap_or_else(|| parsed.get_or_init(|| DocumentOverlay::new("", file, 0, moved.now.clone())));
            let (line, col) = doc.byte_to_char_line_col(byte);
            if doc.find_definition_at(line, col).is_some_and(|d| d.kind == DefKind::Local) {
                return false;
            }
        }
        // A replacement call may resolve to a different item.
        match texts.named_at(file, &moved.now, byte) {
            Some(Ok(def)) if !new.is_of_trait => (file_of(&def).as_str(), def.start_line, def.start_col) == old,
            Some(Err(place)) if !new.is_of_trait => place == new.place || new.also.contains(&place) || (name_of(&place.file).as_str(), place.line, place.col) == old,
            _ => true,
        }
    })
}

impl Sources {
    /// Whether the index has such uses of a `name` beside the places `renamed`. `new`: the item to be renamed.
    pub fn has_uses_left(&mut self, texts: Texts<'_>, (name, new): (&str, &New<'_>), renamed: &HashSet<(String, Place)>, conv: &mut PositionConverter) -> bool {
        let changed = self.changed(texts.ws, conv);
        let closed = changed.moved.iter().filter(|(file, _)| !texts.files.contains_key(file));
        let files: Vec<(&str, &Moved)> = texts.files.iter().map(|(file, moved)| (&**file, &**moved)).chain(closed.map(|(file, moved)| (&**file, &**moved))).collect();
        let moved = |file: &str| files.iter().find(|(of, _)| *of == file).map(|(_, moved)| *moved);
        // What a file that has an index declares anew was moved by an edit of its text.
        let own_file = name_of(&new.place.file);
        let Some(own) = moved(&own_file).filter(|own| own.is_unindexed) else { return false };
        let path = OnceCell::new();
        let alternate = other_place_of(&new.place.file);
        let from_old = OnceCell::new();
        let mut checked = HashMap::new();
        let mut is_left = |used: WorkspaceReference<'_>, old: (&str, u32, u32)| {
            let (file, line) = (name_of(&on_disk(used.resolved_path())), used.span.start_line().saturating_sub(1));
            let col = used.span.start_col();
            let disk;
            let (text, at) = match moved(&file) {
                Some(moved) => {
                    let Some(now) = moved.line_now(line) else {
                        let indexed = place_of_col(&moved.indexed, line, col)?;
                        let word = raw_names::token_at(&moved.indexed, byte_at(&moved.indexed, indexed))?;
                        if raw_names::of_token(&moved.indexed[word]) != name {
                            return Some(false);
                        }
                        let key = (file, old.0.to_owned(), old.1, old.2);
                        return Some(*checked.entry(key).or_insert_with_key(|(file, ..)| left_in_changes(texts, (file, moved), (name, new), old, renamed)));
                    };
                    (moved.now.as_str(), place_of_col(&moved.now, now, col)?)
                }
                None => {
                    disk = conv.text_of(&file)?;
                    (disk.as_str(), place_of_col(&disk, line, col)?)
                }
            };
            // A `use … as` can give it another one.
            let is_named = raw_names::token_at(text, byte_at(text, at)).is_some_and(|word| raw_names::of_token(&text[word]) == name);
            Some(is_named && !renamed.contains(&(file, at)))
        };
        texts.ws.exact_local_symbols_by_name(name).into_iter().filter(|item| item.kind == new.kind).any(|item| {
            let (file, owner) = (name_of(&on_disk(item.resolved_path())), owner_of(&item));
            let is_other = owner.as_ref().is_some_and(|owner| !has_name(&own.now, owner));
            if is_other {
                return false;
            }
            // A #[path] attribute can redirect the module even if its old file still has the name.
            let current = path.get_or_init(|| NewPath::of(texts, &own_file, &own.now, byte_of_place(&own.now, &new.place)));
            // An unsaved tab can keep the old module alive after a move on disk.
            let was_moved = || {
                let old = alternate.as_deref().filter(|old| *old == std::path::Path::new(&file))?;
                let before = moved(&file).filter(|before| !before.now.is_empty() && has_no_file(&std::fs::metadata(old)))?;
                let indexed = place_of_col(&before.indexed, item.span.start_line().checked_sub(1)?, item.span.start_col())?;
                let relocation = from_old.get_or_init(|| Moved::new(before.indexed.clone(), own.now.clone()));
                let (start, _) = relocation.name_now(indexed)?;
                Some(new.is_at(&own_file, own, start))
            };
            let same = current.as_ref().is_some_and(|path| path.is_of(&item)) || was_moved() == Some(true);
            if !same && moved(&file).is_none_or(|before| is_there(&item, before, owner.as_deref())) {
                return false;
            }
            let old = (file.as_str(), item.span.start_line(), item.span.start_col());
            let found = texts.ws.find_references_at(old.0, old.1, old.2);
            found.into_iter().flat_map(|found| found.references).any(|used| is_left(used, old) == Some(true)) && (same || !is_elsewhere(texts, &item, &files))
        })
    }
}
