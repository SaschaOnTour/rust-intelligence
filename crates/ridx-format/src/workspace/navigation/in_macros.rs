/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The names in the bodies of macros among the uses of an item. One name there stands for all that the calls make of it, so a rename has
//! to be about all of these.

use super::qualified_path::extract_impl_trait;
use super::renamed_together::Other;
use super::trait_impl_refs::strip_generics;
use super::*;
use crate::format::{RefEntry, Written};
use crate::raw_names::{is_token_of, is_width_of};
use crate::workspace::RenameRefusal;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The kinds of what is known inside an item alone: where it is declared tells which it is.
pub(super) fn is_in_item(kind: DefKind) -> bool {
    matches!(kind, DefKind::Local | DefKind::TyParam | DefKind::ConstParam | DefKind::LifetimeParam)
}

/// Whether two names of files are of one, each as some shard has it: with its whole path, or from a folder on.
pub(super) fn is_same_file(one: &str, other: &str) -> bool {
    let is_part = |of: &str, part: &str| !part.is_empty() && Path::new(of).ends_with(part);
    one == other || is_part(one, other) || is_part(other, one)
}

/// What a name stands for, by what every shard has of it alike.
#[derive(Debug, Clone)]
struct Meaning<'a> {
    path: Cow<'a, str>,
    kind: DefKind,
    file: Cow<'a, str>,
    place: (u32, u32),
    /// The crates that declare it, and the trait whose item it is, as far as that is known. Each is the first of the shards of one crate: two crates can have a
    /// name, and what they declare a path.
    crates: [Option<usize>; 2],
}

impl Meaning<'_> {
    /// Whether no crate of the one with the number `number` is another one than that of `other`.
    fn can_be_of(&self, other: &Self, number: usize) -> bool {
        self.crates[number].zip(other.crates[number]).is_none_or(|(one, other)| one == other)
    }

    fn is_same(&self, other: &Self) -> bool {
        // All that one call makes is where the call is.
        let is_there = self.place == other.place && is_same_file(&self.file, &other.file);
        is_there && (is_in_item(self.kind) && is_in_item(other.kind) || self.path == other.path && self.can_be_of(other, 0))
    }

    /// The trait whose item it is, or implements: for an item of a type, the type.
    fn owner(&self) -> Option<&str> {
        let is_item = matches!(self.kind, DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy);
        let owner = extract_impl_trait(&self.path).or_else(|| Some(self.path.rsplit_once("::")?.0));
        owner.filter(|_| is_item).map(|owner| strip_generics(owner).trim_end_matches("::"))
    }

    /// How a message calls it.
    fn described(&self) -> String {
        if is_in_item(self.kind) {
            format!("{}, line {} of {}", self.path.rsplit("::").next().unwrap_or(&self.path), self.place.0, self.file)
        } else {
            self.path.to_string()
        }
    }

    /// Whether both are one item of a trait, as the trait or an implementation of it has it.
    fn is_of_one_trait(&self, other: &Self) -> bool {
        let is_implementation = |of: &Self| extract_impl_trait(&of.path).is_some();
        let is_one = || self.owner().is_some() && self.owner() == other.owner() && self.can_be_of(other, 1);
        self.kind == other.kind && (is_implementation(self) || is_implementation(other)) && is_one()
    }
}

/// The items that a search for references or a rename is about.
pub struct Items<'a> {
    all: Vec<Meaning<'a>>,
    /// The readers of the crates that declare them.
    crates: Vec<usize>,
    /// Whether an item of a trait stands for that of the trait and of all that implements it.
    is_of_trait: bool,
}

impl Items<'_> {
    /// These, and `others`.
    pub(super) fn with(mut self, others: Self) -> Self {
        self.all.extend(others.all);
        self.crates.extend(others.crates);
        self
    }

    pub fn crates(&self) -> &[usize] {
        &self.crates
    }

    fn has(&self, of: &Meaning<'_>) -> bool {
        self.all.iter().any(|item| item.is_same(of) || self.is_of_trait && item.is_of_one_trait(of))
    }

    /// Whether `def` is one of them.
    pub fn has_definition(&self, ws: &WorkspaceIndex, def: &ResolvedDefinition<'_>) -> bool {
        self.has(&ws.meaning_of(def))
    }
}

