/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The units of a session that use a library which does not compile. They are compiled against the library as it was when it did, and
//! what the compiler says of their text then is no answer: a test that calls a function with the argument it has now got an error.

use super::direct::for_session::Libraries;
use super::session_units::Unit;
use ridx_format::NotIndexed;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The units that a session has compiled for its buffers.
#[derive(Default)]
pub(super) struct Compiled<'a> {
    /// The packages of the libraries that have errors, by their files.
    failed: HashMap<String, String>,
    /// Each with its files of the buffers and its place in the report.
    units: Vec<(&'a Unit, HashSet<PathBuf>, Option<usize>)>,
}

impl<'a> Compiled<'a> {
    /// Notes a library with the file `stem` that gave no metadata.
    pub(super) fn failed(&mut self, unit: &Unit, stem: &str) {
        self.failed.insert(stem.to_string(), unit.package());
    }

    pub(super) fn add(&mut self, unit: &'a Unit, files: HashSet<PathBuf>, told: Option<usize>) {
        self.units.push((unit, files, told));
    }

    /// The packages of the libraries with errors that `unit` uses. `fresh`: the files of those that the session has compiled.
    fn needs(&self, unit: &Unit, libraries: &Libraries, fresh: &HashSet<String>) -> Vec<String> {
        let (record, edges) = (unit.record(), unit.extern_edges());
        let bound = || edges.iter().map(|(_, file, _)| file);
        let used = std::iter::once(&record).chain(bound()).filter_map(|of| libraries.uses.get(of)).flatten().chain(bound());
        let package = |file: &String| self.failed.get(file).or_else(|| libraries.broken.get(file)).filter(|_| !fresh.contains(file)).cloned();
        let mut needs: Vec<String> = used.filter_map(package).collect();
        needs.sort();
        needs.dedup();
        needs
    }

    /// The files that only units with such a library have, with what is told of them, and the places of these units in the report.
    /// `variant`: the folder of the index of the workspace `root`.
    pub(super) fn stale(self, libraries: &Libraries, fresh: &HashSet<String>, variant: &Path, root: &Path) -> (HashMap<PathBuf, NotIndexed>, HashSet<usize>) {
        let needs: Vec<Vec<String>> = self.units.iter().map(|(unit, ..)| self.needs(unit, libraries, fresh)).collect();
        let (stale, sure): (Vec<_>, Vec<_>) = self.units.into_iter().zip(needs).partition(|(_, needs)| !needs.is_empty());
        if stale.is_empty() {
            return Default::default();
        }
        let kinds: HashMap<PathBuf, String> = std::fs::read(variant.join("target_kinds.json")).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default();
        let places = stale.iter().filter_map(|((_, _, told), _)| *told).collect();
        let sure: HashSet<PathBuf> = sure.into_iter().flat_map(|((_, files, _), _)| files).collect();
        let mut told: Vec<_> =
            stale.into_iter().map(|((unit, files, _), needs)| (files, unit.waiting_for(needs, unit.crate_root(root).and_then(|file| kinds.get(&file))))).collect();
        // Of a program and its unit tests the program is named: the last one stays.
        told.sort_by_key(|(_, of)| !of.tests);
        let files = told.into_iter().flat_map(|(files, of)| files.into_iter().map(move |file| (file, of.clone())));
        (files.filter(|(file, _)| !sure.contains(file)).collect(), places)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record of a macro crate has the libraries of the macro, and its file has none for those that use it.
    #[test]
    fn the_libraries_of_a_macro_are_not_those_of_what_calls_it() {
        let strings = |all: &[&str]| all.iter().map(|one| one.to_string()).collect::<Vec<_>>();
        let set = |all: &[&str]| strings(all).into_iter().collect::<HashSet<_>>();
        let uses = [("made-1f", set(&["libbase-2a"])), ("libmade-1f", set(&[])), ("app-3b", set(&["libmade-1f"]))];
        let libraries =
            Libraries { uses: uses.map(|(of, all)| (of.to_string(), all)).into(), broken: [("libbase-2a".to_string(), "base".to_string())].into(), ..Libraries::default() };
        for file in ["made-1f.dll", "libmade-1f.so", "libmade-1f.dylib"] {
            let of = |record: &str, args: &[&str]| {
                let unit = Unit::library((record.to_string(), strings(args), HashMap::new(), HashMap::new(), PathBuf::from(format!("{record}.json"))));
                Compiled::default().needs(&unit, &libraries, &HashSet::new())
            };
            let bound = format!("made=deps/{file}");
            assert!(of("app-3b", &["--extern", &bound]).is_empty(), "{file}");
            assert!(of("new_test-4c", &["--extern", &bound]).is_empty(), "{file}");
            assert_eq!(of("made-1f", &["--extern", "base=deps/libbase-2a.rmeta"]), ["base"]);
        }
    }
}
