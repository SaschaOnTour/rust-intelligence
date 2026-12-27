/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Incremental dirty-file splicing over [`CollectedCrate`]: tombstones dirty-file items in place
//! (keeping every clean [`LocalItemId`] identical) and re-scans ONLY modules residing in `dirty_files`.

use std::collections::HashMap;

use super::attr::{eval_inner_attrs, eval_outer_attrs};
use super::db::{FileId, ItemDb, ModuleId, SourceDb};
use super::db_impls::LocalImplId;
use super::def_collect::{assign_overlay_item_ids, CollectedCrate, Collector, LocalItemData, MacroScopeVec};
use super::impl_collect::{LocalAssocItem, LocalImplArena, LocalImplData};
use super::mod_tree::ModuleTree;
use super::per_ns::LocalItemId;
use super::use_tree::UseArena;
use crate::parser::parse;
use crate::sema_fn::norm_ident;
use crate::syntax_kind::SyntaxKind as K;
use crate::tree::{NodeId, SyntaxTree};

pub(super) struct SplicedCrate {
    pub(super) collected: CollectedCrate,
    /// Maps retained clean `FlatUse` slot `0..clean_use_map.len()` to its index in `clean_collected.uses.uses`.
    pub(super) clean_use_map: Vec<u32>,
    pub(super) next_overlay_seq: u32,
}

impl CollectedCrate {
    pub(super) fn splice_dirty_files<'t>(
        &self,
        db: &dyn ItemDb,
        sources: &dyn SourceDb,
        mod_tree: &ModuleTree,
        dirty_files: &[FileId],
        get_tree: &mut impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
    ) -> SplicedCrate {
        // What a module includes is read with it, from another file.
        let is_read = |module: ModuleId| module.is_some() && dirty_files.contains(&mod_tree.module(module).file);
        let mut items = Vec::with_capacity(self.items.len() + 16);
        items.extend_from_slice(&self.items);
        items.iter_mut().filter(|it| is_read(it.module)).for_each(LocalItemData::leave);

        let mut uses = UseArena {
            strings: self.uses.strings.clone(),
            segs: self.uses.segs.clone(),
            uses: Vec::with_capacity(self.uses.uses.len() + 8),
            extern_crates: Vec::with_capacity(self.uses.extern_crates.len()),
        };
        let mut clean_use_map = Vec::with_capacity(self.uses.uses.len());
        for (old_idx, u) in self.uses.uses.iter().enumerate() {
            let f = mod_tree.module(u.module).file;
            if !dirty_files.contains(&f) {
                uses.uses.push(*u);
                clean_use_map.push(old_idx as u32);
            }
        }
        for ec in &self.uses.extern_crates {
            let f = mod_tree.module(ec.module).file;
            if !dirty_files.contains(&f) {
                uses.extern_crates.push(*ec);
            }
        }

        let is_kept = |id: LocalItemId| !is_read(self.items[id.0 as usize].module);
        let local_impls = self.local_impls.only(|_, imp| !is_read(imp.module), is_kept);
        let macro_bodies: Vec<(LocalItemId, u32, u32)> = self.macro_bodies.iter().copied().filter(|&(lid, ..)| is_kept(lid)).collect();

        let mut owned_dirty: HashMap<FileId, SyntaxTree<'_>> = HashMap::new();
        for &df in dirty_files {
            if df.is_some() && get_tree(df).is_none() {
                owned_dirty.entry(df).or_insert_with(|| parse(sources.file_text(df)));
            }
        }

        let out = CollectedCrate {
            mod_index_defs: self.mod_index_defs.clone(),
            items,
            strings: self.strings.clone(),
            uses,
            declared: self.declared_outside_of(dirty_files, mod_tree),
            textual_macros: Vec::new(),
            macro_bodies,
            local_impls,
            scan_all_impls: self.scan_all_impls,
            next_overlay_seq: self.next_overlay_seq,
        };
        let mut coll = Collector::new(db, sources, mod_tree, dirty_files, out);

        let mut macro_env = MacroScopeVec::new();
        for m in &mod_tree.modules {
            if !m.file.is_some() || m.is_unresolved() || !dirty_files.contains(&m.file) {
                continue;
            }
            let st: &SyntaxTree<'_> = match get_tree(m.file) {
                Some(t) => t,
                None => &owned_dirty[&m.file],
            };
            let Some(container) = find_module_container_in_file(mod_tree, m.id, st, db) else {
                continue;
            };
            let mod_def = coll.out.mod_index_defs[m.id.0 as usize];
            coll.scratch_idx_defs.clear();
            if mod_def.is_some() {
                db.module_defs(mod_def, &mut coll.scratch_idx_defs);
            }
            macro_env.clear();
            let item_mark = coll.out.items.len();
            coll.scan_items(m.id, m.file, st, container, &mut macro_env, 0);
            coll.supplement_indexed_defs(m.id, m.file, item_mark);
        }

        coll.out.keep_numbers(self, is_read);
        assign_overlay_item_ids(&mut coll.out);
        coll.out.find_macros_in_order(mod_tree);
        let seq = coll.out.next_overlay_seq;
        SplicedCrate { collected: coll.out, clean_use_map, next_overlay_seq: seq }
    }
}