/// A place in the body of a macro: the file, the line and the column.
type Place = (PathBuf, u32, u32);

/// What an entry of a shard says of a name: the shard, the entry and its target.
pub(super) struct Found<'a> {
    reader: usize,
    entry: &'a RefEntry,
    meaning: Meaning<'a>,
}

/// The places in the bodies of macros that have a name, each with all that it stands for there.
pub(super) type InMacros<'a> = BTreeMap<Place, Vec<Found<'a>>>;

impl WorkspaceIndex {
    /// The places in the bodies of macros that have the name `name`.
    pub(super) fn names_in_macros<'a>(&'a self, name: &str) -> InMacros<'a> {
        let mut files: HashMap<(usize, u32), PathBuf> = HashMap::new();
        let mut found: InMacros<'a> = BTreeMap::new();
        for (idx, reader) in self.readers.iter().enumerate().filter(|(_, reader)| !reader.names_in_macros().is_empty()) {
            if self.is_reader_external(idx) {
                continue;
            }
            let outdated = self.outdated_in(idx);
            for entry in reader.names_in_macros().iter().filter(|entry| !outdated.contains(&entry.span().file_id())) {
                let span = entry.span();
                // Most names have another length, and that costs no look at the texts.
                if !is_width_of((span.end_col() - span.start_col()) as usize, name) {
                    continue;
                }
                let path = reader.get_str(entry.target_path_offset());
                if entry.written() != Written::Name || !is_token_of(path.rsplit("::").next().unwrap_or(path), name) {
                    continue;
                }
                let file = files.entry((idx, span.file_id())).or_insert_with(|| self.path_of_file(idx, reader.get_file(span.file_id())));
                found.entry((file.clone(), span.start_line(), span.start_col())).or_default().push(self.found_in_macro(idx, entry));
            }
        }
        found
    }

    fn found_in_macro<'a>(&'a self, idx: usize, entry: &'a RefEntry) -> Found<'a> {
        let (reader, kind) = (&self.readers[idx], DefKind::from(entry.kind));
        let (path, of) = (reader.get_str(entry.target_path_offset()), reader.get_str(entry.target_file_offset()));
        let path = if is_in_item(kind) { Cow::Borrowed(path) } else { reader.complete(path) };
        // Only its place tells which one it is, and another crate can have a file of this name.
        let of = if is_in_item(kind) { Cow::Owned(self.one_path(self.path_of_file(idx, of))) } else { Cow::Borrowed(of) };
        let declared_in = self.readers_for_unit_fast(reader.target_unit(entry)).first().copied();
        let meaning = self.with_crates(Meaning { path, kind, file: of, place: (entry.target_line(), entry.target_col()), crates: [declared_in, None] }, idx);
        Found { reader: idx, entry, meaning }
    }

    /// The places in the bodies of macros that have `item` by a name which a `use … as` gives it.
    pub(super) fn given_in_macros<'a>(&'a self, item: &ResolvedDefinition<'a>) -> Vec<WorkspaceReference<'a>> {
        let (items, mut uses) = (self.items_of_references(item), Vec::new());
        for idx in (0..self.readers.len()).filter(|&idx| !self.is_reader_external(idx)) {
            let given = self.readers[idx].names_in_macros().iter().filter(|entry| entry.written() == Written::OtherName && !self.is_outdated((idx, entry.span().file_id())));
            uses.extend(given.map(|entry| self.found_in_macro(idx, entry)).filter(|found| items.has(&found.meaning)).map(|found| self.reference_in_macro(&found)));
        }
        uses
    }

    /// The path of `file`, which the shard of reader `idx` has.
    pub(crate) fn path_of_file(&self, idx: usize, file: &str) -> PathBuf {
        let path = Path::new(file);
        match self.folder_of(idx).filter(|_| !path.is_absolute()) {
            Some(folder) => crate::format::join_resolving_overlap(folder, path),
            None => path.to_path_buf(),
        }
    }

    /// `path`, and for a file that has several names one of them.
    fn one_path(&self, path: PathBuf) -> String {
        self.shared_path(&path).unwrap_or(&path).to_string_lossy().into_owned()
    }

    fn meaning_of<'a>(&self, def: &ResolvedDefinition<'a>) -> Meaning<'a> {
        let (path, file) =
            if is_in_item(def.kind) { (Cow::Borrowed(def.path), Cow::Owned(self.one_path(def.resolved_path()))) } else { (self.full_path(def), Cow::Borrowed(def.file)) };
        let meaning = Meaning { path, kind: def.kind, file, place: (def.start_line, def.start_col), crates: [def.reader_idx, None] };
        def.reader_idx.map_or(meaning.clone(), |idx| self.with_crates(meaning, idx))
    }

    /// `meaning`, which a shard has, that of the reader `idx`, with the crates of the item and of its trait.
    fn with_crates<'a>(&self, mut meaning: Meaning<'a>, idx: usize) -> Meaning<'a> {
        let of_trait = meaning.owner().and_then(|owner| {
            let name = owner.split("::").next().unwrap_or(owner);
            let linked = || self.readers_for_unit_fast(self.reader_extern_units.get(idx)?.get(name)?).first().copied();
            if name == self.readers[idx].crate_name() && !self.links_namesake(idx) {
                Some(idx)
            } else {
                linked()
            }
        });
        meaning.crates = [meaning.crates[0], of_trait].map(|idx| idx.map(|idx| self.crate_number(idx)));
        meaning
    }

    fn reference_in_macro<'a>(&'a self, found: &Found<'a>) -> WorkspaceReference<'a> {
        let (reader, span) = (&self.readers[found.reader], found.entry.span());
        WorkspaceReference {
            crate_name: reader.crate_name(),
            file: reader.get_file(span.file_id()),
            span,
            kind: found.meaning.kind,
            is_write: false,
            is_macro_expansion: false,
            written: found.entry.written(),
            source_root: self.folder_of(found.reader),
            unit_key: self.unit_keys.get(found.reader).and_then(|unit| unit.as_deref()),
        }
    }

    /// What the references of `def` are uses of. One of an implementation is listed with what names it alone, and one of a trait with all that
    /// implements it.
    pub fn items_of_references<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Items<'a> {
        self.items_of_declarations(&self.reference_declarations(def))
    }

    /// A query at a shared declaration names all the variants made from that token.
    pub fn items_at_declaration<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Items<'a> {
        self.items_of_declarations(&self.declarations_of(def))
    }

    fn items_of_declarations<'a>(&'a self, declared: &[ResolvedDefinition<'a>]) -> Items<'a> {
        let all: Vec<Meaning<'a>> = declared.iter().map(|def| self.meaning_of(def)).collect();
        Items { is_of_trait: extract_impl_trait(&all[0].path).is_none(), all, crates: declared.iter().filter_map(|def| def.reader_idx).collect() }
    }

    /// What is renamed with `def` where it is declared: also what the body of a macro declares at that place. `places`: those of the name in such bodies.
    pub(super) fn items_renamed_with<'a>(&'a self, def: &ResolvedDefinition<'a>, places: &InMacros<'a>) -> Items<'a> {
        self.renamed_with(def, places).0
    }

    /// The same, and those declared in the body of a macro with `def`, each with where an index has it.
    fn renamed_with<'a>(&'a self, def: &ResolvedDefinition<'a>, places: &InMacros<'a>) -> (Items<'a>, Vec<(usize, &'a RefEntry)>) {
        // An implementation goes with the item of the trait, in each crate that has that.
        let of_trait = extract_impl_trait(def.path).and_then(|_| self.find_trait_item_declaration(def));
        let declared: Vec<_> = self.declarations_of(def).into_iter().chain(of_trait.iter().flat_map(|item| self.declarations_of(item))).collect();
        let crates = declared.iter().filter_map(|def| def.reader_idx).collect();
        let (mut items, mut beside) = (Items { all: declared.iter().map(|def| self.meaning_of(def)).collect(), crates, is_of_trait: true }, Vec::new());
        let declared: Vec<Vec<&Found<'a>>> = places.values().map(|all| of_role(all, def.kind).filter(|of| of.entry.is_declared_in_macro()).collect()).collect();
        loop {
            let before = items.all.len();
            for all in &declared {
                if all.iter().any(|of| items.has(&of.meaning)) {
                    for of in all {
                        if !items.has(&of.meaning) {
                            items.all.push(of.meaning.clone());
                            beside.push((of.reader, of.entry));
                        }
                    }
                }
            }
            if items.all.len() == before {
                return (items, beside);
            }
        }
    }

    /// Adds the names in the bodies of macros that stand for `def` to its references.
    pub(super) fn add_names_in_macros<'a>(&'a self, declared: &[ResolvedDefinition<'a>], refs: &mut Vec<WorkspaceReference<'a>>) {
        let items = self.items_of_declarations(declared);
        let places = self.names_in_macros(declared[0].name);
        let edited = places.iter().filter(|((file, ..), _)| !self.is_external_path(file)).map(|(_, all)| all);
        let found = edited.filter_map(|all| all.iter().find(|of| items.has(&of.meaning))).map(|of| self.reference_in_macro(of));
        add_new(refs, found.collect());
    }

    /// Adds what a rename of `def` changes for the bodies of macros: the names there, and the uses of what they declare beside it. It is
    /// refused when one of the names stands for something else, too. Tells whether a body declares `def`. `others`: gets what such a name stands for
    /// in another crate that compiles the file, with its place.
    pub(super) fn add_renamed_in_macros<'a>(
        &'a self,
        def: &ResolvedDefinition<'a>,
        places: &InMacros<'a>,
        refs: &mut Vec<WorkspaceReference<'a>>,
        others: &mut Vec<Other<'a>>,
    ) -> Result<bool, RenameRefusal> {
        let (items, beside) = self.renamed_with(def, places);
        let (mut found, mut is_declared) = (Vec::new(), false);
        for ((file, line, _), all) in places {
            let Some(first) = of_role(all, def.kind).find(|of| items.has(&of.meaning)) else { continue };
            self.check_macro_file(def.name, file, *line)?;
            for other in of_role(all, def.kind).filter(|of| !items.has(&of.meaning)) {
                if self.sharing(file).is_empty() || self.are_of_one_crate(other.reader, first.reader) {
                    return Err(RenameRefusal::NameInMacro { name: def.name.to_string(), file: file.display().to_string(), line: *line, other: other.meaning.described() });
                }
                let item = self.finalize_reader_resolution(other.reader, self.readers[other.reader].resolve_ref_definition(other.entry));
                others.push((item, file.clone(), *line));
            }
            is_declared |= all.iter().any(|of| of.entry.is_declared_in_macro() && items.all[0].is_same(&of.meaning));
            found.push(self.reference_in_macro(first));
        }
        // One name that a call is given can declare a trait and a macro.
        for twin in self.declared_by_one_name(def) {
            found.extend(self.uses_of(&twin));
        }
        for (idx, entry) in beside {
            let reader = &self.readers[idx];
            let explicit = (reader.get_str(entry.target_file_offset()), entry.target_line(), DefKind::from(entry.kind), def.name);
            let unit = Some(reader.target_unit(entry));
            found.extend(self.find_references_for_unit_with_target(reader.get_str(entry.target_path_offset()), unit, Some(explicit)));
        }
        add_new(refs, found);
        Ok(is_declared)
    }

    /// Refuses the rename of `name` that would change the body of a macro in a dependency.
    fn check_macro_file(&self, name: &str, file: &Path, line: u32) -> Result<(), RenameRefusal> {
        let is_edited = !self.is_external_path(file);
        is_edited.then_some(()).ok_or_else(|| RenameRefusal::NameInOtherMacro { name: name.to_string(), file: file.display().to_string(), line })
    }

    /// The other items that the name declares by which `def` is declared, in the call of a macro.
    fn declared_by_one_name<'a>(&'a self, def: &ResolvedDefinition<'a>) -> Vec<ResolvedDefinition<'a>> {
        let Some(idx) = def.reader_idx.filter(|_| !def.is_macro_expansion) else { return Vec::new() };
        let reader = &self.readers[idx];
        let Some(file) = reader.find_file_id(def.file) else { return Vec::new() };
        let there = self.unit_match.defs_in_file_up_to(idx, file, def.start_line).iter().rev().take_while(|&&(_, line, _)| line == def.start_line);
        let there = there.filter_map(|&(_, _, number)| reader.definitions().get(number as usize)).filter(|other| {
            let is_other = (DefKind::from(other.kind), reader.get_str(other.path_offset())) != (def.kind, def.path);
            other.span().start_col() == def.start_col && is_other && !other.is_macro_expansion() && reader.get_str(other.name_offset()) == def.name
        });
        there.map(|other| self.make_resolved_definition(idx, other)).collect()
    }

    /// The names in the bodies of macros that stand for the variable, the parameter or the lifetime `name` that `file` declares at `place`, and
    /// why it cannot be renamed, if one cannot be changed. The other places of such a name are all in its item, and the text tells them.
    pub fn names_in_macros_of<'a>(&'a self, name: &'a str, file: &'a str, place: (u32, u32)) -> (Vec<WorkspaceReference<'a>>, Option<RenameRefusal>) {
        let known = self.sharing_asked(file).first().map(|&(idx, fid)| self.one_path(self.path_of_file(idx, self.readers[idx].get_file(fid))));
        let item = Meaning { path: Cow::Borrowed(name), kind: DefKind::Local, file: known.map_or(Cow::Borrowed(file), Cow::Owned), place, crates: [None; 2] };
        let (mut found, mut refusal) = (Vec::new(), None);
        for ((file, line, _), all) in &self.names_in_macros(name) {
            let Some(first) = of_role(all, DefKind::Local).find(|of| item.is_same(&of.meaning)) else { continue };
            let other = of_role(all, DefKind::Local).find(|of| !item.is_same(&of.meaning));
            let is_changed = self.check_macro_file(name, file, *line).and_then(|()| match other {
                Some(other) => Err(RenameRefusal::NameInMacro { name: name.to_string(), file: file.display().to_string(), line: *line, other: other.meaning.described() }),
                None => Ok(()),
            });
            refusal = refusal.or(is_changed.err());
            found.push(self.reference_in_macro(first));
        }
        (found, refusal)
    }

    /// The places that have the name of `def`, which a macro made: where it is used, and then in the body that declares it. Its own place is where the macro is
    /// called.
    pub fn places_of_made<'a: 'b, 'b>(&'a self, def: &'b ResolvedDefinition<'a>) -> impl Iterator<Item = WorkspaceReference<'a>> + 'b {
        // What a macro is called with can name other items too: `$name` and `other::$name` of its body.
        let of_type = |kind: DefKind| match kind {
            DefKind::StructCtor => DefKind::Struct,
            DefKind::VariantCtor => DefKind::Variant,
            kind => kind,
        };
        let is_alone = move |r: &WorkspaceReference<'a>| {
            let there = self.find_definition_at(&r.resolved_path().to_string_lossy(), r.span.start_line(), r.span.start_col());
            !r.is_macro_expansion && there.is_some_and(|there| (there.path, of_type(there.kind)) == (def.path, of_type(def.kind)))
        };
        let declared = || {
            let (item, places) = (self.meaning_of(def), self.names_in_macros(def.name));
            let declared = places.values().flatten().find(|of| of.entry.is_declared_in_macro() && item.is_same(&of.meaning));
            declared.map(|of| self.reference_in_macro(of))
        };
        self.uses_of(def).into_iter().filter(is_alone).chain(std::iter::once_with(declared).flatten())
    }
}

/// What a rename of something that is a `kind` has to do with: `Config { size }` is the field and its value, and a rename is about one of them.
fn of_role<'f, 'a>(all: &'f [Found<'a>], kind: DefKind) -> impl Iterator<Item = &'f Found<'a>> {
    all.iter().filter(move |of| (of.meaning.kind == DefKind::Field) == (kind == DefKind::Field))
}

/// Adds those of `found` to `refs` whose places it does not have.
fn add_new<'a>(refs: &mut Vec<WorkspaceReference<'a>>, found: Vec<WorkspaceReference<'a>>) {
    let place = |r: &WorkspaceReference<'_>| (r.resolved_path(), r.span.start_line(), r.span.start_col());
    let mut known: HashSet<_> = if found.is_empty() { HashSet::new() } else { refs.iter().map(place).collect() };
    refs.extend(found.into_iter().filter(|r| known.insert(place(r))));
}
