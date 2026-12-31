/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items that macros declare by names of their own: `ChannelBuilder` for `#[derive(Builder)] struct Channel`. Each has the place of what it is made for, or
//! of the call.

use super::qualified_path::extract_impl_trait;
use super::trait_impl_refs::strip_generics;
use super::*;
use crate::raw_names::{is_token_of, is_width_of, token_at};
use crate::reader::is_synthetic_def_name;
use std::collections::HashSet;

/// Whether an item of `kind` is one that code can name.
pub(super) fn is_named(kind: DefKind) -> bool {
    use DefKind::*;
    let is_type = matches!(kind, Struct | StructCtor | Union | Enum | Variant | VariantCtor | Trait | TyAlias | AssocTy);
    is_type || matches!(kind, Mod | Macro | Fn | Const | Static | Field | AssocFn | AssocConst)
}

impl WorkspaceIndex {
    /// A derive on the struct itself runs again on the new fields. Other macros can still
    /// name the old fields or call the old constructor. Look up each unit's spelling.
    pub fn macro_uses_fields(&self, file: &str, header: std::ops::Range<(u32, u32)>, item: &LocationReferences<'_>, fields: &[&str]) -> bool {
        let files = self.resolved_reader_file_ids(file);
        let owners: HashSet<_> = files.iter().map(|&(i, _)| i).chain(item.target_reader_idx).collect();
        let units: HashSet<_> = owners.iter().map(|&i| self.readers[i].unit_key()).filter(|u| !u.is_empty()).chain(item.target_unit_key).collect();
        let full = self.complete_path(item.target_reader_idx, item.target_path);
        let mut paths: Vec<_> = fields.iter().map(|field| (format!("{full}::{field}"), DefKind::Field)).collect();
        // A proc macro may build the tuple without naming a single field.
        if fields.first() == Some(&"0") {
            paths.push((full.to_string(), DefKind::StructCtor));
        }
        self.readers.iter().enumerate().any(|(i, reader)| {
            if self.is_reader_external(i) {
                return false;
            }
            let uses = |path: &str, kind: DefKind| {
                let same = |r: &crate::RefEntry| {
                    let unit = reader.get_str(r.target_unit_offset());
                    let span = r.span();
                    let here = header.contains(&(span.start_line(), span.start_col())) && (span.end_line(), span.end_col()) <= header.end && files.contains(&(i, span.file_id()));
                    !here && r.kind == kind as u8 && (unit.is_empty() || units.contains(unit))
                };
                reader.names_in_macros_of(path).iter().any(same) || reader.references_by_macros(path).into_iter().any(same)
            };
            paths.iter().any(|(p, kind)| {
                if uses(p, *kind) {
                    return true;
                }
                if !owners.contains(&i) {
                    return false;
                }
                let local = reader.recorded(p);
                local != p.as_str() && uses(&local, *kind)
            })
        })
    }

    /// Whether `file` has an item that a macro makes by a name that `is_one` holds for, or one that is called `name`.
    pub fn can_have_made(&self, file: &str, name: &str, is_one: impl Fn(&str) -> bool) -> bool {
        self.resolved_reader_file_ids(file).into_iter().filter(|(idx, _)| !self.is_reader_external(*idx)).any(|(idx, fid)| {
            let reader = &self.readers[idx];
            let defs = self.unit_match.defs_in_file_up_to(idx, fid, u32::MAX).iter().filter_map(|&(_, _, number)| reader.definitions().get(number as usize));
            defs.filter(|def| is_named(DefKind::from(def.kind))).any(|def| {
                let (span, own) = (def.span(), reader.get_str(def.name_offset()));
                // At the name of another item it is as wide as that.
                let is_made = || def.is_macro_expansion() || !is_width_of((span.end_col() - span.start_col().min(span.end_col())) as usize, own);
                own == name || is_one(own) && is_made() && !reader.get_str(def.path_offset()).starts_with('<')
            })
        })
    }

    /// Where macros use or implement `def`, or what is renamed with it, by a name in their own code: a file, a line and a column of each such place.
    pub fn written_by_macros<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<(PathBuf, u32, u32)> {
        let place = |r: &WorkspaceReference<'_>| (r.resolved_path(), r.span.start_line(), r.span.start_col());
        let mut found: Vec<_> = Vec::new();
        // An item of an implementation is renamed with that of the trait.
        let def = self.find_trait_item_declaration(def).unwrap_or_else(|| def.clone());
        for def in self.all_renamed(&def).iter().flat_map(|def| self.declarations_of(def)) {
            let uses = self.find_uses(def.path, def.unit_key, Some((def.file, def.start_line, def.kind, def.name)), true);
            found.extend(uses.iter().map(place));
            found.extend(self.implemented_by_macros(&def));
        }
        found.sort();
        found.dedup();
        found
    }

