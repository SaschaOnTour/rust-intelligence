/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! One declaration in several crates. A file that more than one crate compiles (`tests/common/mod.rs` of several test programs, a module
//! that another package takes in by `#[path]`) has its items in the shard of each, and each shard names them by its own crate. The place of
//! the name is the same in all.

use super::*;
use std::collections::{HashMap, HashSet};

/// What only the item around it knows: another crate that compiles the file has it too, and no name in one crate stands for it in another.
fn is_in_item(kind: DefKind) -> bool {
    matches!(kind, DefKind::Local | DefKind::TyParam | DefKind::ConstParam | DefKind::LifetimeParam)
}

/// `Point(1, 2)` names the struct too, and the shards have one definition for both.
pub(super) fn declared(kind: DefKind) -> DefKind {
    match kind {
        DefKind::StructCtor => DefKind::Struct,
        DefKind::VariantCtor => DefKind::Variant,
        kind => kind,
    }
}

/// The places that were seen. A file that a crate of another package compiles has two names, `src/shared.rs` and `../first/src/shared.rs`.
pub(super) struct Places<'a> {
    ws: &'a WorkspaceIndex,
    /// The number of each file, by the names that it has.
    files: HashMap<(Option<&'a Path>, &'a str), usize>,
    shared: HashMap<&'a Path, usize>,
    seen: HashSet<(usize, u32, u32)>,
}

impl<'a> Places<'a> {
    pub(super) fn new(ws: &'a WorkspaceIndex) -> Self {
        Self { ws, files: HashMap::new(), shared: HashMap::new(), seen: HashSet::new() }
    }

    /// The number of `file`, a path that starts in `folder` when it is relative.
    pub(super) fn number_of(&mut self, folder: Option<&'a Path>, file: &'a str) -> usize {
        let (ws, shared, number) = (self.ws, &mut self.shared, self.files.len());
        let folder = folder.filter(|_| Path::new(file).is_relative());
        *self.files.entry((folder, file)).or_insert_with(|| {
            let path = folder.map_or_else(|| PathBuf::from(file), |folder| crate::format::join_resolving_overlap(folder, Path::new(file)));
            ws.shared_path(&path).map_or(number, |path| *shared.entry(path).or_insert(number))
        })
    }

    /// Whether this place of a file was not seen yet.
    pub(super) fn is_new(&mut self, (folder, file): (Option<&'a Path>, &'a str), (line, col): (u32, u32)) -> bool {
        let file = self.number_of(folder, file);
        self.seen.insert((file, line, col))
    }
}

