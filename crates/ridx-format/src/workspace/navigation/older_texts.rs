/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Crates that do not build. The index has the last ones that did, and a file that others compile too can have had another text then: the places in that are none
//! of now. What such a crate has there is told by the paths of its items.

use super::same_declaration::declared;
use super::*;
use crate::format::{RefEntry, Written};
use crate::raw_names::is_token_of;
use std::collections::HashMap;

impl WorkspaceIndex {
    /// `def`, or what a crate has for it that was compiled with a later text of its file: its place in an older text is none of now.
    pub(crate) fn up_to_date<'a>(&'a self, def: ResolvedDefinition<'a>) -> ResolvedDefinition<'a> {
        let path = def.resolved_path();
        let Some((idx, _)) = self.outdated(&path).iter().find(|(idx, _)| Some(*idx) == def.reader_idx) else { return def };
        let in_file = self.path_in_file(*idx, &def);
        self.sharing(&path).iter().find_map(|&there| self.at_path_in_file(there, &def, &in_file)).unwrap_or(def)
    }

    /// What a shard has in a file with another text for `def`, whose path from the module that the file is is `in_file`.
    pub(super) fn at_path_in_file<'a>(&'a self, (idx, fid): (usize, u32), def: &ResolvedDefinition<'a>, in_file: &str) -> Option<ResolvedDefinition<'a>> {
        let reader = &self.readers[idx];
        let modules = self.modules_of_file_in(idx, &self.path_of_file(idx, reader.get_file(fid)).to_string_lossy());
        let below = modules.iter().map(|module| if module.is_empty() { in_file.to_string() } else { format!("{module}::{in_file}") });
        let paths: Vec<String> = below.map(|path| reader.from_root(&path).into_owned()).collect();
        let is_it = |entry: &DefEntry| entry.span().file_id() == fid && DefKind::from(entry.kind) == declared(def.kind) && !entry.is_reexport();
        let mut found = paths.iter().flat_map(|path| reader.definitions_at_path(path)).map(|(_, entry)| entry).filter(|entry| is_it(entry));
        let first = match found.next() {
            // The path of a variable is its name, which another function can have too.
            Some(_) if def.kind == DefKind::Local && found.next().is_some() => return None,
            None if in_file.contains('<') => {
                // `<common::Helper as common::Shown>::shown` has the module inside.
                let inside = self.unit_match.defs_in_file_up_to(idx, fid, u32::MAX).iter().filter_map(|&(_, _, number)| reader.definitions().get(number as usize));
                let mut modules = HashMap::new();
                inside.filter(|entry| is_it(entry)).find(|entry| self.path_below_file((idx, fid), reader.get_str(entry.path_offset()), &mut modules) == in_file)?
            }
            first => first?,
        };
        Some(ResolvedDefinition { kind: def.kind, ..self.make_resolved_definition(idx, first) })
    }

    /// Whether `r` is at a place that its file had in an older text.
    pub(super) fn is_outdated_place(&self, r: &WorkspaceReference<'_>) -> bool {
        if !self.shared().is_some_and(|shared| shared.has_older_texts()) {
            return false;
        }
        let there = self.outdated(&r.resolved_path());
        !there.is_empty() && r.unit_key.is_some_and(|unit| self.readers_for_unit_fast(unit).iter().any(|reader| there.iter().any(|(idx, _)| idx == reader)))
    }

    /// Adds the uses of `def` in the files that its crate has an older text of: where the text of now has something that another crate has under the same path from
    /// its root, as each test program its own `setup` for `crate::setup()` in `tests/common/mod.rs`.
    pub(super) fn add_from_older_texts<'a>(&'a self, def: &ResolvedDefinition<'a>, uses: &mut Vec<WorkspaceReference<'a>>) {
        let Some(idx) = def.reader_idx.filter(|&idx| !self.is_reader_external(idx)) else { return };
        for fid in self.outdated_in(idx) {
            let file = self.path_of_file(idx, self.readers[idx].get_file(fid));
            let path = self.path_from_root(idx, def.path);
            if self.named_under((idx, fid), (def.kind, &path), def.name).is_empty() {
                continue;
            }
            for &(other, fid) in self.sharing(&file) {
                let reader = &self.readers[other];
                for entry in self.named_under((other, fid), (def.kind, &path), def.name) {
                    uses.push(WorkspaceReference {
                        crate_name: reader.crate_name(),
                        file: reader.get_file(fid),
                        span: entry.span(),
                        kind: def.kind,
                        is_write: entry.is_write != 0,
                        is_macro_expansion: false,
                        written: entry.written(),
                        source_root: self.folder_of(other),
                        unit_key: self.unit_keys.get(other).and_then(|unit| unit.as_deref()),
                    });
                }
            }
        }
    }

    /// What the crates that have an older text of `file` have for `item`, which another one names there: that with its path from the root, when the file names it.
    pub(super) fn in_older_texts<'a>(&'a self, file: &Path, item: &ResolvedDefinition<'a>) -> Vec<ResolvedDefinition<'a>> {
        let Some(own) = item.reader_idx else { return Vec::new() };
        let path = self.path_from_root(own, item.path);
        let named = self.outdated(file).iter().filter_map(|&(idx, fid)| {
            let entry = self.named_under((idx, fid), (item.kind, &path), item.name).into_iter().next()?;
            Some(self.finalize_reader_resolution(idx, self.readers[idx].resolve_ref_definition(entry)))
        });
        named.collect()
    }

    fn path_from_root(&self, idx: usize, path: &str) -> String {
        item_path::to_root(path, self.readers[idx].crate_name()).to_string()
    }

    /// The names `name` in a file of a shard that stand for an item of its crate with the path `path` from the root.
    fn named_under(&self, (idx, fid): (usize, u32), (kind, path): (DefKind, &str), name: &str) -> Vec<&RefEntry> {
        let reader = &self.readers[idx];
        let path = item_path::full(path, reader.crate_name());
        let is_it = |entry: &&RefEntry| {
            let is_item = declared(DefKind::from(entry.kind)) == declared(kind) && !entry.is_macro_expansion() && entry.written() != Written::OtherName;
            let target = reader.get_str(entry.target_path_offset());
            is_item && is_token_of(target.rsplit("::").next().unwrap_or(target), name) && reader.complete(target) == path
        };
        reader.references_in_file(fid).iter().filter(is_it).collect()
    }
}
