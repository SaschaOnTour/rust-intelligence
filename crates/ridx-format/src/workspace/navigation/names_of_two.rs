/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A type, a function and a macro can have one name in a module, and `use life::Life;` brings all of them. When one gets another name, the `use` gets it too and
//! has to find the others under it.

use super::renamed_together::Other;
use super::*;
use crate::format::{RefEntry, Written};
use crate::workspace::code_before::{code_before, module_before};
use crate::workspace::root_items::{is_item_of_module, Namespace};
use crate::workspace::RenameRefusal;
use std::collections::{HashMap, HashSet};

/// How a message calls an item of this kind.
fn word_for(kind: DefKind) -> &'static str {
    match kind {
        DefKind::Mod => "the module",
        DefKind::Fn => "the function",
        DefKind::Macro => "the macro",
        DefKind::Const | DefKind::Static => "the constant",
        _ => "the type",
    }
}

/// Whether items of these kinds can have one name in a module.
pub(super) fn are_apart(one: DefKind, other: DefKind) -> bool {
    is_item_of_module(one) && is_item_of_module(other) && Namespace::of(one) != Namespace::of(other)
}

/// An item that keeps its name, in a `use` that brings what is renamed too.
struct Staying {
    path: String,
    /// The module that has the `use`.
    module: Option<String>,
    refusal: RenameRefusal,
}

impl WorkspaceIndex {
    /// Whether there is another item with the name of `def`, here or in a dependency, that one `use` can bring together with it.
    pub(super) fn has_namesake_apart(&self, def: &ResolvedDefinition<'_>) -> bool {
        is_item_of_module(def.kind) && self.exact_symbols_by_name(def.name).iter().any(|symbol| are_apart(def.kind, symbol.kind))
    }

    /// Whether the file that has `brought`, a name in a `use`, uses its target by the name that this brings in: with no path in front, and in another module than
    /// `own`, that of the target.
    fn is_used_through(&self, (idx, fid): (usize, u32), brought: &RefEntry, own: &str) -> bool {
        let reader = &self.readers[idx];
        // An exported macro has a path in the root of its crate and one in its module.
        let place = |r: &RefEntry| (r.target_line(), r.target_file_offset());
        let is_target = |r: &RefEntry| r.kind == brought.kind && (r.target_path_offset() == brought.target_path_offset() || r.target_line() > 0 && place(r) == place(brought));
        let start = |r: &RefEntry| (r.span().start_line(), r.span().start_col());
        let is_it = |r: &&RefEntry| is_target(r) && start(r) != start(brought) && r.written() != Written::Unknown;
        let mut uses = reader.references_in_file(fid).iter().filter(is_it).peekable();
        let Some(text) = uses.peek().and_then(|_| self.read_source_file(&self.path_of_file(idx, reader.get_file(fid)).to_string_lossy())) else { return false };
        uses.any(|r| {
            let is_alone = !code_before(&text, r.span().start_line(), r.span().start_col()).ends_with("::");
            is_alone && self.module_at((idx, fid), (r.span().start_line(), r.span().start_col())).as_deref() != Some(own)
        })
    }

