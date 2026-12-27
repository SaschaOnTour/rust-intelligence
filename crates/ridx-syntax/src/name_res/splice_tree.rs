/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items of a crate with a tree of other modules, as it has them in another configuration. Most modules are the same there: what was
//! collected of these is taken over, and only the rest is read.

use std::collections::HashMap;

use super::db::{FileId, ItemDb, ModuleId, SourceDb};
use super::def_collect::{assign_overlay_item_ids, match_module_index_defs, CollectedCrate, Collector, MacroScopeVec};
use super::impl_collect::LocalImplArena;
use super::include_eval::is_include_call_path;
use super::mod_tree::{ModChild, ModuleData, ModuleTree, MOD_FLAG_MACRO_USE};
use super::per_ns::LocalItemId;
use super::use_tree::{FlatUse, UseArena};
use crate::parser::parse;
use crate::sema_fn::norm_ident;
use crate::syntax_kind::SyntaxKind as K;
use crate::tree::{NodeId, SyntaxTree};

/// A macro that a module calls by its name alone where items stand. Which items the call makes hangs on the macro that is seen there.
#[derive(Clone, Copy, Debug)]
pub(super) struct ItemCall {
    module: ModuleId,
    /// The name, in the strings of the arena. `None` for `include!`, whose argument can call any.
    name: Option<(u32, u32)>,
    /// The macro of that name that is above it in the text.
    of: LocalItemId,
}

impl LocalImplArena {
    /// Whether a module includes a file.
    pub(super) fn has_include(&self) -> bool {
        self.calls.iter().any(|call| call.name.is_none())
    }

    /// Keeps which macro `call` takes, one in the text of `module` that has the macros `above` above it.
    pub(super) fn note_call(&mut self, module: ModuleId, st: &SyntaxTree<'_>, call: NodeId, above: &MacroScopeVec) {
        let Some(path) = st.child(call, K::Path).map(|path| st.text(path).trim()) else { return };
        let name = (!is_include_call_path(path)).then(|| norm_ident(path));
        if name.is_some_and(|name| name.contains("::")) {
            return;
        }
        let of = above.iter().rfind(|(known, ..)| Some(known.as_str()) == name).map_or(LocalItemId::NONE, |(.., of, _)| *of);
        let text = |(start, end): (u32, u32)| &self.strings[start as usize..end as usize];
        let mut known = self.calls.iter().rev().take_while(|known| known.module == module);
        if !known.any(|known| known.of == of && known.name.map(text) == name) {
            let name = name.map(|name| self.push_str(name));
            self.calls.push(ItemCall { module, name, of });
        }
    }
}

/// What was collected of the crate with the tree `tree`, by its modules.
struct Known<'a> {
    all: &'a CollectedCrate,
    tree: &'a ModuleTree,
    calls: HashMap<ModuleId, Vec<ItemCall>>,
    macros: HashMap<ModuleId, Vec<(LocalItemId, u32, u32)>>,
}

impl<'a> Known<'a> {
    fn new(all: &'a CollectedCrate, tree: &'a ModuleTree) -> Self {
        let mut known = Self { all, tree, calls: HashMap::new(), macros: HashMap::new() };
        for call in &all.local_impls.calls {
            known.calls.entry(call.module).or_default().push(*call);
        }
        for body in &all.macro_bodies {
            known.macros.entry(all.items[body.0 .0 as usize].module).or_default().push(*body);
        }
        known
    }

    /// The body of a macro.
    fn body(&self, of: LocalItemId) -> Option<&str> {
        let (start, end) = self.all.body_of(of)?;
        Some(&self.all.strings[start as usize..end as usize])
    }
}

/// Goes through the modules of the new tree in the order in which [`Collector::walk_module`] does.
struct Walk<'a, 'c, F> {
    known: Known<'a>,
    coll: Collector<'c>,
    get_tree: F,
    /// The modules that have the items that they had.
    is_kept: Vec<bool>,
    /// The macros above the module.
    above: MacroScopeVec,
}

/// Whether a macro made `module`, whose items were collected with the call.
fn is_made(module: &ModuleData) -> bool {
    module.is_inline() && module.inline_node == u32::MAX
}

/// Whether the macros of `module` are seen behind it.
fn hands_on(module: &ModuleData) -> bool {
    module.flags & MOD_FLAG_MACRO_USE != 0
}

