/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What gets a new name with an item. A file that several crates compile has one text: `crate::setup()` in `tests/common/mod.rs` calls the function of each
//! test, so all of them are renamed at once.

use super::by_macros::is_named;
use super::in_macros::InMacros;
use super::qualified_path::extract_impl_trait;
use super::same_declaration::Places;
use super::trait_impl_refs::strip_generics;
use super::*;
use crate::format::{join_resolving_overlap, RefEntry, Span, Written};
use crate::paths::is_in_out_dir;
use crate::raw_names::{is_keyword_in, is_token_of, of_token};
use crate::workspace::RenameRefusal;
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

/// What another crate has in place of an item that is renamed, and the file and the line that tell so.
pub(super) type Other<'a> = (ResolvedDefinition<'a>, PathBuf, u32);

/// What a name stands for, alike in all crates: its kind and its last name, and where it is declared, or its whole path when that is not known.
type Meant<'a> = (u8, &'a str, Option<(usize, u32, u32)>, Cow<'a, str>);

/// How a shard has an item: the reader, the kind, the path, the line and the column.
type Known<'a> = (Option<usize>, u8, &'a str, u32, u32);

fn known<'a>(def: &ResolvedDefinition<'a>) -> Known<'a> {
    (def.reader_idx, def.kind as u8, def.path, def.start_line, def.start_col)
}

/// The items that are renamed together, the one that was asked about first.
struct Together<'a> {
    in_macros: InMacros<'a>,
    /// Each with all that is a part of it, which is found when something is compared with it.
    renamed: Vec<(ResolvedDefinition<'a>, OnceCell<Items<'a>>)>,
    /// What was found to be among them.
    known: HashSet<Known<'a>>,
}

impl<'a> Together<'a> {
    fn push(&mut self, def: ResolvedDefinition<'a>) {
        self.known.insert(known(&def));
        self.renamed.push((def, OnceCell::new()));
    }

    /// Whether `found` is one of them.
    fn has(&mut self, ws: &'a WorkspaceIndex, found: &ResolvedDefinition<'a>) -> bool {
        let is_it = |(def, items): &(ResolvedDefinition<'a>, OnceCell<Items<'a>>)| {
            ws.is_same_declaration(def, found) || items.get_or_init(|| ws.items_renamed_with(def, &self.in_macros)).has_definition(ws, found)
        };
        let is_among = self.known.contains(&known(found)) || self.renamed.iter().any(is_it);
        if is_among {
            self.known.insert(known(found));
        }
        is_among
    }
}

impl WorkspaceIndex {
    /// Whether an item called `name` can stand in a file of several crates where another one of them has something else.
    fn can_be_apart(&self, name: &str) -> bool {
        let shared = self.shared().filter(|_| self.has_shared_files());
        // Where one of the texts is an older one, the places do not tell that.
        shared.is_some_and(|shared| shared.has_older_texts()) || shared.is_some_and(|shared| shared.apart.get_or_init(|| self.find_names_apart()).contains(of_token(name)))
    }

