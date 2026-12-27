/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Tables that several maps of a crate have in common. In another configuration most modules have the same names.

use std::collections::hash_map::{HashMap, Iter};
use std::ops::{Deref, DerefMut, Index, Range};
use std::sync::{Arc, Weak};

use super::def_map::{CrateDefMap, ModuleScope};
use super::ident_key::IdentKey;
use super::per_ns::{PerNs, ResolvedBinding};
use super::use_tree::UseArena;

/// A table that is copied only by the one who changes it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shared<T>(Arc<T>);

impl<T: PartialEq> Shared<T> {
    /// Takes the table of `other` in place of its own when both have the same in them. Returns whether it has that one.
    fn share(&mut self, other: &Self) -> bool {
        if !Arc::ptr_eq(&self.0, &other.0) {
            if self.0 != other.0 {
                return false;
            }
            self.0 = Arc::clone(&other.0);
        }
        true
    }
}

/// Strings one behind the other. The ones that a crate has as it was indexed are there once for all of its maps.
#[derive(Clone, Debug, Default)]
pub(super) struct Strings {
    known: Arc<str>,
    own: String,
}

impl Strings {
    /// Adds `string`. Returns where it starts and ends.
    pub fn add(&mut self, string: &str) -> (u32, u32) {
        let start = (self.known.len() + self.own.len()) as u32;
        self.own.push_str(string);
        (start, start + string.len() as u32)
    }

    /// Makes those that are there the ones that each clone has in common with this.
    pub fn share(&mut self) {
        if !self.own.is_empty() {
            self.known = [&*self.known, &*self.own].concat().into();
            self.own = String::new();
        }
    }
}

impl Index<Range<usize>> for Strings {
    type Output = str;

    #[inline]
    fn index(&self, range: Range<usize>) -> &str {
        let known = self.known.len();
        if range.start < known {
            &self.known[range]
        } else {
            &self.own[range.start - known..range.end - known]
        }
    }
}

/// The tables of names that the maps of a crate have, by what is in them.
pub(super) type Tables = HashMap<u64, Weak<HashMap<IdentKey, PerNs>>>;

/// The same number for tables with the same names, in any order.
fn number_of(table: &HashMap<IdentKey, PerNs>) -> u64 {
    let of_name = |(name, found): (&IdentKey, &PerNs)| {
        let bindings = [found.types, found.values, found.macros].map(|b| b.map_or(0, |b| (u64::from(b.def.index) << 32) ^ (u64::from(b.def.krate.0) << 16) ^ u64::from(b.local.0)));
        let bytes = name.as_bytes().iter().map(|&byte| u64::from(byte));
        bytes.chain(bindings).fold(0xcbf2_9ce4_8422_2325, |hash: u64, part| (hash ^ part).wrapping_mul(0x0000_0100_0000_01b3))
    };
    table.iter().map(of_name).fold(table.len() as u64, u64::wrapping_add)
}

impl<T> From<T> for Shared<T> {
    fn from(table: T) -> Self {
        Self(Arc::new(table))
    }
}

impl<T> Deref for Shared<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> DerefMut for Shared<T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        Arc::make_mut(&mut self.0)
    }
}

impl<'a, K, V> IntoIterator for &'a Shared<HashMap<K, V>> {
    type Item = (&'a K, &'a V);
    type IntoIter = Iter<'a, K, V>;

    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

impl CrateDefMap {
    /// Takes the tables that the same modules have in `clean`, the map of the crate as it was indexed, and in others: `tables` has theirs.
    pub(super) fn share_names(&mut self, clean: &Self, tables: &mut Tables) {
        self.prelude.share(&clean.prelude);
        for (at, scope) in self.scopes.iter_mut().enumerate() {
            let known = clean.scopes.get(at);
            if !known.is_some_and(|known| scope.entries.share(&known.entries)) {
                let known = tables.entry(number_of(&scope.entries)).or_default();
                match known.upgrade().filter(|known| **known == *scope.entries) {
                    Some(same) => scope.entries = Shared(same),
                    None => *known = Arc::downgrade(&scope.entries.0),
                }
            }
            let Some(known) = known else { continue };
            scope.by_place.share(&known.by_place);
            if scope.visible_traits == known.visible_traits && scope.visible_traits_sorted == known.visible_traits_sorted {
                (scope.visible_traits, scope.visible_traits_sorted) = (Arc::clone(&known.visible_traits), Arc::clone(&known.visible_traits_sorted));
            }
        }
    }

    /// Forgets the imports, which are not asked for any more once the names of the modules are known.
    pub(super) fn forget_imports(&mut self) {
        (self.uses, self.resolved_uses, self.diagnostics) = (UseArena::default(), Vec::new(), Vec::new());
    }

    /// About how many bytes this takes, without the tables that it shares with `known`.
    pub fn size_beside(&self, known: &Self) -> usize {
        let mut macros: Vec<*const HashMap<IdentKey, ResolvedBinding>> = Vec::new();
        let mut of_tables = |(at, scope): (usize, &ModuleScope)| {
            let (known, mut size) = (known.scopes.get(at), 0);
            if known.is_none_or(|known| !Arc::ptr_eq(&scope.entries.0, &known.entries.0)) {
                // Each map that has it takes a part.
                size += scope.entries.capacity() * size_of::<(IdentKey, PerNs)>() / Arc::strong_count(&scope.entries.0);
            }
            let table = Arc::as_ptr(&scope.by_place.0);
            if known.is_none_or(|known| Arc::as_ptr(&known.by_place.0) != table) && !macros.contains(&table) {
                macros.push(table);
                size += scope.by_place.capacity() * size_of::<(IdentKey, ResolvedBinding)>();
            }
            if known.is_none_or(|known| !Arc::ptr_eq(&scope.visible_traits, &known.visible_traits)) {
                size += 2 * size_of_val(&*scope.visible_traits);
            }
            size
        };
        let tables: usize = self.scopes.iter().enumerate().map(&mut of_tables).sum();
        let is_own = |is_shared: bool| usize::from(!is_shared);
        let tree = is_own(Arc::ptr_eq(&self.mod_tree, &known.mod_tree)) * (size_of_val(&*self.mod_tree.modules) + self.mod_tree.strings.len());
        let prelude = is_own(Arc::ptr_eq(&self.prelude.0, &known.prelude.0)) * self.prelude.capacity() * size_of::<(IdentKey, PerNs)>();
        let lists = size_of_val(&*self.scopes) + size_of_val(&*self.items) + size_of_val(&*self.local_impls.impls) + size_of_val(&*self.local_impls.assoc_items);
        tables + tree + prelude + lists + self.item_strings.own.len() + self.local_impls.strings.len()
    }
}
