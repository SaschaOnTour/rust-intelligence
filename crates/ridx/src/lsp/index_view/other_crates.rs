/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names in new text of a file that several crates compile. In each of these a name can stand for something of its own, as `crate::own` in
//! `tests/common/mod.rs`, and the live engine reads the file for one of them.

use super::alternatives::{now, In};
use super::found::documents_of;
use super::givers::place_in;
use super::places::{place, Place, Span};
use super::target::Item;
use super::typed::{file_of, is_item, name_of, Same, Texts, Told, Uses};
use super::uses::is_external;
use super::{byte_at, edited, IndexView, World};
use crate::lsp::navigation::{live_db_for, SharedLiveDb};
use crate::lsp::position_converter::{Moved, PositionConverter};
use crate::lsp::protocol::uri_to_path;
use ridx_format::{raw_names, RenameRefusal, WorkspaceIndex};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

/// What the live engine is asked is about the code of one unit until this is dropped.
struct InUnit(SharedLiveDb);

impl InUnit {
    fn of(ws: &WorkspaceIndex, unit: usize) -> Self {
        let live = live_db_for(ws);
        live.lock().unwrap_or_else(|e| e.into_inner()).ask_in(Some(unit));
        Self(live)
    }
}

impl Drop for InUnit {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).ask_in(None);
    }
}

impl<'a> Texts<'a> {
    /// Whether another one of `crates`, those that compile the file with the text `text`, can have something else where one has `item`.
    fn can_be_another(&self, crates: &[usize], text: &str, item: &Item<'_>) -> bool {
        let file = item.as_ref().map_or_else(|place| name_of(&place.file), file_of);
        let there = self.ws.crates_sharing(&file);
        let is_in_all = || crates.iter().all(|&own| there.iter().any(|&other| self.ws.are_of_one_crate(own, other)));
        let is_of_one = || item.as_ref().map_or(true, |def| def.reader_idx.is_some_and(|unit| crates.iter().any(|&own| self.ws.are_of_one_crate(own, unit))));
        // An item of a library too can be what each of them has under a path of its own.
        !is_external(self.ws, item) && !is_in_all() && (is_of_one() || ["crate", "super"].iter().any(|word| text.contains(word)))
    }

    /// What the names at the bytes `names` of `text`, the file `file`, stand for in the crates that compile it, each with the place of the name. Those that
    /// are one item in all of them are left out.
    fn in_each_crate(&self, file: &str, text: &str, names: &[usize]) -> Vec<(usize, Item<'a>)> {
        let crates = self.ws.crates_sharing(file);
        let of_first = |&at: &usize| self.item_there((file, text, at), true).is_none_or(|item| self.can_be_another(&crates, text, &item));
        let names: Vec<usize> = names.iter().copied().filter(|at| !crates.is_empty() && of_first(at)).collect();
        let mut found = Vec::new();
        for &unit in crates.iter().filter(|_| !names.is_empty()) {
            let _there = InUnit::of(self.ws, unit);
            found.extend(names.iter().filter_map(|&at| Some((at, self.item_there((file, text, at), true)?))));
        }
        found
    }
}

impl Uses<'_> {
    /// Tells the names of `told`, those in new text of `moved`, the file `file`, for the other crates that compile it. `can_differ`: those that were not found to
    /// stand for one item in all of them.
    pub fn tell_in_other_crates(&self, (file, moved): (&str, &Moved), told: &mut Told, can_differ: &HashSet<Span>, conv: &mut PositionConverter) {
        let is_open = |(span, same): &&mut (Span, Same)| !matches!(same, Same::Yes | Same::Declared) && can_differ.contains(span);
        let lines: BTreeSet<u32> = told.iter_mut().filter(is_open).map(|((start, _), _)| start.0).collect();
        if lines.is_empty() {
            return;
        }
        for unit in self.texts.ws.crates_sharing(file) {
            let _there = InUnit::of(self.texts.ws, unit);
            let there = self.told(file, moved, |line, _| lines.contains(&line), conv);
            for (span, same) in there.into_iter().filter(|(_, same)| matches!(same, Same::Yes | Same::Declared)) {
                told.iter_mut().filter(is_open).filter(|(known, _)| *known == span).for_each(|(_, known)| *known = same);
            }
        }
    }

    /// Whether the name at the byte `at` of `text`, the file `file`, stands for the item in one of several crates that compile it.
    pub fn is_use_in_another_crate(&self, (file, text, at): (&str, &str, usize), conv: &mut PositionConverter) -> bool {
        let mut is_use = |unit| {
            let _there = InUnit::of(self.texts.ws, unit);
            self.texts.target_at(file, text, at).is_some_and(|found| self.is_target(found, conv) != Same::No)
        };
        self.texts.ws.crates_sharing(file).into_iter().any(&mut is_use)
    }

    /// Whether the name at `span` of `moved`, the file `file` that `crates` compile, can stand for something else than `item` in another one of them.
    pub fn can_differ(&self, crates: &[usize], moved: &Moved, item: &Item<'_>) -> bool {
        !crates.is_empty() && self.texts.can_be_another(crates, &moved.now, item)
    }
}

impl IndexView {
    /// What the edits of `answer` in new text name in other crates that compile the file, each with where that is declared now. `seen`: the edits that were
    /// looked at.
    pub(super) fn in_other_crates(&self, answer: &Value, seen: &mut HashSet<In>, world: &mut World<'_>) -> BTreeMap<In, RenameRefusal> {
        let files = edited(world.mr, world.ov);
        let mut others = BTreeMap::new();
        for (uri, edits) in documents_of(answer) {
            let file = uri_to_path(uri);
            let (Some(moved), Some(ws)) = (files.get(&file), world.mr.find_workspace_for_path(Path::new(&file))) else { continue };
            let starts = edits.as_array().into_iter().flatten().filter_map(|edit| place(&edit["range"]["start"]));
            let starts: Vec<Place> = starts.filter(|&at| moved.is_new(at.0) && seen.insert((file.clone(), at))).collect();
            if starts.is_empty() || !ws.are_several_at(&file) {
                continue;
            }
            let text = now(&file, world);
            let texts = Texts { ws, now: world.ov, files: &files };
            let names: Vec<usize> = starts.iter().map(|&at| byte_at(&text, at)).collect();
            for (at, item) in texts.in_each_crate(&file, &text, &names) {
                let (kind, declared) = match &item {
                    Ok(def) => (def.kind, texts.place_now(def)),
                    Err(place) => (texts.new_at(place.clone()).kind, Some(place.clone())),
                };
                let Some(declared) = declared.filter(|_| is_item(kind) && !is_external(ws, &item)) else { continue };
                let declared_in = name_of(&declared.file);
                let Some(there) = texts.text_now(&declared_in) else { continue };
                let name = raw_names::token_at(&text, at).map_or("", |name| raw_names::of_token(&text[name]));
                let start = super::byte_of_place(&there, &declared);
                // One that has another name is given this one by a `use`.
                if !raw_names::token_at(&there, start).is_some_and(|token| raw_names::is_token_of(&there[token], name)) {
                    continue;
                }
                let other = item.as_ref().map_or_else(|place| format!("what line {} of {} declares", place.line, name_of(&place.file)), |def| ws.full_path(def).into_owned());
                let line = place_in(&text, at).0 + 1;
                others.insert((declared_in, place_in(&there, start)), RenameRefusal::NameInSharedFile { name: name.to_string(), file: file.clone(), line, other });
            }
        }
        others
    }
}