/// The place of each module in the order in which they are read.
fn reading_order(tree: &ModuleTree) -> Vec<usize> {
    let (mut order, mut next, mut count) = (vec![usize::MAX; tree.modules.len()], vec![ModuleId::ROOT], 0);
    while let Some(module) = next.pop() {
        let of = tree.module(module);
        order[module.0 as usize] = if is_made(of) { order[of.parent.0 as usize] } else { count };
        count += 1;
        next.extend(tree.children(module).iter().rev().map(|edge| edge.child));
    }
    order
}

impl CollectedCrate {
    /// What the crate has with the tree `tree` and the texts of `dirty_files`. This is what it has with the tree `known`, whose numbers `tree`
    /// [has as well](ModuleTree::numbered_as). The second list has the numbers here of the imports, `u32::MAX` for those that were read.
    pub(super) fn splice_tree<'t>(
        &self,
        db: &dyn ItemDb,
        sources: &dyn SourceDb,
        (known, tree): (&ModuleTree, &ModuleTree),
        dirty_files: &[FileId],
        get_tree: impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
    ) -> (Self, Vec<u32>) {
        let out = Self {
            mod_index_defs: match_module_index_defs(db, tree),
            items: self.items.clone(),
            strings: self.strings.clone(),
            uses: UseArena { strings: self.uses.strings.clone(), segs: self.uses.segs.clone(), ..UseArena::default() },
            declared: Vec::new(),
            textual_macros: Vec::new(),
            macro_bodies: Vec::new(),
            local_impls: self.local_impls.clone(),
            scan_all_impls: self.scan_all_impls,
            next_overlay_seq: self.next_overlay_seq,
        };
        let (coll, is_kept) = (Collector::new(db, sources, tree, dirty_files, out), vec![false; tree.modules.len()]);
        let mut walk = Walk { known: Known::new(self, known), coll, get_tree, is_kept, above: MacroScopeVec::new() };
        walk.enter(ModuleId::ROOT, None);
        let Walk { coll: Collector { mut out, .. }, is_kept, .. } = walk;

        // What was read stands behind what was known. Of that, only what is in a module that was kept goes on.
        let is_kept = |module: ModuleId| module.is_some() && is_kept[module.0 as usize];
        let of_item = |item: LocalItemId| self.items.get(item.0 as usize).is_none_or(|known| is_kept(known.module));
        out.macro_bodies.splice(0..0, self.macro_bodies.iter().filter(|(id, ..)| of_item(*id)).copied());
        out.declared.splice(0..0, self.declared.iter().filter(|(module, _)| is_kept(*module)).copied());
        let kept = (0..).zip(&self.uses.uses).filter(|(_, import)| is_kept(import.module)).map(|(number, import)| (*import, number));
        let read = std::mem::take(&mut out.uses.uses).into_iter().map(|import| (import, u32::MAX));
        let (order, mut imports) = (reading_order(tree), kept.chain(read).collect::<Vec<(FlatUse, u32)>>());
        // Of two globs that bring one name the first one can count.
        imports.sort_by_key(|(import, _)| order[import.module.0 as usize]);
        let numbers;
        (out.uses.uses, numbers) = imports.into_iter().unzip();
        out.uses.extern_crates.splice(0..0, self.uses.extern_crates.iter().filter(|known| is_kept(known.module)).copied());
        out.local_impls = out.local_impls.only(|at, known| at >= self.local_impls.impls.len() || is_kept(known.module), of_item);
        for item in out.items[..self.items.len()].iter_mut().filter(|known| !is_kept(known.module)) {
            item.leave();
        }
        out.keep_numbers(self, |module| !is_kept(module));
        assign_overlay_item_ids(&mut out);
        out.find_macros_in_order(tree);
        (out, numbers)
    }
}

/// The module around another one: what was known of it goes for it, or it was read from this text.
#[derive(Clone, Copy)]
enum Around<'s, 't> {
    Kept,
    Read(FileId, &'s SyntaxTree<'t>),
}

