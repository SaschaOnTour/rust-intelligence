/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What Cargo turns on with a feature of a package: `image = ["clipboard"]` in the `[features]` of its `Cargo.toml`. Code behind `image` can use what is
//! behind `clipboard`, and a build without `clipboard` has no `image` either.

use super::conditions::Condition;
use super::setting::{IsSet, Setting};
use crate::lsp::editing::manifest_strings::strings;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// How many ways to have conditions hold count when there are several.
const NEAREST: usize = 3;

/// The features of a package.
#[derive(Default)]
pub(super) struct Features {
    /// Those that each turns on, and those that turn on each.
    with: BTreeMap<String, Vec<String>>,
    by: BTreeMap<String, Vec<String>>,
    /// What was found with them.
    found: FoundBuilds,
}

impl Features {
    /// Those of the package in the folder `package`.
    pub fn of(package: &Path) -> Self {
        Self::read(&std::fs::read_to_string(package.join("Cargo.toml")).unwrap_or_default())
    }

    fn read(text: &str) -> Self {
        let (values, mut all) = (strings(text), Self::default());
        // `dependencies.serde.optional`, or the same behind `target.'cfg(unix)'`.
        let is_optional = |name: &str| values.iter().any(|(key, value)| value == "true" && key.ends_with(&format!("dependencies.{name}.optional")));
        // `dep:serde` somewhere takes the feature away that an optional `serde` is, unless `serde = […]` is one of its own.
        let is_named = |name: &str| values.iter().any(|(key, value)| key.starts_with("features.") && value.strip_prefix("dep:") == Some(name));
        let is_feature = |name: &str| is_optional(name) && (!is_named(name) || values.iter().any(|(key, _)| key.strip_prefix("features.") == Some(name)));
        for (key, turned_on) in &values {
            let Some(name) = key.strip_prefix("features.") else { continue };
            // `dep:serde` and `serde?/std` turn on no feature of this package. `serde/std` does when `serde` is optional.
            let turned_on = match turned_on.split_once('/') {
                Some((dependency, _)) if dependency.ends_with('?') || !is_feature(dependency) => continue,
                Some((dependency, _)) => dependency,
                None if turned_on.starts_with("dep:") => continue,
                None => turned_on,
            };
            all.with.entry(name.to_string()).or_default().push(turned_on.to_string());
            all.by.entry(turned_on.to_string()).or_default().push(name.to_string());
        }
        all
    }

    /// `there` with the features that Cargo turns on with those that are on, and without those that turn on one that is off. `None` when one would be both.
    fn complete(&self, mut there: Setting, is_set: IsSet<'_>) -> Option<Setting> {
        for (is_on, others) in [(true, &self.with), (false, &self.by)] {
            let mut next: Vec<String> = there.features(is_on).map(str::to_string).collect();
            while let Some(feature) = next.pop() {
                for other in others.get(&feature).into_iter().flatten() {
                    match there.feature(other) {
                        Some(known) if known != is_on => return None,
                        None if is_set(&feature_flag(other)) != is_on => {
                            there.set_feature(other, is_on);
                            next.push(other.clone());
                        }
                        _ => {}
                    }
                }
            }
        }
        Some(there)
    }
}

fn feature_flag(name: &str) -> (String, Option<String>) {
    ("feature".to_string(), Some(name.to_string()))
}

/// The configurations that were found for conditions, beside flags with a number: the nearest ones, and the one with all features.
#[derive(Default)]
struct FoundBuilds {
    nearest: RefCell<OfConditions<Vec<Setting>>>,
    most: RefCell<OfConditions<Option<Setting>>>,
}

/// What there is for conditions, beside flags with a number.
type OfConditions<T> = HashMap<(u64, BTreeSet<Condition>), T>;

/// The configurations that a package can be built in, beside the one that is compiled.
pub(super) struct Builds<'a> {
    pub features: &'a Features,
    /// The features that its code asks for.
    pub named: &'a BTreeSet<String>,
    /// The conditions around each `compile_error!`.
    pub refused: &'a [BTreeSet<Condition>],
    /// What is compiled, and the number of its flags.
    pub is_set: IsSet<'a>,
    pub flags: u64,
}

