/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The rounds in which the imports of a crate are resolved, until nothing changes.
//!
//! A module gets no name by a `use …::*` while an import of its own that gives it the same name is not resolved: that one hides the other. What a name
//! stands for can change on the way all the same. Then the modules that have taken it with a `use …::*` forget it, and the next round gives them what is
//! there, in whatever order the imports are.

use std::collections::HashMap;
use std::ops::Range;

use super::db::{GlobalDefId, ItemDb, ItemKind, ModuleId};
use super::def_map::CrateDefMap;
use super::def_path::{apply_glob_use, resolve_use_leaf};
use super::ext_scope::ExtScopeCache;
use super::ident_key::IdentKey;
use super::mod_tree::ModuleTree;
use super::per_ns::{BindingOrigin, PerNs, ResolvedBinding};
use super::use_tree::{FlatUse, FlatUseKind, PathAnchor};
use crate::sema_fn::norm_ident;

/// More than any crate takes.
const MOST_ROUNDS: usize = 64;

/// Another map of the crate, and the numbers there of the imports: `u32::MAX`, or none, for one that it does not have.
pub(super) type Known<'a> = (&'a CrateDefMap, &'a [u32]);

pub(super) struct ImportRounds<'a> {
    db: &'a dyn ItemDb,
    mod_tree: &'a ModuleTree,
    ext_cache: &'a mut ExtScopeCache,
    /// The modules whose names another one has by a `use …::*`.
    is_taken: Vec<bool>,
    /// The names of such modules that stand for something else now.
    replaced: Vec<(ModuleId, IdentKey)>,
    /// The names that each module gets by an import that is not resolved yet, and by how many.
    awaited: Vec<HashMap<IdentKey, u32>>,
    /// Whether a `use …::*` has brought such a name in this round.
    is_waiting: bool,
    /// The modules of other crates whose names each import has brought, and how often its module had lost names by then. These modules stay as they are.
    brought: HashMap<usize, (GlobalDefId, u32)>,
    lost: Vec<u32>,
}

impl<'a> ImportRounds<'a> {
    pub fn new(db: &'a dyn ItemDb, mod_tree: &'a ModuleTree, ext_cache: &'a mut ExtScopeCache) -> Self {
        let brought = HashMap::new();
        Self { db, mod_tree, ext_cache, is_taken: Vec::new(), replaced: Vec::new(), awaited: Vec::new(), is_waiting: false, brought, lost: Vec::new() }
    }

    /// Resolves the imports `numbers` of `map`. What they take from other crates is the same as in the map `known`.
    pub fn run(&mut self, map: &mut CrateDefMap, numbers: Range<usize>, known: Option<Known<'_>>) {
        (self.is_taken, self.awaited) = (vec![false; map.scopes.len()], vec![HashMap::new(); map.scopes.len()]);
        self.lost = vec![0; map.scopes.len()];
        self.brought.clear();
        for number in numbers.clone() {
            let import = &map.uses.uses[number];
            if import.kind == FlatUseKind::Named && map.resolved_uses[number].is_empty() {
                *self.awaited[import.module.0 as usize].entry(IdentKey::new(map.uses.bind_name(import))).or_default() += 1;
            }
            self.note_taken(map, number);
        }
        for round in 0..MOST_ROUNDS {
            let mut is_changed = false;
            self.is_waiting = false;
            for number in numbers.clone() {
                is_changed |= match known.and_then(|known| self.found_before(map, number, known)) {
                    Some(found) => round == 0 && !found.is_empty() && self.bind(map, number, found),
                    None => self.step(map, number),
                };
            }
            is_changed |= !self.replaced.is_empty();
            self.forget_taken(map, numbers.clone());
            if !is_changed {
                if !self.is_waiting {
                    break;
                }
                // An import that leads nowhere hides nothing.
                self.awaited.iter_mut().for_each(HashMap::clear);
            }
        }
    }