impl LocalImplArena {
    /// The impls that `is_impl` holds for, given the number of each, and what it has of the traits and aliases that `is_item` holds for.
    pub(super) fn only(&self, is_impl: impl Fn(usize, &LocalImplData) -> bool, is_item: impl Fn(LocalItemId) -> bool) -> Self {
        if self.impls.is_empty() && self.trait_assocs.is_empty() && self.type_aliases.is_empty() {
            return Self::default();
        }
        let mut only = Self {
            strings: self.strings.clone(),
            segs: self.segs.clone(),
            generic_params: self.generic_params.clone(),
            impls: Vec::with_capacity(self.impls.len() + 4),
            assoc_items: Vec::with_capacity(self.assoc_items.len() + 8),
            trait_assocs: Vec::with_capacity(self.trait_assocs.len()),
            raw_trait_supers: self.raw_trait_supers.iter().filter(|of| is_item(of.trait_item)).copied().collect(),
            local_trait_supers: Vec::new(),
            type_aliases: self.type_aliases.iter().filter(|alias| is_item(alias.item_id)).copied().collect(),
            calls: Vec::new(),
        };
        for (_, imp) in self.impls.iter().enumerate().filter(|(at, imp)| is_impl(*at, imp)) {
            let (id, assoc_start) = (LocalImplId(only.impls.len() as u32), only.assoc_items.len() as u32);
            only.assoc_items.extend(self.impl_assocs(imp).iter().map(|item| LocalAssocItem { owner_impl: id, ..*item }));
            only.impls.push(LocalImplData { id, assoc_start, ..*imp });
        }
        for &(id, start, len) in self.trait_assocs.iter().filter(|(id, ..)| is_item(*id)) {
            only.trait_assocs.push((id, only.assoc_items.len() as u32, len));
            only.assoc_items.extend_from_slice(&self.assoc_items[start as usize..start as usize + len as usize]);
        }
        only
    }
}

pub(super) fn find_module_container_in_file(tree: &ModuleTree, mod_id: ModuleId, st: &SyntaxTree<'_>, db: &dyn ItemDb) -> Option<NodeId> {
    let m = tree.module(mod_id);
    if !m.is_inline() {
        return Some(st.root());
    }
    let parent_cont = find_module_container_in_file(tree, m.parent, st, db)?;
    let is_it = |&node: &NodeId| st.kind(node) == K::Module && st.child(node, K::Name).is_some_and(|name| norm_ident(st.text(name)) == tree.name(mod_id));
    // There may be another one of that name that the configuration leaves out.
    st.children(parent_cont).filter(is_it).find_map(|node| {
        let (body, mut attrs) = (st.child(node, K::ItemList)?, eval_outer_attrs(st, node, db, tree.krate));
        eval_inner_attrs(st, body, db, tree.krate, &mut attrs);
        attrs.enabled.then_some(body)
    })
}