impl Builds<'_> {
    fn is_refused(&self, there: &Setting) -> bool {
        // Some are in macros, or are not read rightly: what is compiled is not refused.
        let holds = |there: &Setting, conditions: &BTreeSet<Condition>| conditions.iter().all(|one| there.holds(one, self.is_set));
        self.refused.iter().any(|conditions| holds(there, conditions) && !holds(&Setting::default(), conditions))
    }

    /// The ways to change `from` so that `conditions` hold, the nearest one first.
    fn ways(&self, from: &Setting, conditions: &BTreeSet<Condition>) -> Vec<Setting> {
        let ways = from.ways_to(conditions, self.is_set).into_iter().filter_map(|way| self.features.complete(way, self.is_set));
        let mut ways: Vec<Setting> = ways.filter(|there| conditions.iter().all(|one| there.holds(one, self.is_set))).collect();
        ways.sort_by_key(|there| (self.is_refused(there), there.distance()));
        ways
    }

    /// The ones where `conditions` hold that are the nearest to what is compiled, one or a few of them.
    pub fn nearest(&self, conditions: &BTreeSet<Condition>) -> Vec<Setting> {
        let key = (self.flags, conditions.clone());
        if let Some(known) = self.features.found.nearest.borrow().get(&key) {
            return known.clone();
        }
        let found: Vec<Setting> = self.ways(&Setting::default(), conditions).into_iter().take(NEAREST).collect();
        self.features.found.nearest.borrow_mut().insert(key, found.clone());
        found
    }

    /// The first of these.
    pub fn least(&self, conditions: &BTreeSet<Condition>) -> Option<Setting> {
        self.nearest(conditions).into_iter().next()
    }

    /// The same for code that no build has: where its conditions hold, whatever Cargo turns on with a feature.
    pub fn alone(&self, conditions: &BTreeSet<Condition>) -> Option<Setting> {
        let ways = Setting::default().ways_to(conditions, self.is_set).into_iter();
        ways.filter(|there| conditions.iter().all(|one| there.holds(one, self.is_set))).min_by_key(Setting::distance)
    }

    /// The nearest one with all features that go with it. Code behind one of them can use what is behind the others.
    pub fn most(&self, conditions: &BTreeSet<Condition>) -> Option<Setting> {
        let key = (self.flags, conditions.clone());
        if let Some(known) = self.features.found.most.borrow().get(&key) {
            return known.clone();
        }
        let found = self.least(conditions).map(|least| {
            let all: BTreeSet<&str> = self.features.with.keys().chain(self.features.by.keys()).chain(self.named).map(String::as_str).collect();
            let others: Vec<&str> = all.into_iter().filter(|feature| least.feature(feature).is_none() && !(self.is_set)(&feature_flag(feature))).collect();
            self.with_all(least, &others, conditions)
        });
        self.features.found.most.borrow_mut().insert(key, found.clone());
        found
    }

    fn with_all(&self, there: Setting, features: &[&str], conditions: &BTreeSet<Condition>) -> Setting {
        let mut all = there.clone();
        features.iter().filter(|feature| there.feature(feature).is_none()).for_each(|feature| all.set_feature(feature, true));
        let is_one = |all: &Setting| conditions.iter().all(|one| all.holds(one, self.is_set)) && !self.is_refused(all);
        if let Some(all) = self.features.complete(all, self.is_set).filter(is_one) {
            return all;
        }
        if features.len() < 2 {
            return there;
        }
        let (some, others) = features.split_at(features.len() / 2);
        self.with_all(self.with_all(there, some, conditions), others, conditions)
    }

    /// The ways to have `conditions` hold in `there` too.
    pub fn also(&self, there: &Setting, conditions: &BTreeSet<Condition>) -> Vec<Setting> {
        self.ways(there, conditions)
    }
}

#[cfg(test)]
mod tests {
    use super::super::conditions::{conditions_in, Flag};
    use super::*;

    fn condition(text: &str) -> Condition {
        conditions_in(&format!("#[cfg({text})]")).pop_first().unwrap()
    }

