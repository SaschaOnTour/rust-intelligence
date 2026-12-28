/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the index knows of a name that a `use … as` gives. It has no entry for such a name, only the uses of what it stands for.

use super::*;
use crate::format::{RefEntry, Written};
use std::collections::HashSet;

impl WorkspaceIndex {
    /// Whether the name at this place of `file`, a line and a column from 1, is one that a `use … as` gives.
    pub fn has_another_name_at(&self, file: &str, line: u32, col: u32) -> bool {
        let is_other = |r: &RefEntry| r.written() == Written::OtherName;
        self.resolved_reader_file_ids(file).into_iter().any(|(idx, fid)| self.readers[idx].references_at_start(fid, line, col).iter().any(is_other))
    }

    /// The uses of all that the name at this place of `file`, a line and a column from 1, stands for: a `use` can bring in a type, a
    /// function and a macro by one name. Each place once.
    pub fn references_of_name_at(&self, file: &str, line: u32, col: u32) -> Vec<WorkspaceReference<'_>> {
        let mut targets: Vec<ResolvedDefinition<'_>> = Vec::new();
        for (idx, fid) in self.resolved_reader_file_ids(file) {
            let reader = &self.readers[idx];
            for r in reader.references_at_start(fid, line, col).iter().filter(|r| is_item_named(r)) {
                let target = self.finalize_reader_resolution(idx, reader.resolve_ref_definition(r));
                let is_it = |known: &ResolvedDefinition<'_>| (known.path, known.kind, known.start_line, known.file) == (target.path, target.kind, target.start_line, target.file);
                if !targets.iter().any(is_it) {
                    targets.push(target);
                }
            }
        }
        let (mut uses, mut seen) = (Vec::new(), HashSet::new());
        for target in &targets {
            uses.extend(self.references_of_item(target));
        }
        uses.retain(|r| seen.insert((r.resolved_path(), r.span.start_line(), r.span.start_col())));
        uses
    }

    /// The item, by its path with the crate, that a crate has at this place of `file` by its own name. Of a file that several crates compile another one can have it
    /// from a `use … as`.
    pub fn named_itself_at(&self, file: &str, line: u32, col: u32) -> Option<String> {
        self.sharing_asked(file).iter().find_map(|&(idx, fid)| {
            let reader = &self.readers[idx];
            let named = reader.references_at_start(fid, line, col).iter().find(|r| r.written() == Written::Name && !r.is_macro_expansion())?;
            Some(reader.complete(reader.get_str(named.target_path_offset())).into_owned())
        })
    }

    /// What the name at this place of `file`, a line and a column from 1, stands for in a crate that has it from another `use … as` than those of the shards
    /// `givers`, and from no crate of these.
    pub fn given_by_none_of(&self, givers: &[usize], file: &str, (line, col): (u32, u32)) -> Option<String> {
        self.sharing_asked(file).iter().find_map(|&(idx, fid)| {
            let has_it = |&giver: &usize| self.are_of_one_crate(idx, giver) || self.is_reader_in_dep_graph(&[idx], giver);
            let reader = &self.readers[idx];
            let given = reader.references_at_start(fid, line, col).iter().find(|r| r.written() == Written::OtherName && !r.is_macro_expansion())?;
            (!givers.iter().any(has_it)).then(|| reader.complete(reader.get_str(given.target_path_offset())).into_owned())
        })
    }

    /// Whether a crate has the name at this place of `file`, a line and a column from 1, from a `use … as` of the shards `givers`, and none of its own of the
    /// shards `others`, which were found to give it.
    pub fn is_given_apart(&self, file: &str, (line, col): (u32, u32), givers: &[usize], others: &[usize]) -> bool {
        self.sharing_asked(file).iter().any(|&(idx, fid)| {
            let is_given = self.readers[idx].references_at_start(fid, line, col).iter().any(|r| r.written() == Written::OtherName && !r.is_macro_expansion());
            let is_own = |giver: &usize| self.are_of_one_crate(idx, *giver);
            is_given && givers.iter().any(is_own) && !others.iter().any(is_own)
        })
    }

    /// Whether several crates compile `file`.
    pub fn are_several_at(&self, file: &str) -> bool {
        self.sharing_asked(file).len() > 1
    }

    /// The uses of `item`, by whatever name, without those that go with it in a rename.
    pub fn references_of_item<'a>(&'a self, item: &ResolvedDefinition<'a>) -> Vec<WorkspaceReference<'a>> {
        self.uses_of(item)
    }

    /// The module that the name at this place stands for, by its path with the crate: one for each crate that has another one there, as `crate` in a file of several.
    pub fn modules_named_at(&self, file: &str, line: u32, col: u32) -> Vec<String> {
        let mut paths = Vec::new();
        for (idx, fid) in self.resolved_reader_file_ids(file) {
            let reader = &self.readers[idx];
            let module = reader.references_at_start(fid, line, col).iter().find(|r| DefKind::from(r.kind) == DefKind::Mod && !r.is_macro_expansion());
            let path = module.map(|module| reader.complete(reader.get_str(module.target_path_offset())).into_owned());
            paths.extend(path.filter(|path| !paths.contains(path)));
        }
        paths
    }
}

/// Whether `r` is of an item that the source names there.
fn is_item_named(r: &RefEntry) -> bool {
    let is_item =
        !matches!(DefKind::from(r.kind), DefKind::Local | DefKind::Field | DefKind::TyParam | DefKind::ConstParam | DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy);
    // A `self` in the braces of a `use` is not told to be a name.
    is_item && (!r.is_macro_expansion() || r.written() == Written::Name)
}
