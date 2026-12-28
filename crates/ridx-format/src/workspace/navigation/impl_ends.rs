/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The definitions named by the compiler path of an impl.

use super::impl_parse::{parse_impl_def_path, strip_tail_generics};
use super::*;

impl WorkspaceIndex {
    /// Paths used to look up the nominal ends of an impl, before resolving them in their unit.
    pub fn impl_paths(path: &str) -> Option<(&str, &str)> {
        let (tr, ty) = parse_impl_def_path(path);
        Some((strip_tail_generics(ty), strip_tail_generics(tr?)))
    }

    /// A trait can be implemented for a slice, tuple or type parameter, with no definition on the type side.
    pub fn impl_ends(&self, unit: usize, path: &str) -> Option<(Option<ResolvedDefinition<'_>>, ResolvedDefinition<'_>)> {
        let (ty, tr) = Self::impl_paths(path)?;
        Some((self.impl_end(unit, ty, false), self.impl_end(unit, tr, true)?))
    }

    fn impl_end(&self, unit: usize, path: &str, is_trait: bool) -> Option<ResolvedDefinition<'_>> {
        let reader = self.readers.get(unit)?;
        let accepts = |kind| if is_trait { kind == DefKind::Trait } else { matches!(kind, DefKind::Struct | DefKind::Enum | DefKind::Union) };
        // An import of the derive macro and the trait itself share a path. Check every definition there.
        let mut found = None;
        let mut inspect = |idx: usize, key: &str| {
            for (id, entry) in self.readers[idx].definitions_at_path(key) {
                if entry.is_reexport() || !accepts(DefKind::from(entry.kind)) {
                    continue;
                }
                let def = self.definition_by_number(idx, id)?;
                let place = |d: &ResolvedDefinition<'_>| (d.resolved_path(), d.start_line, d.start_col);
                if found.as_ref().is_some_and(|other| place(other) != place(&def)) {
                    return None;
                }
                found = Some(def);
            }
            Some(())
        };
        if !path.contains("::") {
            inspect(unit, path)?;
            inspect(unit, &format!("{}::{path}", reader.crate_name()))?;
            return found;
        }
        let full = reader.complete(path);
        let krate = full.split("::").next()?;
        if krate == reader.crate_name() {
            inspect(unit, path)?;
            if path != full {
                inspect(unit, &full)?;
            }
        } else {
            for &idx in self.readers_for_crate_fast(krate).iter() {
                let key = self.readers[idx].recorded(&full);
                inspect(idx, &key)?;
                if key != full {
                    inspect(idx, &full)?;
                }
            }
        }
        found.or_else(|| self.find_definition_by_path(&full).map(|d| self.trait_over_derive(d)).filter(|d| accepts(d.kind) && self.full_path(d) == full))
    }
}