    fn set(texts: &[&str]) -> BTreeSet<Condition> {
        texts.iter().map(|text| condition(text)).collect()
    }

    /// Linux with the feature `std`, and what that turns on.
    fn is_set(flag: &Flag) -> bool {
        [("unix", None), ("target_os", Some("linux")), ("feature", Some("std")), ("feature", Some("alloc"))].contains(&(&*flag.0, flag.1.as_deref()))
    }

    const MANIFEST: &str = "[package]\nname = \"a\"\n[features]\ndefault = [\"std\"]\nstd = [\"alloc\"]\nalloc = []\nimage = [\n  \"clipboard\", # and not \"dep:other\"\n  \"dep:wgpu\",\n  \"board?/data\",\n  \"png/std\",\n  \
                            \"always/std\",\n]\nclipboard = [\"round\"]\nround = [\"image\"]\n\"c++.17\" = [\"std\"]\nnet = []\nfull = [\"net\", \"tls\"]\ntls = []\npack = [\"dep:zip\", \"zip/std\"]\n[dependencies]\nalways = \"1\"\n\
                            png = { version = \"1\", optional = true }\nzip = { version = \"1\", optional = true }\nwgpu = { version = \"1\", features = [\"image\"] }\n";

    /// Which of `asked` hold in `there`.
    fn told(there: Option<Setting>, asked: &str) -> String {
        let is_on = |there: &Setting, name: &str| {
            ["windows", "loom", "docs"].contains(&name) && there.holds(&condition(name), &is_set) || there.holds(&condition(&format!("feature = \"{name}\"")), &is_set)
        };
        there.map_or_else(|| "none".to_string(), |there| asked.split(' ').filter(|name| is_on(&there, name)).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn features_that_others_turn_on() {
        let features = Features::read(MANIFEST);
        let (named, refused) = (BTreeSet::from(["asked".to_string()]), [set(&["feature = \"tls\"", "feature = \"clipboard\""]), set(&[]), set(&["unix"])]);
        let builds = Builds { features: &features, named: &named, refused: &refused[1..], is_set: &is_set, flags: 0 };
        let all = "windows std alloc image clipboard round wgpu png full net tls asked c++.17 zip";
        for (conditions, least, most) in [
            (vec!["all(windows, feature = \"image\")"], "windows std alloc image clipboard round png", "windows std alloc image clipboard round png full net tls asked c++.17"),
            (vec!["feature = \"net\""], "std alloc net", "std alloc image clipboard round png full net tls asked c++.17"),
            // A build without `alloc` has no `std`, nor what turns that on.
            (vec!["not(feature = \"alloc\")"], "", "image clipboard round png full net tls asked"),
            // One way is nearer with what goes with it.
            (vec!["any(feature = \"full\", feature = \"net\")"], "std alloc net", "std alloc image clipboard round png full net tls asked c++.17"),
            (vec!["any(all(feature = \"tls\", feature = \"net\"), windows)"], "std alloc net tls", "std alloc image clipboard round png full net tls asked c++.17"),
            // The dependency of that name is no feature.
            (vec!["feature = \"pack\""], "std alloc", "std alloc image clipboard round png full net tls asked c++.17"),
            // No build has these.
            (vec!["feature = \"full\"", "not(feature = \"net\")"], "none", "none"),
            (vec!["unix", "windows"], "none", "none"),
            (vec!["feature = \"image\"", "not(feature = \"tls\")"], "std alloc image clipboard round png", "std alloc image clipboard round png net asked c++.17"),
        ] {
            let conditions = set(&conditions);
            assert_eq!([told(builds.least(&conditions), all), told(builds.most(&conditions), all)], [least, most], "{conditions:?}");
        }
        // Two features that cannot be together: the code says so.
        let builds = Builds { refused: &refused, flags: 1, ..builds };
        assert_eq!(told(builds.most(&set(&["feature = \"net\""])), all), "std alloc image clipboard round png net asked c++.17");
        assert_eq!(told(builds.most(&set(&["feature = \"tls\""])), all), "std alloc png full net tls asked c++.17");
    }
}
