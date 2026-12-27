/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What other configurations have in place of an item where its uses name them.

use super::super::alternatives::In;
use super::super::bound_names::{names_around_all, names_imported, names_of, Around, Given, Words};
use super::super::byte_at;
use super::super::conditions::Flag;
use super::super::places::Place;
use super::super::setting::Setting;
use super::super::target::Target;
use super::{Asking, MOST};
use crate::lsp::position_converter::PositionConverter;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

/// The number of the setting that a use was found in, and of the conditions that it is behind. The uses in compiled code have none.
type Found = (usize, Option<usize>);

impl Asking<'_, '_> {
    /// The items that other configurations have in place of the target where `told`, its uses, name them.
    pub fn others(&self, told: &HashSet<In>, conv: &mut PositionConverter) -> BTreeSet<In> {
        if self.others.is_empty() {
            return BTreeSet::new();
        }
        let ws = self.uses.texts.ws;
        let (features, code, flags) = (self.left_out.texts.features(self.package.0), self.left_out.code_of(ws, self.package.0), (self.package.1, self.is_set));
        let builds = code.builds(&features, flags);
        // The settings that the uses in code which is left out were found in, and what they are behind. The other ones are compiled.
        let names = self.names.iter().filter(|name| name.is_target());
        let there: HashMap<(&str, Place), (usize, Option<usize>)> = names.map(|name| ((self.files[name.file].0.as_str(), name.span.0), (name.there, Some(name.set)))).collect();
        let mut by_file: BTreeMap<&str, Vec<(Place, Found)>> = BTreeMap::new();
        told.iter().for_each(|(file, at)| by_file.entry(file).or_default().push((*at, there.get(&(file.as_str(), *at)).copied().unwrap_or_default())));
        let of_target: HashSet<String> = match self.uses.target {
            Target::Indexed(def, ..) => names_of(def.path).collect(),
            Target::New(new) => names_of(&new.place.file.to_string_lossy()).chain([self.uses.name.to_string()]).collect(),
        };
        let skipped = self.is_member().then_some(self.uses.name);
        let mut around: HashMap<&str, (Words, Vec<Arc<Words>>)> = HashMap::new();
        // The uses that can be something else in each setting.
        let mut concerned: Vec<(Setting, HashSet<In>)> = Vec::new();
        for setting in self.others.iter().map(|&there| &self.settings[there]) {
            let mut given: HashMap<Found, Option<(Setting, Given<'_>)>> = HashMap::new();
            for (&file, places) in &by_file {
                let (imports, items) = around.entry(file).or_insert_with(|| {
                    let text = self.uses.texts.text_now(file).unwrap_or_default();
                    let tree = ridx_syntax::parse(&text);
                    (names_imported(&tree), names_around_all(&tree, places.iter().map(|(at, _)| byte_at(&text, *at))))
                });
                for ((at, of), item) in places.iter().zip(items) {
                    let given = given.entry(*of).or_insert_with(|| {
                        // Code that is not there is asked about where its own conditions hold too.
                        let setting = of.1.map_or_else(|| Some(setting.clone()), |set| builds.also(setting, &self.sets[set]).into_iter().next())?;
                        let given = code.bound.between(&self.settings[of.0], &setting, flags);
                        Some((setting, given))
                    });
                    let Some((setting, _)) = given.as_ref().filter(|(_, given)| given.concerns(&Around { file, item, imports, found: &of_target }, skipped)) else { continue };
                    let known = concerned.iter().position(|(known, _)| known == setting).unwrap_or_else(|| {
                        concerned.push((setting.clone(), HashSet::new()));
                        concerned.len() - 1
                    });
                    concerned[known].1.insert((file.to_string(), *at));
                }
            }
        }
        let mut found: BTreeMap<In, BTreeSet<In>> = BTreeMap::new();
        for (setting, places) in concerned.into_iter().take(MOST) {
            let there = self.enter(&setting, self.files.iter().map(|(file, _)| file.as_str()));
            let others = self.uses.others_there((&there, &setting), (self.left_out, &|flag: &Flag| (self.is_set)(flag)), &places, conv);
            others.into_iter().for_each(|(other, used)| _ = found.entry(other).or_default().insert(used));
        }
        if matches!(self.uses.target, Target::Indexed(..)) {
            let is_compiled = |(file, at): &&In| !there.contains_key(&(file.as_str(), *at));
            let misled = self.uses.misled(found.values().flatten().filter(is_compiled).collect(), conv);
            found.retain(|_, uses| !uses.is_subset(&misled));
        }
        found.into_keys().collect()
    }
}