impl<'t, F: FnMut(FileId) -> Option<&'t SyntaxTree<'t>>> Walk<'_, '_, F> {
    /// Takes `module` and those that are in it. `around`: the module around it.
    fn enter(&mut self, module: ModuleId, around: Option<Around<'_, '_>>) {
        let of = *self.coll.mod_tree.module(module);
        if !of.file.is_some() || of.is_unresolved() {
            return;
        }
        // What is written in the text of another module goes with that.
        let own;
        let text: &SyntaxTree<'_> = match around.filter(|_| of.is_inline()) {
            Some(Around::Kept) => return self.keep(module),
            None if self.is_same(module) => return self.keep(module),
            Some(Around::Read(file, text)) if file == of.file => text,
            _ => match (self.get_tree)(of.file) {
                Some(known) => known,
                None => {
                    own = parse(self.coll.sources.file_text(of.file));
                    &own
                }
            },
        };
        self.coll.read_module(module, text, &mut self.above, self.known.all.items.len());
        self.enter_children(module, Around::Read(of.file, text));
    }

    fn enter_children(&mut self, module: ModuleId, around: Around<'_, '_>) {
        let tree = self.coll.mod_tree;
        for edge in tree.children(module) {
            let above = self.above.len();
            self.enter(edge.child, Some(around));
            if !hands_on(tree.module(edge.child)) {
                self.above.truncate(above);
            }
        }
    }

    /// Takes over what is known of `module`.
    fn keep(&mut self, module: ModuleId) {
        self.is_kept[module.0 as usize] = true;
        let all = self.known.all;
        for (id, start, end) in self.macros_from(module) {
            let item = &all.items[id.0 as usize];
            let name = &all.strings[item.name_start as usize..item.name_end as usize];
            self.above.push((name.to_string(), self.coll.macro_defs.len(), id, item.index_def));
            self.coll.macro_defs.push((name.to_string(), all.strings[start as usize..end as usize].to_string(), None));
        }
        self.enter_children(module, Around::Kept);
    }

    /// The macros that are seen behind the text of `module` itself, as they were. A module that a macro made can hand its own on there.
    fn macros_from(&self, module: ModuleId) -> Vec<(LocalItemId, u32, u32)> {
        let (tree, mut own, mut next) = (self.coll.mod_tree, Vec::new(), vec![module]);
        let goes_with_another = |of: ModuleId| is_made(tree.module(of)) && hands_on(tree.module(of));
        if goes_with_another(module) {
            return own;
        }
        while let Some(of) = next.pop() {
            own.extend(self.known.macros.get(&of).into_iter().flatten().copied());
            next.extend(tree.children(of).iter().map(|edge| edge.child).filter(|&child| goes_with_another(child)));
        }
        own.sort_unstable_by_key(|(id, ..)| *id);
        own
    }

    /// Whether the file that is `module` has the items that it had, with those of the modules that are written in it.
    fn is_same(&self, module: ModuleId) -> bool {
        let (known, tree) = (&self.known, self.coll.mod_tree);
        let file = tree.module(module).file;
        if self.coll.dirty_files.contains(&file) || known.tree.modules.get(module.0 as usize).is_none_or(|before| before.file != file) {
            return false;
        }
        let (mut own, mut next) = (vec![module], 0);
        while let Some(&of) = own.get(next) {
            let (before, now) = (known.tree.children(of), tree.children(of));
            // The file of one can leave itself out, and another file can be there in its place.
            let is_there = |(one, other): (&ModChild, &ModChild)| one.child == other.child && one.vis == other.vis;
            if before.len() != now.len() || !before.iter().zip(now).all(is_there) {
                return false;
            }
            own.extend(now.iter().map(|edge| edge.child).filter(|&child| tree.module(child).is_inline()));
            next += 1;
        }
        // The macros that another file hands on are not known yet.
        let is_other = |edge: &ModChild| hands_on(tree.module(edge.child)) && !tree.module(edge.child).is_inline();
        let hands_on = own.iter().any(|&of| tree.children(of).iter().any(is_other));
        own.iter().filter_map(|of| known.calls.get(of)).flatten().all(|call| !hands_on && self.takes_the_same(call, &own))
    }

    /// Whether `call`, one in the text that has the modules `own`, takes a macro with the same body as before.
    fn takes_the_same(&self, call: &ItemCall, own: &[ModuleId]) -> bool {
        let (Some((start, end)), all) = (call.name, self.known.all) else { return false };
        if all.items.get(call.of.0 as usize).is_some_and(|before| own.contains(&before.module)) {
            return true;
        }
        let name = &all.local_impls.strings[start as usize..end as usize];
        let now = self.above.iter().rfind(|(known, ..)| known == name).map(|(_, number, ..)| self.coll.macro_defs[*number].1.as_str());
        now == self.known.body(call.of)
    }
}