    /// Resolves the import `number` with what the modules have now. Returns whether that changed something.
    fn step(&mut self, map: &mut CrateDefMap, number: usize) -> bool {
        let import = map.uses.uses[number];
        if import.kind != FlatUseKind::Glob {
            let found = resolve_use_leaf(map, self.db, self.mod_tree, self.ext_cache, &import);
            return !found.is_empty() && map.resolved_uses[number] != found && self.bind(map, number, found);
        }
        let (before, module) = (map.resolved_uses[number].types, import.module.0 as usize);
        let target = resolve_use_leaf(map, self.db, self.mod_tree, self.ext_cache, &import);
        let of_crate = target.types.filter(|of| !of.local_mod.is_some() && !of.local.is_some() && of.def.is_some()).map(|of| (of.def, self.lost[module]));
        if of_crate.is_some() && self.brought.get(&number).copied() == of_crate {
            return false;
        }
        let (awaited, mut is_all) = (&self.awaited[module], true);
        let mut waits = |name: &IdentKey| {
            let waits = !awaited.is_empty() && awaited.contains_key(name);
            is_all &= !waits;
            waits
        };
        let is_changed = apply_glob_use(map, self.db, self.mod_tree, self.ext_cache, (number, target), &mut waits);
        self.is_waiting |= !is_all;
        self.brought.extend(of_crate.filter(|_| is_all).map(|of| (number, of)));
        self.note_taken(map, number);
        if before.zip(map.resolved_uses[number].types).is_some_and(|(before, now)| !before.same_target(now)) {
            // It has led to another module until now.
            self.lost[module] += 1;
            let names: Vec<IdentKey> = map.scopes[import.module.0 as usize].entries.keys().cloned().collect();
            self.replaced.extend(names.into_iter().filter(|name| forget_glob(map, import.module, name)).map(|name| (import.module, name)));
        }
        is_changed
    }

    /// The module that the import `number` takes all names of is one whose names are taken.
    fn note_taken(&mut self, map: &CrateDefMap, number: usize) {
        if let Some(of) = module_taken(map, number) {
            self.is_taken[of.0 as usize] = true;
        }
    }

    /// Gives the module of the import `number` what that one stands for, in place of what it stood for before.
    fn bind(&mut self, map: &mut CrateDefMap, number: usize, found: PerNs) -> bool {
        let import = map.uses.uses[number];
        let before = std::mem::replace(&mut map.resolved_uses[number], found);
        let scope = &mut map.scopes[import.module.0 as usize];
        if import.kind == FlatUseKind::Underscore {
            let Some(found) = found.types.filter(|found| found.kind == ItemKind::Trait) else { return false };
            scope.unnamed_traits.retain(|known| before.types.is_none_or(|before| before.same_target(found) || !before.same_target(*known)));
            let is_new = !scope.unnamed_traits.iter().any(|known| known.same_target(found));
            if is_new {
                scope.unnamed_traits.push(found);
            }
            return is_new;
        }
        let (name, own) = (map.uses.bind_name(&import), |of: PerNs| of.rebind(import.vis, import.vis_mod, BindingOrigin::Explicit));
        let awaited = &mut self.awaited[import.module.0 as usize];
        if let Some(count) = awaited.get_mut(name).filter(|_| before.is_empty()) {
            *count -= 1;
            if *count == 0 {
                awaited.remove(name);
            }
        }
        // What a `use …::*` had brought under the name can be there again.
        self.lost[import.module.0 as usize] += u32::from(!before.is_empty());
        let before = own(before);
        let was = scope.get(name);
        let mut now = PerNs {
            types: was.types.filter(|_| was.types != before.types),
            values: was.values.filter(|_| was.values != before.values),
            macros: was.macros.filter(|_| was.macros != before.macros),
        };
        now.merge_explicit(own(found));
        if now == was {
            return false;
        }
        match scope.entries.get_mut(name) {
            Some(known) => *known = now,
            None => _ = scope.entries.insert(IdentKey::new(name), now),
        }
        let is_other = |(was, now): (Option<ResolvedBinding>, Option<ResolvedBinding>)| was.is_some_and(|was| now.is_none_or(|now| !was.same_target(now)));
        if self.is_taken[import.module.0 as usize] && [(was.types, now.types), (was.values, now.values), (was.macros, now.macros)].into_iter().any(is_other) {
            self.replaced.push((import.module, IdentKey::new(name)));
        }
        true
    }

