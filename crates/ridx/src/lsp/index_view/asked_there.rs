/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! In which configurations the names are asked about that a `#[cfg(…)]` leaves out.
//!
//! The first one of a name is the nearest to what is compiled where its conditions hold: names with the same conditions share it, and so do questions. A
//! name that is something else there can be the target with all features on, and one that is not known can need code that other conditions give. For these
//! only code counts that has to do with a [name that the conditions bind](super::bound_names).

mod others;

use super::alternatives::In;
use super::bound_names::{names_around_all, names_imported, names_of, Around, Bound, Given, Words};
use super::byte_at;
use super::conditions::Condition;
use super::given::{also_by, only_by};
use super::givers::{Giver, Givers};
use super::left_out::Configuration;
use super::names_left_out::NamesLeftOut;
use super::places::Span;
use super::setting::{IsSet, Setting};
use super::target::{Item, Target};
use super::twins::type_of;
use super::typed::{name_of, Same, Told, Uses};
use crate::lsp::position_converter::{Moved, PositionConverter};
use ridx_format::{raw_names, DefKind};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// In how many configurations beside the first ones the names of a package are asked about. A crate can have hundreds of features.
const MOST: usize = 40;
/// How many first configurations are too many when a few with more features do.
const MANY: usize = 32;

/// A file with its text, and places of the name in it.
pub(super) type InFile = (String, Arc<Moved>, HashSet<Span>);

/// The names of a package by the conditions that they are behind.
pub(super) type ByConditions = BTreeMap<BTreeSet<Condition>, Vec<InFile>>;

/// Which names are asked about, and the code that they have to do with when only that counts.
type Which<'c> = (&'c dyn Fn(&Name) -> bool, Option<&'c Bound>);

/// A place of the name.
struct Name {
    /// The numbers of its file and of the conditions that it is behind.
    file: usize,
    set: usize,
    span: Span,
    same: Same,
    /// In which of the settings that is so, and the names of what it stands for there.
    there: usize,
    found: HashSet<String>,
    /// The names in the item around it, once it is asked for them.
    around: OnceCell<Arc<Words>>,
}

impl Name {
    fn is_target(&self) -> bool {
        matches!(self.same, Same::Yes | Same::Declared)
    }

    /// `same`: what the name is in one more configuration, the one with the number `there`. The one that has the target counts. `found`: the names of what
    /// it stands for there.
    fn tell(&mut self, same: Same, there: usize, found: HashSet<String>) {
        let rank = |same: Same| match same {
            Same::Unknown => 0,
            Same::Never => 1,
            Same::No => 2,
            Same::Yes | Same::Declared => 3,
        };
        if rank(same) > rank(self.same) || same == self.same && matches!(same, Same::No | Same::Unknown) {
            (self.same, self.there, self.found) = (same, there, found);
        }
    }
}

/// The names in the code of one package.
pub(super) struct Asking<'q, 'a> {
    uses: &'q Uses<'a>,
    left_out: &'q NamesLeftOut,
    /// What gives the item another name, when that is the one asked about.
    givers: Option<&'q Givers<'q>>,
    /// The folder of the package, and the number of the flags that `is_set` tells.
    package: (&'q Path, u64),
    is_set: IsSet<'q>,
    files: Vec<(String, Arc<Moved>)>,
    /// The names in the `use`s of each file, once it is asked for them.
    imports: HashMap<usize, OnceCell<Words>>,
    sets: Vec<BTreeSet<Condition>>,
    names: Vec<Name>,
    /// The settings that the names of each set were asked about in, by their numbers, and those where one was something else.
    asked: Vec<Vec<usize>>,
    others: Vec<usize>,
    settings: Vec<Setting>,
}

impl<'q, 'a> Asking<'q, 'a> {
    /// `names`: by the conditions that they are behind.
    pub fn new((uses, givers): (&'q Uses<'a>, Option<&'q Givers<'q>>), left_out: &'q NamesLeftOut, (package, is_set): ((&'q Path, u64), IsSet<'q>), names: ByConditions) -> Self {
        let asked = vec![Vec::new(); names.len()];
        let mut asking = Self {
            uses,
            left_out,
            givers,
            package,
            is_set,
            files: Vec::new(),
            imports: HashMap::new(),
            sets: Vec::new(),
            names: Vec::new(),
            asked,
            others: Vec::new(),
            settings: vec![Setting::default()],
        };
        let mut numbers: HashMap<String, usize> = HashMap::new();
        for (set, (conditions, files)) in names.into_iter().enumerate() {
            asking.sets.push(conditions);
            for (name, moved, spans) in files {
                let file = *numbers.entry(name.clone()).or_insert_with(|| {
                    asking.files.push((name, moved));
                    asking.imports.insert(asking.files.len() - 1, OnceCell::new());
                    asking.files.len() - 1
                });
                asking.names.extend(spans.into_iter().map(|span| Name { file, set, span, same: Same::Unknown, there: 0, found: HashSet::new(), around: OnceCell::new() }));
            }
        }
        asking
    }

