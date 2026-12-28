/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Module discovery and definition resolution for edited files.

use super::*;

impl CrateSnapshot {
    /// Incrementally merges `dirty_files` from `overlay_sources` over the cached clean crate state.
    /// Returns `(Some(new_mod_tree), def_map)` only when a dirty edit altered `mod` declarations;
    /// returns `(None, def_map)` on the fast path (`self.mod_tree` remains valid as-is).
    /// The map has the names of the modules, and not the imports that they came from (`uses`, `resolved_uses`, `diagnostics`).
    pub fn with_dirty_files<'t>(
        &self,
        db: &dyn ItemDb,
        overlay_sources: &dyn SourceDb,
        dirty_files: &[FileId],
        mut get_tree: impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
    ) -> (Option<Arc<ModuleTree>>, CrateDefMap) {
        let tree = self.dirty_module_tree(db, overlay_sources, dirty_files, &mut get_tree);
        self.with_dirty_tree(db, overlay_sources, dirty_files, get_tree, tree)
    }

    /// Discover modules, including those created by macros, before solving imports.
    /// Call `ensure_dirty_base` first. An unchanged tree needs no discovery pass.
    pub fn dirty_module_tree<'t>(
        &self,
        db: &dyn ItemDb,
        overlay_sources: &dyn SourceDb,
        dirty_files: &[FileId],
        mut get_tree: impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
    ) -> Option<ModuleTree> {
        if dirty_files.is_empty() {
            return None;
        }
        let base = self.dirty_base.as_ref()?;
        // A changed include can declare items in another module, even through a macro.
        let is_of_other = |&(file, module): &(FileId, ModuleId)| self.mod_tree.module(module).file != file && dirty_files.contains(&file);
        let is_unknown = |file: &FileId| !self.mod_tree.file_to_modules.iter().any(|(known, _)| known == file);
        let is_included = self.mod_tree.file_to_modules.iter().any(is_of_other) || base.clean_collected.local_impls.has_include() && dirty_files.iter().any(is_unknown);
        if !is_included && !Self::mod_structure_maybe_changed(&self.mod_tree, &base.clean_file_mod_hashes, db, overlay_sources, dirty_files, &mut get_tree) {
            return None;
        }
        let root_file = self.mod_tree.module(ModuleId::ROOT).file;
        let of_plain = Some(file_mod_fingerprint(&base.plain, db, self.mod_tree.krate));
        let plain = |file: FileId| (base.clean_file_mod_hashes.get(&file).copied() == of_plain).then_some(&base.plain);
        let clean = |file: FileId| Some(file).filter(|file| !dirty_files.contains(file)).and_then(|file| base.trees.get(&file).map(OwnedTree::tree).or_else(|| plain(file)));
        let new_mt = ModuleTree::build_cached(db, overlay_sources, self.mod_tree.krate, root_file, |file| get_tree(file).or_else(|| clean(file)));
        (is_included || !mod_trees_structurally_equal(&self.mod_tree, &new_mt)).then(|| new_mt.numbered_as(&self.mod_tree))
    }

    /// Finish a map with the result of [`Self::dirty_module_tree`] for these same inputs.
    /// Repeat discovery first if any file or setting changed.
    pub fn with_dirty_tree<'t>(
        &self,
        db: &dyn ItemDb,
        overlay_sources: &dyn SourceDb,
        dirty_files: &[FileId],
        mut get_tree: impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
        tree: Option<ModuleTree>,
    ) -> (Option<Arc<ModuleTree>>, CrateDefMap) {
        if dirty_files.is_empty() {
            let mut ext_c = self.ext_cache.borrow_mut();
            if let Some(base) = &self.dirty_base {
                return (None, CrateDefMap::from_collected(db, &self.mod_tree, base.clean_collected.clone(), &[], &mut ext_c));
            }
            let coll = collect_crate_items(db, overlay_sources, &self.mod_tree, &[], &mut get_tree);
            return (None, CrateDefMap::from_collected(db, &self.mod_tree, coll, &[], &mut ext_c));
        }
        let Some(base) = &self.dirty_base else {
            let root_file = self.mod_tree.module(ModuleId::ROOT).file;
            let new_mt = ModuleTree::build_cached(db, overlay_sources, self.mod_tree.krate, root_file, &mut get_tree);
            let coll = collect_crate_items(db, overlay_sources, &new_mt, dirty_files, &mut get_tree);
            let mut ext_c = self.ext_cache.borrow_mut();
            let dm = CrateDefMap::from_collected(db, &new_mt, coll, dirty_files, &mut ext_c);
            let changed = !mod_trees_structurally_equal(&self.mod_tree, &new_mt);
            return (changed.then(|| Arc::clone(&dm.mod_tree)), dm);
        };
        if let Some(new_mt) = tree {
            let clean = |file: FileId| Some(file).filter(|file| !dirty_files.contains(file)).and_then(|file| base.trees.get(&file).map(OwnedTree::tree));
            let tree_of = |file| get_tree(file).or_else(|| clean(file));
            let (coll, clean_use_map) = base.clean_collected.splice_tree(db, overlay_sources, (&self.mod_tree, &new_mt), dirty_files, tree_of);
            let mut ext_c = self.ext_cache.borrow_mut();
            let dm = self.finish(CrateDefMap::from_collected_beside(db, &new_mt, coll, dirty_files, &mut ext_c, Some((&self.clean_def_map, &clean_use_map))));
            return (Some(Arc::clone(&dm.mod_tree)), dm);
        }

        let spliced = base.clean_collected.splice_dirty_files(db, overlay_sources, &self.mod_tree, dirty_files, &mut get_tree);
        let next_seq = spliced.next_overlay_seq;
        let mut ext_c = self.ext_cache.borrow_mut();
        let mut map = base.clean_solver_base.solve_dirty(db, &self.mod_tree, &base.clean_collected, &self.clean_def_map, spliced, dirty_files, &mut ext_c);
        resolve_local_impls_and_assocs(&mut map, db, &self.mod_tree, &mut ext_c, next_seq);
        drop(ext_c);
        (None, self.finish(map))
    }

    fn mod_structure_maybe_changed<'t>(
        mod_tree: &ModuleTree,
        clean_file_mod_hashes: &HashMap<FileId, u64>,
        db: &dyn ItemDb,
        overlay_sources: &dyn SourceDb,
        dirty_files: &[FileId],
        get_tree: &mut impl FnMut(FileId) -> Option<&'t SyntaxTree<'t>>,
    ) -> bool {
        let krate = mod_tree.krate;
        for &df in dirty_files {
            let Some(&expected_hash) = clean_file_mod_hashes.get(&df) else {
                return true;
            };
            let owned;
            let st: &SyntaxTree<'_> = match get_tree(df) {
                Some(t) => t,
                None => {
                    owned = parse(overlay_sources.file_text(df));
                    &owned
                }
            };
            if file_mod_fingerprint(st, db, krate) != expected_hash {
                return true;
            }
        }
        false
    }
}