    /// The modules of the workspace, beside its own, in which code finds `other`: a `use` brings it to each. `refs`: the names that are asked about, those in
    /// such lines among them.
    fn modules_with(&self, other: &ResolvedDefinition<'_>, refs: &[WorkspaceReference<'_>]) -> HashSet<String> {
        let start = |r: &WorkspaceReference<'_>| (r.resolved_path(), r.span.start_line(), r.span.start_col());
        let (path, renamed, mut texts) = (self.full_path(other), refs.iter().map(start).collect::<HashSet<_>>(), HashMap::<PathBuf, Option<String>>::new());
        let (own, mut found) = (path.rsplit_once("::").map_or("", |(own, _)| own), HashSet::new());
        for r in self.uses_of(other).iter().filter(|r| !r.is_macro_expansion && r.written == Written::Name && !renamed.contains(&start(r))) {
            let file = r.resolved_path();
            let text = texts.entry(file.clone()).or_insert_with(|| self.read_source_file(&file.to_string_lossy()));
            let Some((module, (line, col))) = text.as_ref().and_then(|text| module_before(text, r.span.start_line(), r.span.start_col())) else { continue };
            let readers = r.unit_key.map(|unit| self.readers_for_unit_fast(unit)).unwrap_or_default();
            for (&idx, fid) in readers.iter().filter_map(|idx| Some((idx, self.readers[*idx].find_file_id(r.file)?))) {
                let reader = &self.readers[idx];
                match module {
                    "crate" => _ = found.insert(reader.crate_name().to_string()),
                    "self" | "super" => {
                        // In its own module or below that it is found without a `use`.
                        let around = self.modules_around((idx, fid), (line, col));
                        found.extend(around.iter().filter(|_| !around.iter().any(|module| module == own)).cloned());
                    }
                    _ => {
                        let there = reader.references_at_start(fid, line, col).iter();
                        let modules = there.filter(|entry| DefKind::from(entry.kind) == DefKind::Mod && !entry.is_macro_expansion());
                        let modules = modules.map(|entry| self.finalize_reader_resolution(idx, reader.resolve_ref_definition(entry)));
                        let ours = modules.filter(|module| module.reader_idx.is_some_and(|of| !self.is_reader_external(of)));
                        found.extend(ours.map(|module| self.full_path(&module).into_owned()));
                    }
                }
            }
        }
        found.remove(own);
        found
    }

    /// The item in front of a place, a line and a column: its path, and whether it is a module.
    fn item_before(&self, (idx, fid): (usize, u32), place: (u32, u32)) -> Option<(String, bool)> {
        let reader = &self.readers[idx];
        let before = self.unit_match.defs_in_file_up_to(idx, fid, place.0).iter().rev().filter_map(|&(_, _, number)| reader.definitions().get(number as usize));
        let before = before.filter(|def| (def.span().start_line(), def.span().start_col()) < place);
        let mut items = before.map(|def| (DefKind::from(def.kind), reader.get_str(def.path_offset()))).filter(|(kind, _)| *kind != DefKind::Use);
        let (kind, path) = items.find(|(_, path)| !path.is_empty() && !path.contains(['<', '{']))?;
        Some((reader.complete(path).into_owned(), kind == DefKind::Mod))
    }

    /// The modules that a place behind an item can be in, the innermost one first.
    fn modules_around(&self, there: (usize, u32), place: (u32, u32)) -> Vec<String> {
        let Some((path, is_module)) = self.item_before(there, place) else { return Vec::new() };
        std::iter::successors(Some(path), |module| Some(module.rsplit_once("::")?.0.to_string())).skip(usize::from(!is_module)).collect()
    }

    /// The module that the item in front of a place is in. None behind the name of a module, which can be inside or not.
    fn module_at(&self, there: (usize, u32), place: (u32, u32)) -> Option<String> {
        let (path, _) = self.item_before(there, place).filter(|(_, is_module)| !is_module)?;
        let reader = &self.readers[there.0];
        let is_module = |path: &str| path == reader.crate_name() || reader.definitions_at_path(&reader.recorded(path)).any(|(_, def)| DefKind::from(def.kind) == DefKind::Mod);
        std::iter::successors(path.rsplit_once("::"), |(module, _)| module.rsplit_once("::")).map(|(module, _)| module).find(|module| is_module(module)).map(str::to_string)
    }

    /// The module that has the `use` with the name at a place.
    fn module_of_use(&self, (idx, fid): (usize, u32), (line, col): (u32, u32)) -> Option<String> {
        let reader = &self.readers[idx];
        let there = self.unit_match.defs_in_file_up_to(idx, fid, line).iter().rev().take_while(|&&(_, start, _)| start == line);
        let mut there = there.filter_map(|&(_, _, number)| reader.definitions().get(number as usize));
        let brought = there.find(|def| DefKind::from(def.kind) == DefKind::Use && def.span().start_col() == col)?;
        // `app::again::{use#0}::area`.
        let path = reader.complete(reader.get_str(brought.path_offset()));
        let names: Vec<&str> = path.split("::").filter(|name| !name.starts_with('{')).collect();
        Some(names[..names.len() - 1].join("::"))
    }

    /// What else the names at `refs`, the uses of `def`, stand for. A module takes its files along, so with one of another kind it cannot be renamed.
    pub(super) fn brought_with<'a>(&'a self, def: &ResolvedDefinition<'a>, refs: &[WorkspaceReference<'a>]) -> Result<Vec<Other<'a>>, RenameRefusal> {
        let mut others: Vec<Other<'a>> = Vec::new();
        // The modules that code finds each in that stays, by its path.
        let (mut found_in, mut staying) = (HashMap::<String, HashSet<String>>::new(), Vec::<Staying>::new());
        for r in refs.iter().filter(|r| !r.is_macro_expansion && r.written != Written::OtherName) {
            let (line, col) = (r.span.start_line(), r.span.start_col());
            let readers = r.unit_key.map(|unit| self.readers_for_unit_fast(unit)).unwrap_or_default();
            for &idx in readers.iter() {
                let reader = &self.readers[idx];
                let Some(fid) = reader.find_file_id(r.file) else { continue };
                let there = reader.references_at_start(fid, line, col).iter();
                for entry in there.filter(|entry| !entry.is_macro_expansion() && entry.written() == Written::Name && are_apart(def.kind, DefKind::from(entry.kind))) {
                    let other = self.finalize_reader_resolution(idx, reader.resolve_ref_definition(entry));
                    let is_module = def.kind == DefKind::Mod || other.kind == DefKind::Mod;
                    if is_module || other.reader_idx.is_none_or(|of| self.is_reader_external(of)) {
                        let path = self.full_path(&other).into_owned();
                        let file = r.resolved_path().display().to_string();
                        let refusal = RenameRefusal::NameOfTwo { name: def.name.to_string(), file, line, other: format!("{} {path}", word_for(other.kind)) };
                        // `use crate::render;` for the function brings the module `render` too, and nothing needs that.
                        if self.is_used_through((idx, fid), entry, path.rsplit_once("::").map_or("", |(own, _)| own)) {
                            return Err(refusal);
                        }
                        found_in.entry(path.clone()).or_insert_with(|| self.modules_with(&other, refs));
                        staying.push(Staying { path, module: self.module_of_use((idx, fid), (line, col)), refusal });
                        continue;
                    }
                    if !others.iter().any(|(known, ..)| self.is_same_declaration(known, &other)) {
                        others.push((other, r.resolved_path(), line));
                    }
                }
            }
        }
        staying.retain(|one| !found_in[&one.path].is_empty());
        // `use again::*;` can bring it further, to a module that none of the lines is in.
        let is_there = |one: &Staying| one.module.as_ref().is_some_and(|module| found_in[&one.path].contains(module));
        let at = staying.iter().position(is_there).unwrap_or_default();
        if at < staying.len() {
            return Err(staying.swap_remove(at).refusal);
        }
        Ok(others)
    }
}
