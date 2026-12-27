/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The numbers of items that were read again. Those that are the same as before get the numbers that they had: then the names of the modules stand for the
//! same in both maps, and only what differs has to be worked out and kept.

use std::collections::HashMap;

use super::db::{ItemKind, ModuleId};
use super::def_collect::{CollectedCrate, LocalItemData};
use super::macros_in_order::Declared;
use super::per_ns::LocalItemId;
use super::shared::Strings;

/// The items of one name in one module. The variants go with their enum.
type Named<'a> = HashMap<(ModuleId, &'a str), Vec<&'a LocalItemData>>;

fn by_name<'a>(items: &'a [LocalItemData], strings: &'a Strings, is_asked: impl Fn(ModuleId) -> bool) -> Named<'a> {
    let mut named: Named<'a> = HashMap::new();
    for item in items.iter().filter(|item| item.module.is_some() && !item.parent_enum.is_some() && is_asked(item.module)) {
        named.entry((item.module, &strings[item.name_start as usize..item.name_end as usize])).or_default().push(item);
    }
    named
}

impl CollectedCrate {
    /// Gives the items that were read behind those of `known` the numbers of the same ones there. The others come behind all of `known`. `is_read`: the
    /// modules that were read again, whose items of `known` are not in use.
    pub(super) fn keep_numbers(&mut self, known: &Self, is_read: impl Fn(ModuleId) -> bool) {
        let first = known.items.len();
        let mut numbers = vec![LocalItemId::NONE; self.items.len() - first];
        let there = by_name(&known.items, &known.strings, is_read);
        for (name, items) in by_name(&self.items[first..], &self.strings, |_| true) {
            // Of two with one name the first one goes: all are the same, or none is.
            let same = there.get(&name).filter(|same| same.len() == items.len() && items.iter().zip(*same).all(|(item, was)| self.is_same(item, (known, was))));
            for (item, was) in items.iter().zip(same.into_iter().flatten()) {
                numbers[item.id.0 as usize - first] = was.id;
                for variant in 0..u32::from(item.var_len) {
                    numbers[(item.var_start + variant) as usize - first] = LocalItemId(was.var_start + variant);
                }
            }
        }
        if numbers.iter().all(|number| !number.is_some()) {
            return;
        }
        for (next, number) in (first as u32..).zip(numbers.iter_mut().filter(|number| !number.is_some())) {
            *number = LocalItemId(next);
        }
        self.take_numbers(known, &numbers);
    }

    /// `numbers`: those of the items behind `known`.
    fn take_numbers(&mut self, known: &Self, numbers: &[LocalItemId]) {
        let first = known.items.len();
        let number = |id: LocalItemId| if id.is_some() { (id.0 as usize).checked_sub(first).map_or(id, |at| numbers[at]) } else { id };
        let (read, strings) = (self.items.split_off(first), std::mem::replace(&mut self.strings, known.strings.clone()));
        for item in read {
            let id = number(item.id);
            if (id.0 as usize) < first {
                self.items[id.0 as usize] = known.items[id.0 as usize];
                continue;
            }
            let (name_start, name_end) = self.strings.add(&strings[item.name_start as usize..item.name_end as usize]);
            let var_start = if item.var_len > 0 { number(LocalItemId(item.var_start)).0 } else { 0 };
            self.items.push(LocalItemData { id, parent_enum: number(item.parent_enum), name_start, name_end, var_start, ..item });
        }
        for (id, start, end) in self.macro_bodies.iter_mut().filter(|(id, ..)| id.0 as usize >= first) {
            *id = number(*id);
            (*start, *end) = known.body_of(*id).unwrap_or_else(|| self.strings.add(&strings[*start as usize..*end as usize]));
        }
        self.macro_bodies.sort_unstable_by_key(|(id, ..)| *id);
        for (_, declared) in &mut self.declared {
            if let Declared::Macro(id) = declared {
                *id = number(*id);
            }
        }
        let impls = &mut self.local_impls;
        impls.assoc_items.iter_mut().for_each(|item| item.owner_trait = number(item.owner_trait));
        impls.trait_assocs.iter_mut().for_each(|(id, ..)| *id = number(*id));
        impls.raw_trait_supers.iter_mut().for_each(|of| of.trait_item = number(of.trait_item));
        impls.type_aliases.iter_mut().for_each(|alias| alias.item_id = number(alias.item_id));
    }

    /// Whether `item`, one that was read again, is what `was` is in `known`.
    fn is_same(&self, item: &LocalItemData, (known, was): (&Self, &LocalItemData)) -> bool {
        let is_one = |item: &LocalItemData, was: &LocalItemData| {
            let own = |of: &LocalItemData| (of.file, of.kind, of.vis, of.vis_mod, of.has_value_ctor, of.macro_export, of.var_len, of.span_start, of.span_end);
            // One that the index does not have has a number of its own in `known`.
            own(item) == own(was) && (item.index_def == was.index_def || !item.index_def.is_some() && was.index_def.is_overlay())
        };
        let variants = |of: &Self, item: &LocalItemData| {
            let variants = &of.items[item.var_start as usize..item.var_start as usize + usize::from(item.var_len)];
            variants.iter().map(|variant| (*variant, of.strings[variant.name_start as usize..variant.name_end as usize].to_string())).collect::<Vec<_>>()
        };
        let same_variants = || variants(self, item).iter().zip(&variants(known, was)).all(|((one, name), (other, known))| name == known && is_one(one, other));
        let body = |of: &Self, id: LocalItemId| of.body_of(id).map(|(start, end)| of.strings[start as usize..end as usize].to_string());
        is_one(item, was) && (item.var_len == 0 || same_variants()) && (item.kind != ItemKind::Macro || body(self, item.id) == body(known, was.id))
    }

    /// Where the strings have the body of the macro `id`.
    pub(super) fn body_of(&self, id: LocalItemId) -> Option<(u32, u32)> {
        let at = self.macro_bodies.binary_search_by_key(&id, |(known, ..)| *known).ok()?;
        Some((self.macro_bodies[at].1, self.macro_bodies[at].2))
    }
}