    /// Asks about all of them. `behind`: the conditions of the target. `told`: gets the places that are found, beside those that are known.
    /// `is_rename`: what else a use stands for in another configuration counts too.
    pub fn run(&mut self, behind: &BTreeSet<Condition>, is_rename: bool, told: &mut HashSet<In>, conv: &mut PositionConverter) {
        let ws = self.uses.texts.ws;
        let (features, code) = (self.left_out.texts.features(self.package.0), self.left_out.code_of(ws, self.package.0));
        let builds = code.builds(&features, (self.package.1, self.is_set));
        let with = |set: &BTreeSet<Condition>| set.union(behind).cloned().collect::<BTreeSet<Condition>>();
        let near = |set: &BTreeSet<Condition>| builds.least(&with(set)).or_else(|| builds.least(set)).or_else(|| builds.alone(set)).unwrap_or_default();
        let mut settings: Vec<(usize, Setting)> = self.sets.iter().map(near).enumerate().collect();
        let count = |settings: &[(usize, Setting)]| settings.iter().map(|(_, there)| there).collect::<HashSet<_>>().len();
        if count(&settings) > MANY {
            // One configuration can have what is behind each of hundreds of features.
            let full = |set: &BTreeSet<Condition>| builds.most(&with(set)).or_else(|| builds.most(set)).unwrap_or_default();
            let all: Vec<(usize, Setting)> = self.sets.iter().map(full).enumerate().collect();
            if count(&all) < count(&settings) / 4 {
                settings = all;
            }
        }
        self.ask_each(settings, usize::MAX, (&|_| true, None), told, conv);

        let is_open = |name: &Name| is_rename || matches!(name.same, Same::No | Same::Unknown);
        let mut settings = Vec::new();
        for set in self.sets_of(is_open) {
            let conditions = &self.sets[set];
            settings.extend([Some(near(conditions)), builds.most(&with(conditions))].into_iter().flatten().map(|there| (set, there)));
            if is_rename {
                // Without what the target needs another item can be in its place, and in each way that `any(…)` has.
                settings.extend(builds.nearest(conditions).into_iter().chain(builds.most(conditions)).map(|there| (set, there)));
            }
        }
        self.ask_each(settings, MOST, (&is_open, Some(&code.bound)), told, conv);

        // The conditions of what gives a name that is missing, all of them that can hold together.
        let is_open = |name: &Name| matches!(name.same, Same::No | Same::Unknown);
        let mut settings = Vec::new();
        for set in self.sets_of(is_open) {
            let missing = self.missing(&code.bound, set);
            let mut there = near(&self.sets[set]);
            for conditions in missing {
                let all = |there: &Setting| self.sets[set].iter().all(|one| there.holds(one, self.is_set));
                there = builds.also(&there, conditions).into_iter().find(all).unwrap_or(there);
            }
            settings.push((set, there));
        }
        self.ask_each(settings, MOST, (&is_open, Some(&code.bound)), told, conv);
    }

    /// The numbers of the sets with a name that `is_it` holds for.
    fn sets_of(&self, is_it: impl Fn(&Name) -> bool) -> BTreeSet<usize> {
        self.names.iter().filter(|name| is_it(name)).map(|name| name.set).collect()
    }

