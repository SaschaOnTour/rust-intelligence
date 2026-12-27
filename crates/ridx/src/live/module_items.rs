/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items of a text, and the names in it that may stand for something else than in another one.

use std::collections::HashSet;
use std::rc::Rc;

use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree};

use super::places::Tokens;
use super::v5_ty_tables::fnv1a_str;

/// An item of a module.
pub(super) struct Item<'t, 's> {
    pub tree: &'t SyntaxTree<'s>,
    pub node: NodeId,
    /// The modules around it from the root on: each a hash of the headers up to it, with their attributes.
    pub modules: Rc<[u64]>,
    pub tokens: Tokens<'t, 's>,
    pub key: u64,
}

impl<'t, 's> Item<'t, 's> {
    pub fn collect(tree: &'t SyntaxTree<'s>, container: NodeId, modules: &[u64], all: &mut Vec<Self>) {
        let around: Rc<[u64]> = modules.into();
        for node in tree.children(container).filter(|&node| tree.kind(node).is_item() || tree.kind(node) == K::MacroCall) {
            let tokens = Tokens::of_node(tree, node);
            match tree.child(node, K::ItemList).filter(|_| tree.kind(node) == K::Module) {
                Some(list) => {
                    let header = &tree.tokens[tree.node(node).first as usize..tree.node(list).first as usize];
                    let header = header.iter().filter(|token| !token.is_trivia()).map(|token| token.text(tree.src));
                    let own = header.fold(modules[modules.len() - 1], |hash, text| hash.wrapping_mul(31).rotate_left(7) ^ fnv1a_str(text));
                    Self::collect(tree, list, &[modules, &[own]].concat(), all);
                }
                None => all.push(Self { tree, node, modules: Rc::clone(&around), key: tokens.key(), tokens }),
            }
        }
    }

    pub fn module(&self) -> u64 {
        self.modules[self.modules.len() - 1]
    }

    pub fn start(&self) -> u32 {
        self.tree.range(self.node).start as u32
    }

    pub fn part(&self, kind: K) -> Option<&'s str> {
        self.tree.child(self.node, kind).map(|part| &self.tree.src[self.tree.range(part)])
    }

    fn name(&self) -> Option<&'s str> {
        self.part(K::Name).map(norm_ident)
    }

    /// Whether `other` has the same name, or the same header when it is an `impl`.
    pub fn is_called_as(&self, other: &Item<'_, '_>) -> bool {
        self.name().or_else(|| self.header()).is_some_and(|name| other.name().or_else(|| other.header()) == Some(name))
    }

    fn header(&self) -> Option<&'s str> {
        let tree = self.tree;
        let list = tree.child(self.node, K::ItemList).filter(|_| tree.kind(self.node) == K::Impl)?;
        let first = tree.children(self.node).find(|&part| tree.kind(part) != K::Attr)?;
        tree.src.get(tree.range(first).start..tree.range(list).start).map(str::trim)
    }
}

/// The names that may stand for something else than they did.
pub(super) struct Changed<'s> {
    /// Those that one of the texts declares and the other does not, and those of edited imports that other modules see.
    names: HashSet<&'s str>,
    /// What the other edited imports bring into their modules. `*` stands for all names.
    imported: HashSet<(u64, &'s str)>,
}

impl<'s> Changed<'s> {
    /// `None` when that can be any name anywhere.
    pub fn between((here, new): (&[Item<'_, 's>], &[&Item<'_, 's>]), (there, gone): (&[Item<'_, 's>], &[&Item<'_, 's>])) -> Option<Self> {
        let declared = |items: &[Item<'_, 's>]| items.iter().filter_map(|item| Some((item.module(), item.name()?))).collect::<HashSet<(u64, &'s str)>>();
        let mut names: HashSet<&str> = declared(here).symmetric_difference(&declared(there)).map(|&(_, name)| name).collect();
        let is_call = |item: &&&Item<'_, 's>| item.tree.kind(item.node) == K::MacroCall;
        let in_calls = |items: &[&Item<'_, 's>]| items.iter().filter(is_call).flat_map(|item| item.tokens.names()).collect::<HashSet<&'s str>>();
        names.extend(in_calls(new).symmetric_difference(&in_calls(gone)));
        // Another branch of one with conditions can give the same names to other items.
        let has_conditions = |item: &&&Item<'_, 's>| is_call(item) && item.tree.text(item.node).contains("cfg");
        names.extend(new.iter().chain(gone).filter(has_conditions).flat_map(|item| item.tokens.names()));
        let mut changed = Self { names, imported: HashSet::new() };
        for item in new.iter().chain(gone) {
            changed.add(item)?;
        }
        // An import or an alias of such a name stands for something else, too.
        let links = |item: &&Item<'_, 's>| matches!(item.tree.kind(item.node), K::Use | K::TypeAlias);
        loop {
            let known = changed.names.len() + changed.imported.len();
            for item in here.iter().filter(links) {
                if changed.concerns(item) {
                    changed.add(item)?;
                }
            }
            if changed.names.len() + changed.imported.len() == known {
                return Some(changed);
            }
        }
    }

    fn add(&mut self, item: &Item<'_, 's>) -> Option<()> {
        match item.tree.kind(item.node) {
            K::Use | K::ExternCrate => {
                let has_all = item.tree.text(item.node).contains('*');
                if item.part(K::Visibility).is_none() {
                    self.imported.extend(item.tokens.names().chain(has_all.then_some("*")).map(|name| (item.module(), name)));
                } else if has_all {
                    return None;
                } else {
                    self.names.extend(item.tokens.names());
                }
            }
            // The types of the index have what an alias stood for.
            K::MacroRules | K::TypeAlias => self.names.extend(item.name()),
            _ => {}
        }
        Some(())
    }

    pub fn concerns(&self, item: &Item<'_, '_>) -> bool {
        let is_imported = |name: &str| !self.imported.is_empty() && item.modules.iter().any(|&module| self.imported.contains(&(module, name)));
        is_imported("*") || item.tokens.names().any(|name| self.names.contains(name) || is_imported(name))
    }
}