    fn find_names_apart(&self) -> HashSet<String> {
        let (mut files, mut traits, mut apart) = (Places::new(self), HashMap::new(), HashSet::new());
        for (_, having) in self.all_shared_files().filter(|(_, having)| having.len() > 1) {
            // In how many shards each place has each of these, and whether by its own name.
            let mut found: HashMap<(u32, u32), HashMap<(Meant<'_>, bool), usize>> = HashMap::new();
            for &(idx, fid) in having {
                let reader = &self.readers[idx];
                let in_code = reader.references_in_file(fid).iter().filter(|entry| !entry.is_macro_expansion() && reader.is_name_reference(entry));
                let in_macros = reader.names_in_macros().iter().filter(|entry| entry.span().file_id() == fid);
                let mut declared = |file, line: u32, col: u32| (line > 0).then(|| (files.number_of(self.folder_of(idx), file), line, col));
                let mut all: HashSet<((u32, u32), (Meant<'_>, bool))> = HashSet::new();
                for entry in in_code.chain(in_macros) {
                    let path = reader.get_str(entry.target_path_offset());
                    let place = declared(reader.get_str(entry.target_file_offset()), entry.target_line(), entry.target_col());
                    let unplaced = if place.is_none() { reader.complete(path) } else { Cow::Borrowed("") };
                    let meant = (entry.kind, path.rsplit("::").next().unwrap_or(path), place, unplaced);
                    all.insert(((entry.span().start_line(), entry.span().start_col()), (meant, entry.written() != Written::OtherName)));
                }
                // `fn run` in `impl crate::Fixture for X` goes with the item of the trait.
                for (entry, path, of_trait) in self.implemented_in((idx, fid)) {
                    let of_trait = traits.entry((idx, of_trait)).or_insert_with(|| {
                        let own = reader.definitions_at_path(of_trait).find(|(_, def)| DefKind::from(def.kind) == DefKind::Trait && !def.is_reexport());
                        let place = own.and_then(|(_, def)| declared(reader.get_file(def.span().file_id()), def.span().start_line(), def.span().start_col()));
                        (place, if place.is_none() { reader.complete(of_trait) } else { Cow::Borrowed("") })
                    });
                    let meant = (entry.kind, path.rsplit("::").next().unwrap_or(path), of_trait.0, of_trait.1.clone());
                    all.insert(((entry.span().start_line(), entry.span().start_col()), (meant, true)));
                }
                for (place, meant) in all {
                    *found.entry(place).or_default().entry(meant).or_default() += 1;
                }
            }
            let is_apart = |meant: &&HashMap<(Meant<'_>, bool), usize>| meant.values().any(|&shards| shards < having.len());
            let named = found.values().filter(is_apart).flat_map(HashMap::keys).filter(|(_, is_named)| *is_named);
            apart.extend(named.map(|((_, name, ..), _)| of_token(name).to_string()));
        }
        apart
    }

    /// The items that a file implements traits with: each with its path, and that of the trait.
    fn implemented_in(&self, (idx, fid): (usize, u32)) -> impl Iterator<Item = (&crate::format::DefEntry, &str, &str)> {
        let reader = &self.readers[idx];
        let inside = self.unit_match.defs_in_file_up_to(idx, fid, u32::MAX).iter().filter_map(|&(_, _, number)| reader.definitions().get(number as usize));
        inside.filter(|entry| !entry.is_macro_expansion()).filter_map(|entry| {
            let is_item = matches!(DefKind::from(entry.kind), DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy);
            let path = reader.get_str(entry.path_offset());
            Some((entry, path, strip_generics(extract_impl_trait(path).filter(|_| is_item)?)))
        })
    }

    /// Adds to `refs`, the uses of `def`, all else that a rename of it changes, each place once and without that where `def` is declared. Answers what is renamed,
    /// `def` first, and whether the body of a macro declares that one: then the place in the body is among them.
    pub(super) fn add_renamed<'a>(&'a self, def: &ResolvedDefinition<'a>, refs: &mut Vec<WorkspaceReference<'a>>) -> Result<(Vec<ResolvedDefinition<'a>>, bool), RenameRefusal> {
        let mut all = Together { in_macros: self.names_in_macros(def.name), renamed: Vec::new(), known: HashSet::new() };
        let mut others = Vec::new();
        let is_declared_in_macro = self.add_renamed_alone(def, &all.in_macros, refs, &mut others)?;
        all.push(def.clone());
        self.add_others(others, refs, &mut all)?;
        let can_be_apart = self.can_be_apart(def.name);
        let (mut files, mut places, mut next, mut at) = (HashMap::new(), Places::new(self), 0, 0);
        loop {
            // Those that are brought with it can be brought with more elsewhere.
            while let Some((brought, _)) = all.renamed.get(next) {
                next += 1;
                if self.has_namesake_apart(brought) {
                    let others = self.brought_with(brought, refs)?;
                    self.add_others(others, refs, &mut all)?;
                }
            }
            let Some(r) = refs.get(at).filter(|_| can_be_apart) else { break };
            at += 1;
            let place = (r.span.start_line(), r.span.start_col());
            // A name that a `use … as` gives stays.
            if r.is_macro_expansion || r.written == Written::OtherName || !places.is_new((r.source_root, r.file), place) {
                continue;
            }
            let sharing = *files.entry((r.source_root, r.file)).or_insert_with(|| self.sharing(&r.resolved_path()));
            let mut found: Vec<ResolvedDefinition<'a>> = sharing.iter().flat_map(|&there| self.others_at(there, place, &mut all)).collect();
            let file = r.resolved_path();
            if !self.outdated(&file).is_empty() {
                let named = sharing.first().map_or(Vec::new(), |&there| self.items_named_at(there, place, def.name));
                found.extend(named.iter().flat_map(|item| self.in_older_texts(&file, item)).filter(|other| !all.has(self, other)));
            }
            if !found.is_empty() {
                self.add_others(found.into_iter().map(|other| (other, file.clone(), place.0)).collect(), refs, &mut all)?;
            }
        }
        if is_declared_in_macro {
            self.keep_once(refs);
        } else {
            self.keep_uses_once(def, refs);
        }
        self.check_not_generated(all.renamed.iter().map(|(def, _)| def), refs)?;
        Ok((all.renamed.into_iter().map(|(def, _)| def).collect(), is_declared_in_macro))
    }

    /// Refuses what a build script writes: it has the name again after the next build.
    pub(super) fn check_not_generated<'d, 'a: 'd>(&'a self, all: impl Iterator<Item = &'d ResolvedDefinition<'a>>, refs: &[WorkspaceReference<'a>]) -> Result<(), RenameRefusal> {
        let mut seen = HashSet::new();
        let declared = all.map(|def| (def.source_root, def.file, def.name, def.start_line));
        let name = |r: &WorkspaceReference<'a>| (r.source_root, r.file, "", r.span.start_line());
        let mut known = "";
        for (root, file, own, line) in declared.chain(refs.iter().filter(|r| !r.is_macro_expansion).map(name)) {
            known = if known.is_empty() { own } else { known };
            if !seen.insert((root, file)) {
                continue;
            }
            let path = root.map_or_else(|| PathBuf::from(file), |root| join_resolving_overlap(root, Path::new(file)));
            if is_in_out_dir(&path) {
                return Err(RenameRefusal::InGeneratedFile { name: known.to_string(), file: path.display().to_string(), line });
            }
        }
        Ok(())
    }

    /// Adds those of `others` that are not among `all`. They have to get the new name too, because of the name at the place that each has: a file and a line.
    fn add_others<'a>(&'a self, mut others: Vec<Other<'a>>, refs: &mut Vec<WorkspaceReference<'a>>, all: &mut Together<'a>) -> Result<(), RenameRefusal> {
        let name = all.renamed[0].0.name;
        while let Some((other, file, line)) = others.pop() {
            if all.has(self, &other) {
                continue;
            }
            let refusal = || RenameRefusal::NameInSharedFile { name: name.to_string(), file: file.display().to_string(), line, other: self.full_path(&other).into_owned() };
            // A `use … as` can give it the name.
            if !is_token_of(other.name, name) {
                return Err(refusal());
            }
            let mut uses = self.uses_of(&other);
            if !self.add_renamed_alone(&other, &all.in_macros, &mut uses, &mut others).map_err(|_| refusal())? {
                uses.push(self.declaration_of(&other).ok_or_else(refusal)?);
            }
            refs.extend(uses);
            all.push(other);
        }
        Ok(())
    }

    /// The same without what other crates have in place of `def`, which `others` gets.
    fn add_renamed_alone<'a>(
        &'a self,
        def: &ResolvedDefinition<'a>,
        in_macros: &InMacros<'a>,
        refs: &mut Vec<WorkspaceReference<'a>>,
        others: &mut Vec<Other<'a>>,
    ) -> Result<bool, RenameRefusal> {
        let all = self.declarations_of(def);
        all.iter().try_for_each(|def| self.check_rename_refusal_for_def(def, Some(refs)))?;
        self.expand_for_rename(&all, refs);
        self.add_with_macros(def, in_macros, refs, others)
    }

    /// Adds what the bodies of macros have of `def`. It is refused when a macro of a dependency writes the name.
    fn add_with_macros<'a>(
        &'a self,
        def: &ResolvedDefinition<'a>,
        in_macros: &InMacros<'a>,
        refs: &mut Vec<WorkspaceReference<'a>>,
        others: &mut Vec<Other<'a>>,
    ) -> Result<bool, RenameRefusal> {
        let is_declared_in_macro = self.add_renamed_in_macros(def, in_macros, refs, others)?;
        if is_declared_in_macro || !self.is_made(def) {
            return Ok(is_declared_in_macro);
        }
        Err(RenameRefusal::MadeByMacro { name: def.name.to_string(), file: def.resolved_path().display().to_string(), line: def.start_line })
    }