    /// The conditions of code that gives a name which code around those of the set `set` has, where that is not known yet. For one that stands for something
    /// else what gives the same name counts.
    fn missing<'b>(&self, bound: &'b Bound, set: usize) -> Vec<&'b BTreeSet<Condition>> {
        let mut found: BTreeSet<&BTreeSet<Condition>> = BTreeSet::new();
        let mut given: HashMap<usize, Given<'b>> = HashMap::new();
        for (number, name) in self.names.iter().enumerate().filter(|(number, name)| name.set == set && !self.is_of_another_type(*number)) {
            let own = match name.same {
                Same::Unknown => None,
                Same::No if !self.is_member() => Some(self.uses.name),
                _ => continue,
            };
            let given = given.entry(name.there).or_insert_with(|| bound.missing(&self.settings[name.there], (self.package.1, self.is_set)));
            found.extend(given.conditions(&self.around(number), own));
        }
        found.into_iter().collect()
    }

    fn is_member(&self) -> bool {
        self.uses.is_kind(&[DefKind::Field, DefKind::AssocFn, DefKind::AssocConst, DefKind::AssocTy, DefKind::Variant, DefKind::VariantCtor])
    }

    /// The number of `setting`.
    fn number(&mut self, setting: Setting) -> usize {
        self.settings.iter().position(|known| *known == setting).unwrap_or_else(|| {
            self.settings.push(setting);
            self.settings.len() - 1
        })
    }

    /// Asks about the names that `is_asked` holds for, those of each set in its settings. No more than `most` settings in all. `bound`: with that only those
    /// that can be something else there than where they were asked about before.
    fn ask_each(&mut self, settings: Vec<(usize, Setting)>, most: usize, (is_asked, bound): Which<'_>, told: &mut HashSet<In>, conv: &mut PositionConverter) {
        let (mut order, mut sets): (Vec<usize>, HashMap<usize, BTreeSet<usize>>) = (Vec::new(), HashMap::new());
        for (set, there) in settings {
            let there = self.number(there);
            if !self.asked[set].contains(&there) {
                sets.entry(there).or_insert_with(|| {
                    order.push(there);
                    BTreeSet::new()
                });
                sets.entry(there).or_default().insert(set);
            }
        }
        let mut count = 0;
        for there in order {
            let of_sets = |name: &Name| sets[&there].contains(&name.set) && is_asked(name);
            let names: Vec<usize> = match bound {
                Some(bound) => self.concerned(bound, there, of_sets),
                None => (0..self.names.len()).filter(|&number| of_sets(&self.names[number])).collect(),
            };
            if !names.is_empty() && count < most {
                self.ask(there, &names, told, conv);
                sets[&there].iter().for_each(|&set| self.asked[set].push(there));
                count += 1;
            }
        }
    }

    /// The numbers of the names that `is_asked` holds for and that can be something else in the setting `there`: code around them, or what they were found to
    /// be, has a name in it that a condition gives there and not where they were asked about, or the other way round.
    fn concerned(&self, bound: &Bound, there: usize, is_asked: impl Fn(&Name) -> bool) -> Vec<usize> {
        let mut given: HashMap<usize, Given<'_>> = HashMap::new();
        // Another method of the name says nothing: a type goes before it.
        let is_member = self.is_member();
        let asked = (0..self.names.len()).filter(|&number| is_asked(&self.names[number]) && !self.is_of_another_type(number));
        asked
            .filter(|&number| {
                let name = &self.names[number];
                let given = given.entry(name.there).or_insert_with(|| bound.between(&self.settings[name.there], &self.settings[there], (self.package.1, self.is_set)));
                given.concerns(&self.around(number), (is_member && name.same == Same::No).then_some(self.uses.name))
            })
            .collect()
    }

    /// Whether a type stands in front of the name that is called otherwise than the one of the target, a member of it: `Sender::new` for `Receiver::new`.
    fn is_of_another_type(&self, number: usize) -> bool {
        let Target::Indexed(target, ..) = self.uses.target else { return false };
        let (name, Some(own)) = (&self.names[number], type_of(target)) else { return false };
        let text = &self.files[name.file].1.now;
        let before = text[..byte_at(text, name.span.0)].trim_end().strip_suffix("::").map(str::trim_end);
        // `Vec::<u8>::new`
        let of = before.and_then(|before| raw_names::token_at(before, before.len())).map(|of| raw_names::of_token(&text[of]));
        of.is_some_and(|of| of.starts_with(char::is_uppercase) && of != "Self" && of != own && !text.contains(&format!(" as {of}")))
    }

    fn around(&self, number: usize) -> Around<'_> {
        let name = &self.names[number];
        let (file, moved) = &self.files[name.file];
        let imports = self.imports[&name.file].get_or_init(|| names_imported(&ridx_syntax::parse(&moved.now)));
        Around { file, item: self.names_around(number), imports, found: &name.found }
    }

    /// The names in the item around the name with the number `number`.
    fn names_around(&self, number: usize) -> &Words {
        let file = self.names[number].file;
        if self.names[number].around.get().is_none() {
            // Those of the other names in the file at once.
            let text = &self.files[file].1.now;
            let of_file: Vec<&Name> = self.names.iter().filter(|name| name.file == file).collect();
            let words = names_around_all(&ridx_syntax::parse(text), of_file.iter().map(|name| byte_at(text, name.span.0)));
            of_file.iter().zip(words).for_each(|(name, words)| _ = name.around.set(words));
        }
        self.names[number].around.get_or_init(Arc::default)
    }

    /// Asks about the names with the numbers `asked` in the setting `there`.
    fn ask(&mut self, there: usize, asked: &[usize], told: &mut HashSet<In>, conv: &mut PositionConverter) {
        let mut by_file: BTreeMap<usize, HashMap<Span, usize>> = BTreeMap::new();
        asked.iter().for_each(|&number| _ = by_file.entry(self.names[number].file).or_default().insert(self.names[number].span, number));
        let setting = self.enter(&self.settings[there], by_file.keys().map(|&file| self.files[file].0.as_str()));
        let mut has_other = false;
        for (file, numbers) in by_file {
            let (file, moved) = &self.files[file];
            let mut stands_for: HashMap<Span, HashSet<String>> = HashMap::new();
            let mut seen = |span: Span, item: &Item<'_>| {
                let names = match item {
                    Ok(def) => names_of(def.path).collect(),
                    // The folders and the file are the modules around it.
                    Err(place) => names_of(&place.file.to_string_lossy()).collect(),
                };
                stands_for.insert(span, names);
            };
            let mut found = self.uses.told_there(&setting, (file, moved), &numbers.keys().copied().collect(), conv, &mut seen);
            if let Some(givers) = self.givers {
                let is_told = |giver: &Giver| told.contains(&(giver.file.clone(), giver.now));
                only_by(givers, (file, &moved.now), &mut found, is_told);
                also_by(givers, (file, &moved.now), &mut found, is_told);
            }
            for (span, same) in found {
                has_other |= same == Same::No;
                let name = &mut self.names[numbers[&span]];
                name.tell(same, there, stands_for.remove(&span).unwrap_or_default());
                if name.is_target() {
                    told.insert((file.clone(), span.0));
                }
            }
        }
        if has_other && !self.others.contains(&there) {
            self.others.push(there);
        }
    }

    /// The configuration `setting`. `asked`: the files that it is asked about.
    fn enter<'f>(&self, setting: &Setting, asked: impl Iterator<Item = &'f str>) -> Configuration<'a> {
        let texts = &self.uses.texts;
        let changed = self.left_out.changed(texts.ws, (self.package.0, self.package.1, setting), self.is_set, texts.now);
        // That of a module which only the call of a macro declares is known to be one where it is asked about.
        let declared = match self.uses.target {
            Target::New(new) => Some(name_of(&new.place.file)),
            Target::Indexed(..) => None,
        };
        let mut asked: Vec<&str> = asked.collect();
        asked.extend(declared.as_deref().filter(|file| !asked.contains(file)));
        Configuration::new(texts, (Some(self.package.0), self.package.1), (setting, changed), asked.into_iter())
    }

    /// The names that are the target, by their files, and those that are not known.
    pub fn answers(&self) -> (Vec<(&str, &Moved, Told)>, Vec<In>) {
        let mut found: Vec<(&str, &Moved, Told)> = self.files.iter().map(|(file, moved)| (file.as_str(), &**moved, Told::new())).collect();
        let mut names: Vec<&Name> = self.names.iter().collect();
        names.sort_unstable_by_key(|name| (name.file, name.span));
        for name in names.iter().filter(|name| name.is_target()) {
            found[name.file].2.push((name.span, name.same));
        }
        found.retain(|(.., told)| !told.is_empty());
        let unknown = names.into_iter().filter(|name| name.same == Same::Unknown);
        (found, unknown.map(|name| (self.files[name.file].0.clone(), name.span.0)).collect())
    }
}
