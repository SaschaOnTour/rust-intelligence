/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What another configuration has in place of the item that a rename is about: `sys::Handle` is that of a module for each platform. Code that
//! both have names it, so it is renamed too.

use super::alternatives::In;
use super::conditions::{conditions_around, Condition, Flag};
use super::givers::place_in;
use super::left_out::Configuration;
use super::names_left_out::NamesLeftOut;
use super::places::Place;
use super::setting::Setting;
use super::target::{Item, Target};
use super::typed::{file_of, is_item, is_member, name_of, Same, Uses};
use super::{byte_at, byte_of_place};
use crate::lsp::position_converter::PositionConverter;
use crate::overlay::macro_args::MacroArgs;
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// In how many files it is looked up what the code there stands for, and at how many members and names in macro calls of each. The other names of a
/// file are looked up at once.
const FILES: usize = 32;
const ALONE: usize = 8;

impl Uses<'_> {
    /// Whether `found` is the target. A member of a type with another name than that of the target is [never](Same::Never) in its place.
    pub fn is_target_or_never(&self, found: Item<'_>, conv: &mut PositionConverter) -> Same {
        let types = match (self.target, &found) {
            (Target::Indexed(target, ..), Ok(found)) => type_of(target).zip(type_of(found)),
            _ => None,
        };
        let is_never = types.is_some_and(|(target, found)| target != found);
        match self.is_target(found, conv) {
            Same::No if is_never => Same::Never,
            same => same,
        }
    }

    /// What the names at `places`, uses of the target, stand for in the configuration `there`, where that is something else, each with the uses that lead to
    /// it. The configuration has the flags of `setting` in place of those that `is_set` tells.
    pub fn others_there(
        &self,
        (there, setting): (&Configuration<'_>, &Setting),
        (left_out, is_set): (&NamesLeftOut, &dyn Fn(&Flag) -> bool),
        places: &HashSet<In>,
        conv: &mut PositionConverter,
    ) -> Vec<(In, In)> {
        let own = match self.target {
            Target::Indexed(def, ..) => file_of(def),
            Target::New(new) => name_of(&new.place.file),
        };
        let mut by_file: BTreeMap<(bool, &str), BTreeSet<Place>> = BTreeMap::new();
        places.iter().for_each(|(file, at)| _ = by_file.entry((*file == own, file)).or_default().insert(*at));
        let holds = |conditions: BTreeSet<Condition>| conditions.iter().all(|one| setting.holds(one, is_set));
        let (mut found, texts) = (Vec::new(), &self.texts);
        for ((_, file), places) in by_file.into_iter().filter(|((_, file), _)| holds(left_out.around(file))).take(FILES) {
            let Some(text) = texts.text_now(file) else { continue };
            let (tree, now) = (ridx_syntax::parse(&text), there.text_of(file).unwrap_or(&text));
            let bytes = places.into_iter().map(|at| byte_at(&text, at)).filter(|&at| holds(conditions_around(&tree, at, left_out.macros())));
            for (use_at, other) in self.named(file, (&text, now), bytes.collect()) {
                let (kind, place) = match &other {
                    Ok(def) => (def.kind, texts.now_of(def, left_out.place_to_ask(texts, def, conv))),
                    Err(place) => {
                        let file = name_of(&place.file);
                        let at = texts.text_now(&file).map(|text| place_in(&text, byte_of_place(&text, place)));
                        (texts.new_at(place.clone()).kind, at.map(|at| (file, at)))
                    }
                };
                let used = (file.to_string(), place_in(&text, use_at));
                let Some((file, at)) = place else { continue };
                // A `use … as` can give it the name. That is renamed then, and not the item.
                let is_named = |text: &str| raw_names::token_at(text, byte_at(text, at)).is_some_and(|name| raw_names::is_token_of(&text[name], self.name));
                // `File { raw }` names a field and a variable.
                if is_item(kind) && texts.text_now(&file).is_some_and(|text| is_named(&text)) && self.is_target(other, conv) == Same::No {
                    found.push(((file, at), used));
                }
            }
        }
        found
    }

    /// What the names at the bytes `at` of `file` stand for. It has the text `text`, and `now` as it is asked about, with all at the same bytes.
    fn named(&self, file: &str, (text, now): (&str, &str), at: Vec<usize>) -> Vec<(usize, Item<'_>)> {
        let macros = MacroArgs::of(text);
        let is_plain = |&at: &usize| !is_member(text, at) && raw_names::token_at(text, at).is_some_and(|name| macros.at(&name).is_none());
        let (plain, mut alone): (Vec<usize>, Vec<usize>) = at.into_iter().partition(is_plain);
        alone.truncate(ALONE);
        let mut found = self.texts.targets(file, None, (&plain, false));
        found.extend(alone.iter().map(|&at| self.texts.target_at(file, now, at)));
        plain.into_iter().chain(alone).zip(found).filter_map(|(at, item)| Some((at, item?))).collect()
    }

    /// Those of `uses`, uses of a target that the index has, where the text as it is compiled leads to another item. Then the text is not enough to tell what
    /// they are, in another configuration too.
    pub fn misled(&self, uses: BTreeSet<&In>, conv: &mut PositionConverter) -> BTreeSet<In> {
        let mut by_file: BTreeMap<&str, Vec<Place>> = BTreeMap::new();
        uses.into_iter().for_each(|(file, at)| by_file.entry(file).or_default().push(*at));
        let mut found = BTreeSet::new();
        for (file, places) in by_file {
            let Some(text) = self.texts.text_now(file) else { continue };
            let named = self.named(file, (&text, &text), places.into_iter().map(|at| byte_at(&text, at)).collect());
            let others = named.into_iter().filter(|(_, item)| self.is_target(item.clone(), conv) == Same::No).map(|(at, _)| (file.to_string(), place_in(&text, at)));
            found.extend(others.collect::<Vec<_>>());
        }
        found
    }
}

/// The name of the type that `def`, a member of one, is in: `Result` of `core::result::Result::<T, E>::unwrap`. None of one in an `impl` of a trait, whose path
/// tells no type.
pub(super) fn type_of<'d>(def: &ResolvedDefinition<'d>) -> Option<&'d str> {
    let is_member = matches!(def.kind, DefKind::Field | DefKind::Variant | DefKind::VariantCtor | DefKind::AssocFn | DefKind::AssocConst | DefKind::AssocTy);
    type_in(def.path).filter(|_| is_member)
}

fn type_in(path: &str) -> Option<&str> {
    let mut of = path.rsplit_once("::")?.0;
    if of.ends_with('>') {
        let mut depth = 0;
        let start = of.char_indices().rev().find(|(_, c)| {
            depth += i32::from(*c == '>') - i32::from(*c == '<');
            depth == 0
        })?;
        of = of[..start.0].trim_end_matches("::");
    }
    let name = of.rsplit("::").next()?;
    name.starts_with(char::is_uppercase).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_type_that_a_member_is_in() {
        for (path, expected) in [
            ("core::result::Result::<T, E>::unwrap", Some("Result")),
            ("a::Handle::raw", Some("Handle")),
            ("a::List<b::Vec<T>>::made", Some("List")),
            ("a::sys::open", None),
            ("<a::Handle as b::Read>::read", None),
            ("open", None),
        ] {
            assert_eq!(type_in(path), expected, "{path}");
        }
    }
}