    /// Takes the names that stand for something else now from the modules that have them by a `use …::*`, one of the imports `numbers`.
    fn forget_taken(&mut self, map: &mut CrateDefMap, numbers: Range<usize>) {
        if self.replaced.is_empty() {
            return;
        }
        let mut takers: HashMap<ModuleId, Vec<ModuleId>> = HashMap::new();
        for (of, taker) in numbers.filter_map(|number| Some((module_taken(map, number)?, map.uses.uses[number].module))) {
            takers.entry(of).or_default().push(taker);
        }
        while let Some((module, name)) = self.replaced.pop() {
            for &taker in takers.get(&module).into_iter().flatten() {
                if forget_glob(map, taker, &name) {
                    self.lost[taker.0 as usize] += 1;
                    self.replaced.push((taker, name.clone()));
                }
            }
        }
    }

    /// What the import `number` stands for in the map `known`, when it takes that from another crate, and one of the same name there.
    fn found_before(&self, map: &CrateDefMap, number: usize, (known, numbers): Known<'_>) -> Option<PerNs> {
        let (import, before) = (map.uses.uses[number], *numbers.get(number).filter(|&&before| before != u32::MAX)?);
        let is_one = import.kind != FlatUseKind::Glob && is_unshadowed_ext_use(map, self.mod_tree, &import) && names_same_crate(map, known, &import);
        is_one.then(|| known.resolved_uses[before as usize])
    }
}

/// The module of this crate that the import `number` takes all names of.
fn module_taken(map: &CrateDefMap, number: usize) -> Option<ModuleId> {
    let found = map.resolved_uses[number].types.filter(|_| map.uses.uses[number].kind == FlatUseKind::Glob)?;
    Some(found.local_mod).filter(|module| module.is_some())
}

/// Takes `name` from `module`, where that has it by a `use …::*`. Returns whether it does.
fn forget_glob(map: &mut CrateDefMap, module: ModuleId, name: &IdentKey) -> bool {
    let (entries, own) = (&mut map.scopes[module.0 as usize].entries, |of: Option<ResolvedBinding>| of.filter(|of| of.origin != BindingOrigin::Glob));
    let Some(was) = entries.get(name).copied() else { return false };
    let left = PerNs { types: own(was.types), values: own(was.values), macros: own(was.macros) };
    if left == was {
        return false;
    }
    if left.is_empty() {
        entries.remove(name);
    } else {
        entries.insert(name.clone(), left);
    }
    true
}

/// Whether the first name of `u`, one of another crate in `map`, is that in `clean` as well.
fn names_same_crate(map: &CrateDefMap, clean: &CrateDefMap, u: &FlatUse) -> bool {
    let first = norm_ident(map.uses.str_span(map.uses.seg_spans(u)[0]));
    let is_type = |found: Option<&PerNs>| found.is_some_and(|found| found.types.is_some());
    let is_hidden = || clean.scopes.get(u.module.0 as usize).is_none_or(|scope| is_type(scope.entries.get(first))) || is_type(clean.prelude.get(first));
    map.extern_prelude.get(first) == clean.extern_prelude.get(first) && (u.anchor == PathAnchor::ExternRoot || !is_hidden())
}

#[inline]
fn is_unshadowed_ext_use(map: &CrateDefMap, mod_tree: &ModuleTree, u: &FlatUse) -> bool {
    let spans = map.uses.seg_spans(u);
    if spans.len() < 2 || !map.edition.has_uniform_paths() {
        return false;
    }
    let first = norm_ident(map.uses.str_span(spans[0]));
    match u.anchor {
        PathAnchor::ExternRoot => map.extern_prelude.get(first).is_some_and(|&(cid, _)| cid != map.krate),
        PathAnchor::Bare => {
            if !map.extern_prelude.get(first).is_some_and(|&(cid, _)| cid != map.krate) {
                return false;
            }
            if map.prelude.get(first).is_some_and(|p| p.types.is_some()) {
                return false;
            }
            map.scopes[u.module.0 as usize].get(first).filter_visible(mod_tree, u.module).types.is_none()
        }
        _ => false,
    }
}
