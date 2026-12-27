/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The numbers of the modules in two trees of one crate. With the same ones, what is known of a module goes for both.

use super::db::{FileId, ModuleId, VisKind};
use super::mod_tree::{ModDiag, ModuleData, ModuleTree, MOD_FLAG_UNRESOLVED};

/// Stands for a module that a tree does not have.
const NONE: ModuleData = ModuleData {
    id: ModuleId::NONE,
    parent: ModuleId::NONE,
    file: FileId::NONE,
    decl_file: FileId::NONE,
    inline_node: u32::MAX,
    decl_start: 0,
    decl_end: 0,
    name_start: 0,
    name_end: 0,
    crate_path_start: 0,
    crate_path_end: 0,
    dir_start: 0,
    dir_end: 0,
    children_start: 0,
    children_len: 0,
    vis: VisKind::Private,
    flags: MOD_FLAG_UNRESOLVED,
};

impl ModuleTree {
    /// This tree with the numbers that `known`, another one of the crate, has for the modules of both: those of one path in one file. The
    /// others come behind those. A number of a module that is not here stands for an empty one, which no other module has.
    pub(super) fn numbered_as(mut self, known: &Self) -> Self {
        let mut numbers: Vec<ModuleId> = Vec::with_capacity(self.modules.len());
        let mut next = known.modules.len() as u32;
        for module in &self.modules {
            let is_same = |&there: &ModuleId| known.module(there).file == module.file && known.module(there).is_inline() == module.is_inline();
            let parent = module.parent.is_some().then(|| numbers[module.parent.0 as usize]);
            let there = match parent {
                None => Some(ModuleId::ROOT),
                Some(parent) => (parent.0 < known.modules.len() as u32).then(|| known.find_child(parent, self.name(module.id))).flatten().filter(is_same),
            };
            numbers.push(there.unwrap_or(ModuleId(next)));
            next += u32::from(there.is_none());
        }
        let number = |module: ModuleId| if module.is_some() { numbers[module.0 as usize] } else { module };
        let mut modules: Vec<ModuleData> = (0..next).map(|id| ModuleData { id: ModuleId(id), ..NONE }).collect();
        for module in &self.modules {
            let id = number(module.id);
            modules[id.0 as usize] = ModuleData { id, parent: number(module.parent), ..*module };
        }
        self.modules = modules;
        self.children.iter_mut().for_each(|edge| edge.child = number(edge.child));
        self.file_to_modules.iter_mut().for_each(|(_, module)| *module = number(*module));
        for told in &mut self.diagnostics {
            match told {
                ModDiag::UnresolvedModFile { parent, .. }
                | ModDiag::AmbiguousModFile { parent, .. }
                | ModDiag::CyclicModFile { parent, .. }
                | ModDiag::DuplicateModDecl { parent, .. } => *parent = number(*parent),
                ModDiag::DisabledCrateRoot { .. } => {}
            }
        }
        self
    }
}