    /// Whether a macro makes `def`: the text has something else at its place.
    pub fn is_made(&self, def: &ResolvedDefinition<'_>) -> bool {
        // The place of a made one can be the name of another item, as that of `ChannelBuilder` is `Channel`, and a string.
        // That of a module can be the start of its file.
        if !def.is_macro_expansion && (!is_named(def.kind) || def.kind == DefKind::Mod && def.start_line <= 1) {
            return false;
        }
        let file = def.resolved_path();
        match self.cursor_ident_at(&file.to_string_lossy(), def.start_line, def.start_col) {
            Some((name, col, _)) if is_token_of(&name, def.name) => col != def.start_col,
            Some((name, ..)) => def.is_macro_expansion || !is_keyword_in(&name, 2024),
            None => self.read_source_file(&file.to_string_lossy()).is_some_and(|text| {
                let line = text.lines().nth((def.start_line as usize).saturating_sub(1));
                def.is_macro_expansion || line.is_some_and(|line| line.chars().nth((def.start_col as usize).saturating_sub(1)) == Some('"'))
            }),
        }
    }

    /// What the name `name` at `place`, a line and a column, stands for in a crate that has the file as `there`.
    pub(super) fn items_named_at<'a>(&'a self, (idx, fid): (usize, u32), (line, col): (u32, u32), name: &str) -> Vec<ResolvedDefinition<'a>> {
        let reader = &self.readers[idx];
        let is_written = || {
            let written = self.cursor_ident_at(&self.path_of_file(idx, reader.get_file(fid)).to_string_lossy(), line, col);
            written.is_none_or(|(written, ..)| of_token(&written) == of_token(name))
        };
        let is_named = |entry: &RefEntry| match entry.written() {
            // A `use … as` can give an item the name.
            Written::Name | Written::OtherName => true,
            // `self` is as wide as `util`.
            Written::Unknown => entry.has_name(name) && is_written(),
        };
        let there = reader.references_at_start(fid, line, col);
        let named = there.iter().filter(|entry| !entry.is_macro_expansion() && reader.is_name_reference(entry) && is_named(entry));
        // An attribute can put code of its own at a name.
        let is_own = there.iter().any(|entry| !entry.is_macro_expansion() && entry.written() == Written::Name);
        let named = named.filter(|entry| !is_own || entry.written() != Written::OtherName);
        named.map(|entry| self.finalize_reader_resolution(idx, reader.resolve_ref_definition(entry))).collect()
    }

    /// What the name at `place` of a file stands for in a crate that has the file as `there`, when that is none of `all`.
    fn others_at<'a>(&'a self, there: (usize, u32), place: (u32, u32), all: &mut Together<'a>) -> Vec<ResolvedDefinition<'a>> {
        let asked = all.renamed[0].0.clone();
        let mut found = self.items_named_at(there, place, asked.name);
        if found.is_empty() {
            // `fn run` in an implementation is the item of the trait.
            let is_there = |entry: &crate::format::DefEntry| (entry.span().start_line(), entry.span().start_col()) == place;
            let implemented = self.implemented_in(there).filter(|(entry, path, _)| is_there(entry) && is_token_of(asked.name, path.rsplit("::").next().unwrap_or(path)));
            found.extend(implemented.filter_map(|(entry, ..)| self.find_trait_item_declaration(&self.make_resolved_definition(there.0, entry))));
        }
        let before = found.len();
        found.retain(|found| !all.has(self, found));
        // A `use` can bring a module and a function of one name. A file that a crate has as two modules can name two functions.
        let (of_kind, others): (Vec<_>, Vec<_>) = found.into_iter().partition(|found| found.kind == asked.kind);
        match before == of_kind.len() + others.len() && of_kind.is_empty() {
            true => others.into_iter().take(1).collect(),
            false => of_kind,
        }
    }

    /// The name of `def` where it is declared, as a use of it.
    fn declaration_of<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Option<WorkspaceReference<'a>> {
        let idx = def.reader_idx?;
        let span = Span::new(self.reader_find_file_id(idx, def.file)?, def.start_line, def.start_col, def.end_line, def.end_col);
        Some(WorkspaceReference {
            crate_name: self.readers[idx].crate_name(),
            file: def.file,
            span,
            kind: def.kind,
            is_write: false,
            is_macro_expansion: false,
            written: Written::Unknown,
            source_root: def.source_root,
            unit_key: def.unit_key,
        })
    }

    /// What a rename of `def` is about: also what the body of a macro declares at the place where it declares `def`, and what other crates have in its place.
    pub fn items_of_rename<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Items<'a> {
        let (others, in_macros) = (self.all_renamed(def).into_iter().skip(1), self.names_in_macros(def.name));
        others.fold(self.items_renamed_with(def, &in_macros), |all, other| all.with(self.items_renamed_with(&other, &in_macros)))
    }

    /// `def`, and what has one name with it somewhere: a rename changes these together.
    pub(super) fn all_renamed<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<ResolvedDefinition<'a>> {
        let renamed = if self.can_be_apart(def.name) || self.has_namesake_apart(def) { self.add_renamed(def, &mut self.uses_of(def)).ok() } else { None };
        renamed.map_or_else(|| vec![def.clone()], |(all, _)| all)
    }

    /// Whether a rename of `def` would be refused. What it changes is only looked for where that can be a reason.
    pub(super) fn check_renamed<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Result<(), RenameRefusal> {
        if self.can_be_apart(def.name) || self.has_namesake_apart(def) {
            return self.add_renamed(def, &mut self.uses_of(def)).map(|_| ());
        }
        self.declarations_of(def).iter().try_for_each(|def| self.check_rename_refusal_for_def(def, None))?;
        self.check_not_generated(std::iter::once(def), &[])?;
        self.add_with_macros(def, &self.names_in_macros(def.name), &mut Vec::new(), &mut Vec::new()).map(|_| ())
    }
}