impl WorkspaceIndex {
    /// `def`, and the same declaration as the other crates have it that compile its file. What a library and its unit tests have under one
    /// path is there once, for the uses of both are found together. A program can have the name of its library, and is another crate.
    pub fn declarations_of<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<ResolvedDefinition<'a>> {
        let mut all = vec![def.clone()];
        let is_own = |idx: &usize| !self.is_reader_external(*idx);
        let Some(idx) = def.reader_idx.filter(is_own).filter(|_| def.start_line > 0 && !is_in_item(def.kind) && !self.is_crate_root(def)) else { return all };
        let path = def.resolved_path();
        let having = match self.sharing(&path) {
            [] => self.reader_find_file_id(idx, def.file).map(|fid| (idx, fid)).into_iter().collect(),
            having => having.to_vec(),
        };
        let here = having.iter().filter(|&&(other, _)| other == idx);
        let text = here.clone().next().map(|&(_, fid)| self.readers[idx].file_source_hash(fid));
        let known = here.flat_map(|&(_, fid)| self.declared_at((idx, fid), def)).find(|entry| self.readers[idx].get_str(entry.path_offset()) == def.path);
        // A name in the code of a derive tells no better of an item than that it is made.
        let is_made = known.map_or(def.is_macro_expansion, |entry| entry.is_macro_expansion());
        let in_file = std::cell::OnceCell::new();
        for (other, fid) in having {
            let reader = &self.readers[other];
            // A crate that does not build has its index of an older text, where another item can be at this place.
            if text.is_some_and(|text| reader.file_source_hash(fid) != text) {
                continue;
            }
            let mut twins: Vec<ResolvedDefinition<'a>> = Vec::new();
            for entry in self.declared_at((other, fid), def).into_iter().filter(|entry| entry.is_macro_expansion() == is_made) {
                let twin = ResolvedDefinition { kind: def.kind, ..self.make_resolved_definition(other, entry) };
                // All that one call of a macro makes is at the place of the call.
                if !is_made || *in_file.get_or_init(|| self.path_in_file(idx, def)) == self.path_in_file(other, &twin) {
                    twins.push(twin);
                }
            }
            if known.is_none() {
                twins.extend(self.unrecorded_twin((other, fid), def, in_file.get_or_init(|| self.path_in_file(idx, def))));
            }
            for twin in twins {
                let is_found_with = |known: &ResolvedDefinition<'_>| known.path == twin.path && known.reader_idx.is_some_and(|known| self.are_of_one_crate(known, other));
                if !all.iter().any(is_found_with) {
                    all.push(twin);
                }
            }
        }
        for &there in self.outdated(&path) {
            all.extend(self.at_path_in_file(there, def, in_file.get_or_init(|| self.path_in_file(idx, def))));
        }
        all
    }

    /// The definitions that a shard has at the place and under the name of `def` in one of its files.
    fn declared_at(&self, (idx, fid): (usize, u32), def: &ResolvedDefinition<'_>) -> Vec<&DefEntry> {
        let reader = &self.readers[idx];
        let there = self.unit_match.defs_in_file_up_to(idx, fid, def.start_line).iter().rev().take_while(|&&(_, line, _)| line == def.start_line);
        let is_it = |entry: &&DefEntry| {
            let is_there = entry.span().start_col() == def.start_col && !entry.is_reexport();
            is_there && DefKind::from(entry.kind) == declared(def.kind) && reader.get_str(entry.name_offset()) == def.name
        };
        there.filter_map(|&(_, _, number)| reader.definitions().get(number as usize)).filter(is_it).collect()
    }

    /// What another shard has for `def`, of which no shard has a definition: the field of a tuple struct. A use of it there has its path and place.
    fn unrecorded_twin<'a>(&'a self, (idx, fid): (usize, u32), def: &ResolvedDefinition<'a>, in_file: &str) -> Option<ResolvedDefinition<'a>> {
        let reader = &self.readers[idx];
        let file = self.path_of_file(idx, reader.get_file(fid));
        let uses = self.modules_of_file_in(idx, &file.to_string_lossy()).into_iter().flat_map(|module| {
            let path = if module.is_empty() { in_file.to_string() } else { format!("{module}::{in_file}") };
            reader.find_references(&reader.from_root(&path))
        });
        let is_it = |r: &&crate::format::RefEntry| (r.target_line(), r.target_col()) == (def.start_line, def.start_col) && DefKind::from(r.kind) == def.kind;
        let found = uses.into_iter().find(is_it)?;
        let (path, file) = (reader.get_str(found.target_path_offset()), reader.get_file(fid));
        Some(ResolvedDefinition {
            path,
            file,
            source_root: self.folder_of(idx),
            unit_key: self.unit_keys.get(idx).and_then(|unit| unit.as_deref()),
            reader_idx: Some(idx),
            ..def.clone()
        })
    }

    /// `path`, one of an item in the file `there`, without the module that this is in its crate: `<Helper as Shown>` for `<util::Helper as util::Shown>`. All
    /// crates and modules that have the file have that alike. `modules`: those of the files that were looked at.
    pub(super) fn path_below_file(&self, there: (usize, u32), path: &str, modules: &mut HashMap<(usize, u32), Vec<String>>) -> String {
        let of_file = modules.entry(there).or_insert_with(|| {
            let (idx, fid) = there;
            let own = self.modules_of_file_in(idx, &self.path_of_file(idx, self.readers[idx].get_file(fid)).to_string_lossy());
            own.into_iter().filter(|module| !module.is_empty()).map(|module| module + "::").collect()
        });
        let is_start = |at: usize| !path[..at].ends_with(|before: char| before.is_alphanumeric() || matches!(before, '_' | ':'));
        let (mut below, mut at) = (String::new(), 0);
        while let Some(c) = path[at..].chars().next() {
            let module = of_file.iter().filter(|module| is_start(at) && path[at..].starts_with(module.as_str())).map(String::len).max();
            below.extend(module.is_none().then_some(c));
            at += module.unwrap_or(c.len_utf8());
        }
        below
    }

    /// The path of `def` from the module that its file is in the crate of reader `idx`.
    pub(super) fn path_in_file(&self, idx: usize, def: &ResolvedDefinition<'_>) -> String {
        let path = item_path::to_root(def.path, self.readers[idx].crate_name());
        self.reader_find_file_id(idx, def.file).map_or_else(|| path.to_string(), |fid| self.path_below_file((idx, fid), path, &mut HashMap::new()))
    }

    /// One macro argument can declare variants of several enums. rustc gives them the
    /// argument's span, even without the macro expansion flag. A use names just one.
    pub(super) fn reference_declarations<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<ResolvedDefinition<'a>> {
        let mut all = self.declarations_of(def);
        if all.len() > 1 && declared(def.kind) == DefKind::Variant {
            all.retain(|other| self.is_same_declaration(def, other));
        }
        all
    }

    /// The uses of `def` in all crates that compile its file, each place once.
    pub fn uses_of<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<WorkspaceReference<'a>> {
        self.uses_of_each(&self.reference_declarations(def))
    }

    pub(super) fn uses_of_each<'a>(&'a self, all: &[ResolvedDefinition<'a>]) -> Vec<WorkspaceReference<'a>> {
        let def = &all[0];
        if self.is_crate_root(def) {
            return self.uses_of_crate(def);
        }
        let one = |def: &ResolvedDefinition<'a>| self.find_references_for_unit_with_target(def.path, def.unit_key, Some((def.file, def.start_line, def.kind, def.name)));
        let mut uses = one(def);
        if all.len() > 1 {
            uses.extend(all[1..].iter().flat_map(one));
            self.keep_once(&mut uses);
        }
        let known = uses.len();
        all.iter().for_each(|def| self.add_from_older_texts(def, &mut uses));
        if uses.len() > known {
            self.keep_once(&mut uses);
        }
        uses
    }

    /// The uses of the field `number` of `of`, a tuple struct. No shard has a definition of the field.
    pub fn uses_of_tuple_field<'a>(&'a self, of: &ResolvedDefinition<'a>, number: usize) -> Vec<WorkspaceReference<'a>> {
        let of_crate = |of: &ResolvedDefinition<'a>| self.find_references_for_unit(&format!("{}::{number}", of.path), of.unit_key);
        let mut uses = self.declarations_of(of).iter().flat_map(of_crate).collect();
        self.keep_once(&mut uses);
        uses
    }

    /// The item or the field `name` of `of`, as the crate has it that declares `of`.
    pub fn member_of<'a>(&'a self, of: &ResolvedDefinition<'a>, name: &str, kinds: &[DefKind]) -> Option<ResolvedDefinition<'a>> {
        let (idx, path) = (of.reader_idx?, format!("{}::{name}", of.path));
        let member = self.readers[idx].definitions_at_path(&path).find(|(_, entry)| kinds.contains(&DefKind::from(entry.kind)) && !entry.is_reexport());
        member.map(|(_, entry)| self.make_resolved_definition(idx, entry))
    }

    /// A derive name can declare several methods. Match the selected name as well as its position.
    pub fn method_at(&self, file: &str, line: u32, col: u32, name: &str) -> Option<ResolvedDefinition<'_>> {
        let name = name.rsplit("::").next()?;
        for (unit, fid) in self.resolved_reader_file_ids(file) {
            let reader = &self.readers[unit];
            let defs = self.unit_match.defs_in_file_up_to(unit, fid, line);
            for &(_, _, id) in defs.iter().rev().take_while(|(_, start, _)| *start == line) {
                let entry = &reader.definitions()[id as usize];
                if entry.span().start_col() == col && DefKind::from(entry.kind) == DefKind::AssocFn && reader.get_str(entry.name_offset()) == name {
                    return Some(self.make_resolved_definition(unit, entry));
                }
            }
        }
        None
    }

    /// The function that a file, which a shard has as `there`, declares on `line`.
    pub fn function_on_line(&self, (idx, fid): (usize, u32), line: u32) -> Option<ResolvedDefinition<'_>> {
        let is_it = |entry: &&DefEntry| (entry.span().file_id(), entry.span().start_line()) == (fid, line) && matches!(DefKind::from(entry.kind), DefKind::Fn | DefKind::AssocFn);
        self.readers[idx].definitions().iter().find(is_it).map(|entry| self.make_resolved_definition(idx, entry))
    }

    /// Whether `one` and `other` are one declaration, each as some crate has it.
    pub fn is_same_declaration(&self, one: &ResolvedDefinition<'_>, other: &ResolvedDefinition<'_>) -> bool {
        let hash = |def: &ResolvedDefinition<'_>| {
            let reader = &self.readers[def.reader_idx?];
            Some(reader.file_source_hash(reader.find_file_id(def.file)?)).filter(|&hash| hash != 0)
        };
        // Whether the index of each is of one text. `None` when that is not known.
        let is_one_text = || Some(hash(one)? == hash(other)?);
        let is_there = || (one.start_line, one.start_col) == (other.start_line, other.start_col);
        // `#[cfg(test)] fn now` and `#[cfg(not(test))] fn now` have one path, and each build of the crate has one of them.
        let are_apart = || one.reader_idx != other.reader_idx && !is_there() && one.file == other.file && is_one_text() == Some(true);
        let is_by_path = || {
            let are_of_one_crate = one.reader_idx.zip(other.reader_idx).is_none_or(|(one, other)| self.are_of_one_crate(one, other));
            are_of_one_crate && self.full_path(one) == self.full_path(other) && !are_apart()
        };
        let is_by_place = || {
            let is_same_file = || self.is_one_file((one.source_root, one.file), (other.source_root, other.file));
            let is_same_in_file = || match (one.reader_idx, other.reader_idx) {
                (Some(of), Some(and)) => self.path_in_file(of, one) == self.path_in_file(and, other),
                _ => true,
            };
            let is_own = |def: &ResolvedDefinition<'_>| def.reader_idx.is_none_or(|idx| self.is_own_crate(idx));
            // A macro of the standard library declares `AtomicU32::load` and `AtomicU64::load` at one place, and no other crate compiles that file.
            if one.start_line == 0 || other.start_line == 0 || !is_own(one) || !is_own(other) || !is_same_file() {
                return false;
            }
            // A crate that does not build has it where it was in an older text.
            let needs_path = one.is_macro_expansion || other.is_macro_expansion || declared(one.kind) == DefKind::Variant;
            match is_one_text() {
                Some(false) => is_same_in_file(),
                _ => is_there() && (!needs_path || is_same_in_file()),
            }
        };
        declared(one.kind) == declared(other.kind) && one.name == other.name && (is_by_path() || is_by_place())
    }

    /// Adds to the uses of a declaration, which the crates have as `all`, what else its rename changes. Each place once.
    pub(super) fn expand_for_rename<'a>(&'a self, all: &[ResolvedDefinition<'a>], refs: &mut Vec<WorkspaceReference<'a>>) {
        for def in all {
            self.expand_trait_impl_for_rename(def, refs);
            self.expand_rename_type_and_sibling_refs(def, refs);
        }
        if all.len() > 1 {
            self.keep_once(refs);
        }
    }

    /// Leaves each place once.
    pub(super) fn keep_once<'a>(&'a self, refs: &mut Vec<WorkspaceReference<'a>>) {
        let mut places = Places::new(self);
        refs.retain(|r| !self.is_outdated_place(r) && places.is_new((r.source_root, r.file), (r.span.start_line(), r.span.start_col())));
    }

    /// The same without the place where `def` is declared. A derive names a variant there, and to a crate the implementation of another one is a use.
    pub(super) fn keep_uses_once<'a>(&'a self, def: &ResolvedDefinition<'a>, refs: &mut Vec<WorkspaceReference<'a>>) {
        let mut places = Places::new(self);
        places.is_new((def.source_root, def.file), (def.start_line, def.start_col));
        refs.retain(|r| !self.is_outdated_place(r) && places.is_new((r.source_root, r.file), (r.span.start_line(), r.span.start_col())));
    }

    /// Whether the crate of the reader `idx` declares something else of `kind` at `path` than what is at `place`, a file and a line, in another build of it: its
    /// tests have `#[cfg(test)] fn now` in place of `#[cfg(not(test))] fn now`.
    pub(super) fn has_another_at(&self, idx: usize, path: &str, kind: DefKind, (file, line): (&str, u32)) -> bool {
        let builds = self.readers_for_crate_fast(self.readers[idx].crate_name());
        let others = builds.iter().filter(|&&other| other != idx && !self.is_reader_external(other) && self.are_of_one_crate(idx, other)).map(|&other| &self.readers[other]);
        let is_another = |reader: &IndexReader<memmap2::Mmap>, entry: &DefEntry| {
            let is_of_kind = declared(DefKind::from(entry.kind)) == declared(kind) && !entry.is_reexport();
            is_of_kind && (entry.span().start_line(), reader.get_file(entry.span().file_id())) != (line, file)
        };
        !is_in_item(kind) && others.into_iter().any(|reader| reader.definitions_at_path(path).any(|(_, entry)| is_another(reader, entry)))
    }

    /// Whether another crate with the name of the one of `def` declares something under its path.
    pub(super) fn has_namesake(&self, def: &ResolvedDefinition<'_>) -> bool {
        let Some(idx) = def.reader_idx else { return false };
        let others = self.readers_for_crate_fast(self.readers[idx].crate_name());
        others.iter().any(|&other| !self.are_of_one_crate(idx, other) && self.readers[other].definitions_at_path(def.path).next().is_some())
    }
}
