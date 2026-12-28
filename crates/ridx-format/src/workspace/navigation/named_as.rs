/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the crates of a workspace call an item. Its path does not say which item it is: the library and a program of a package can have one name, and so
//! can the tests of two packages, and each of them declares its own.

use super::trait_impl_refs::is_one_of;
use super::*;
use std::borrow::Cow;
use std::cell::OnceCell;

/// The names of an item, and the crates that can mean it by them.
pub(super) struct NamedAs {
    /// Its complete paths: one for each crate that compiles its file, or all under which an item of the standard library is known.
    pub paths: Vec<String>,
    /// The shards of the crates that declare it. None for an item of no crate of the workspace, whose path is enough.
    declared_in: Vec<usize>,
    /// Whether the crate of each shard uses one of these.
    uses: Vec<OnceCell<bool>>,
}

impl WorkspaceIndex {
    /// The item with the complete paths `paths`, which the crates that compile its file have as `declared`.
    pub(super) fn named_as(&self, paths: Vec<String>, declared: &[ResolvedDefinition<'_>]) -> NamedAs {
        let having: Vec<usize> = declared.iter().filter_map(|def| def.reader_idx).filter(|&idx| !self.is_reader_external(idx)).collect();
        // A library is compiled with its unit tests too, and once more for other features.
        let is_one = |idx: &usize| having.iter().any(|&of| self.are_of_one_crate(of, *idx));
        let declared_in = (0..self.readers.len()).filter(is_one).collect();
        NamedAs { paths, declared_in, uses: vec![OnceCell::new(); self.readers.len()] }
    }

    /// Whether `path`, written by the crate of reader `idx`, is the one of `item`.
    pub(super) fn is_named(&self, idx: usize, path: &str, item: &NamedAs) -> bool {
        let reader = &self.readers[idx];
        // A crate writes its own items from its root.
        let is_own = || matches!(reader.complete(path), Cow::Owned(_)) || item_path::is_full(path, reader.crate_name()) && reader.find_definition_by_path(path).is_some();
        let is_it = || match item.declared_in.contains(&idx) {
            true => !self.links_namesake(idx) || is_own(),
            false => item.declared_in.is_empty() || !is_own() && self.can_use(idx, item),
        };
        is_one_of(reader, path, &item.paths) && is_it()
    }

    /// Whether the crate of reader `idx` declares `item` or uses a crate that does.
    pub(super) fn can_use(&self, idx: usize, item: &NamedAs) -> bool {
        let is_told = || self.reader_dependencies.get(idx).is_some_and(|all| !all.is_empty()) || self.reader_extern_units.get(idx).is_some_and(|all| !all.is_empty());
        let uses = || !is_told() || item.declared_in.iter().any(|&of| self.is_reader_in_dep_graph(&[idx], of));
        item.declared_in.is_empty() || item.declared_in.contains(&idx) || *item.uses[idx].get_or_init(uses)
    }
}