    /// Whether a macro makes `def`, and the index has nothing else that is called so. The text around a use of such an item tells nothing of it.
    pub fn is_made_alone(&self, def: &ResolvedDefinition<'_>) -> bool {
        let is_it = |symbol: &WorkspaceSymbol<'_>| {
            let place = (symbol.span.start_line(), symbol.span.start_col());
            matches!(symbol.kind, DefKind::Impl | DefKind::Use)
                || symbol.path == def.path && place == (def.start_line, def.start_col) && symbol.resolved_path() == def.resolved_path()
        };
        self.is_made(def) && self.exact_symbols_by_name(def.name.rsplit("::").next().unwrap_or(def.name)).iter().all(is_it)
    }

    /// Where macros implement `def`, an item of a trait, or use the one of an implementation: `<Square as Draw>::draw`.
    fn implemented_by_macros(&self, def: &ResolvedDefinition<'_>) -> Vec<(PathBuf, u32, u32)> {
        let is_item = matches!(def.kind, DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy);
        let container = def.path.rsplit_once("::").filter(|_| is_item).and_then(|(of, _)| self.resolve_workspace_trait_container(of, def.reader_idx, false));
        let Some((idx, local, global)) = container else { return Vec::new() };
        let of_trait = self.trait_named_as((idx, &local), &global);
        let (cache, mut found) = (self.rename_cache(), Vec::new());
        let mut add = |idx: u32, kind: u8, path: u32, span: crate::format::Span| {
            let (idx, reader) = (idx as usize, &self.readers[idx as usize]);
            let is_of_trait = || extract_impl_trait(reader.get_str(path)).is_some_and(|of| self.is_named(idx, strip_generics(of), &of_trait));
            if DefKind::from(kind) == def.kind && !self.is_outdated((idx, span.file_id())) && is_of_trait() {
                found.push((self.path_of_file(idx, reader.get_file(span.file_id())), span.start_line(), span.start_col()));
            }
        };
        for &(idx, number) in cache.assoc_defs_by_macros.get(def.name).into_iter().flatten() {
            let own = &self.readers[idx as usize].definitions()[number as usize];
            add(idx, own.kind, own.path_offset(), own.span());
        }
        for &(idx, number) in cache.assoc_refs_by_macros.get(def.name).into_iter().flatten() {
            let r = &self.readers[idx as usize].references()[number as usize];
            add(idx, r.kind, r.target_path_offset(), r.span());
        }
        found
    }

    /// The crate with procedural macros of the workspace that has the file `file`.
    pub fn crate_of_procedural_macros(&self, file: &Path) -> Option<String> {
        let is_it = |idx: usize, file_id: u32| self.path_of_file(idx, self.readers[idx].get_file(file_id)) == file;
        let cache = self.rename_cache();
        let known =
            cache.proc_macro_files.iter().find(|known| Path::new(&known.file_path) == file || known.reader_idx.zip(known.file_id).is_some_and(|(idx, file)| is_it(idx, file)));
        known.map(|known| known.crate_name.clone())
    }

    /// The files of the crate `of` with procedural macros of the workspace, each with its text.
    pub fn files_of_procedural_macros(&self, of: &str) -> Vec<(PathBuf, String)> {
        let cache = self.rename_cache();
        let path = |file: &crate::workspace::rename_parse::ProcMacroSourceFile| match file.reader_idx.zip(file.file_id) {
            Some((idx, fid)) => self.path_of_file(idx, self.readers[idx].get_file(fid)),
            None => PathBuf::from(&file.file_path),
        };
        cache.proc_macro_files.iter().filter(|file| file.crate_name == of).map(|file| (path(file), file.content.clone())).collect()
    }

    /// The crates with procedural macros of the workspace that have the macros which the text names at a place. A derive can have the name of a trait there.
    pub fn crates_of_macros_at(&self, file: &str, line: u32, col: u32) -> Vec<String> {
        let mut found = Vec::new();
        for (idx, fid) in self.resolved_reader_file_ids(file) {
            let reader = &self.readers[idx];
            let named = reader.references_at_start(fid, line, col).iter().filter(|entry| DefKind::from(entry.kind) == DefKind::Macro && !entry.is_macro_expansion());
            let files = named.map(|entry| self.finalize_reader_resolution(idx, reader.resolve_ref_definition(entry)).resolved_path());
            found.extend(files.filter_map(|file| self.crate_of_procedural_macros(&file)));
        }
        found
    }

    /// The items that `file` declares by what the index has, each path once, and whether the text `text`, the one that was indexed, has its name at its place. Where it
    /// has not, a macro made it. The items of a trait that one implements are left out: they have their names from there.
    pub fn declared_in<'a>(&'a self, file: &str, text: &str) -> Vec<(ResolvedDefinition<'a>, bool)> {
        // A byte order mark is no column to the compiler.
        let lines: Vec<&str> = text.strip_prefix('\u{feff}').unwrap_or(text).lines().collect();
        let (mut seen, mut found) = (HashSet::new(), Vec::new());
        for (idx, fid) in self.resolved_reader_file_ids(file) {
            if self.is_reader_external(idx) {
                continue;
            }
            let reader = &self.readers[idx];
            for &(_, line, number) in self.unit_match.defs_in_file_up_to(idx, fid, u32::MAX) {
                let Some(def) = reader.definitions().get(number as usize) else { continue };
                let (kind, name, path) = (DefKind::from(def.kind), reader.get_str(def.name_offset()), reader.get_str(def.path_offset()));
                if !is_named(kind) || is_synthetic_def_name(kind, name) || path.is_empty() || path.starts_with('<') || !seen.insert((def.kind, path)) {
                    continue;
                }
                let start = lines.get(line as usize - 1).and_then(|line| line.char_indices().nth(def.span().start_col() as usize - 1).map(|(start, _)| (*line, start)));
                let is_there = |(line, start): (&str, usize)| token_at(line, start).is_some_and(|at| at.start == start && is_token_of(&line[at], name));
                found.push((self.make_resolved_definition(idx, def), !def.is_macro_expansion() && start.is_some_and(is_there)));
            }
        }
        found
    }
}
