/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a session of unsaved buffers compiles its units against (issue #136). rustc takes no library that was compiled against another
//! build of a crate than the one beside it. Two kinds of library are so: one between two units that hold a buffer, and one that a save of
//! a function's body left as it was (see [`super::cutoff`]). The session compiles both kinds for itself.

use super::cutoff::{upstream_of, UnitEntry};
use super::graph::build_workspace_dependency_graphs;
use super::libraries::{file_stem, is_lib, is_proc_macro};
use super::states::States;
use super::units;
use super::views::Records;
use crate::indexer::extra_libraries;
use crate::indexer::session::canonical;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The libraries for the units of a session.
#[derive(Default)]
pub(crate) struct Libraries {
    /// The ones to compile, each by the name of its record, dependencies first.
    pub compile: Vec<(String, UnitEntry)>,
    /// The files (see [`file_stem`]) of those whose last metadata a run without the builder wrote.
    pub here: HashSet<String>,
    /// The files of the libraries that change for the session, of all that a unit uses: by the name of its record, and for a library by its
    /// file too.
    pub changed: HashMap<String, HashSet<String>>,
    /// The files of all libraries of the workspace that a unit is compiled against, directly or not, by the same names. What a macro
    /// crate uses is not among them.
    pub uses: HashMap<String, HashSet<String>>,
    /// The files of the libraries that did not compile, each with the name of its package.
    pub broken: HashMap<String, String>,
}

/// Those for the units of the index in `variant_out_dir` that hold a buffer, `held` by the names of their records, and for units without
/// a record that use the libraries with the files `named`. `edited` are the files of the buffers. `None` when the records cannot be read.
pub(crate) fn libraries(variant_out_dir: &Path, work_dir: &Path, held: &HashSet<String>, named: &HashSet<String>, edited: &HashSet<PathBuf>) -> Option<Libraries> {
    let (_, crates, _) = units::read_all(variant_out_dir, work_dir)?;
    let (dependencies_of, _) = build_workspace_dependency_graphs(&crates);
    let units: HashMap<String, UnitEntry> = crates.into_iter().map(|(unit, name, args, env, hashes, record)| (unit, (name, args, env, hashes, record))).collect();
    let upstream = upstream_of(&units, &dependencies_of);
    let direct_dir = work_dir.join("target/ridx-direct");
    let states = States::read(&units, upstream.clone(), &Records::new(&direct_dir), &direct_dir.join("deps"));
    let file = |unit: &String| units.get(unit).filter(|(_, args, ..)| is_lib(args)).map(|(name, args, ..)| file_stem(name, args));
    // A library beside the index, for targets behind features, can be of the crate of a buffer: only what uses it says something.
    let is_edited = |unit: &String| {
        let (.., hashes, record) = &units[unit];
        extra_libraries::is_one(record) && hashes.keys().any(|file| edited.contains(&canonical(&work_dir.join(file))))
    };

    let package = |unit: &String| units[unit].2.get("CARGO_PKG_NAME").cloned().unwrap_or_else(|| units[unit].0.clone());
    let broken = units.keys().filter(|unit| states.is_broken(unit)).filter_map(|unit| Some((file(unit)?, package(unit)))).collect();
    let mut found = Libraries { here: states.libraries_here(), broken, ..Libraries::default() };
    // The files of the libraries that are other ones for the session, by their units.
    let mut others: HashMap<&String, String> = HashMap::new();
    let mut seen: HashSet<&String> = HashSet::new();
    let roots = units.keys().filter(|unit| held.contains(*unit) || file(unit).is_some_and(|file| named.contains(&file)));
    // Each library after those it uses.
    for unit in roots.flat_map(|root| upstream[root].iter().chain([root])).filter(|unit| seen.insert(unit)) {
        let changed: HashSet<String> = upstream[unit].iter().filter_map(|dep| others.get(dep).cloned()).collect();
        let mut uses: HashSet<String> = HashSet::new();
        for dep in dependencies_of.get(unit).into_iter().flatten().filter(|dep| units.contains_key(*dep)) {
            uses.extend(file(dep));
            uses.extend(found.uses.get(dep).filter(|_| !is_proc_macro(&units[dep].1)).into_iter().flatten().cloned());
        }
        let file = file(unit);
        // The units that use a macro crate load the code of the macros, and nothing of what that was compiled against.
        let is_macro = is_proc_macro(&units[unit].1);
        let is_behind = || !states.is_broken(unit) && (states.needs_compile(unit) || !changed.is_empty());
        let is_compiled = !held.contains(unit) && !is_macro && file.is_some() && (is_edited(unit) || is_behind());
        if is_compiled {
            found.compile.push((unit.clone(), units[unit].clone()));
        }
        if let Some(file) = file {
            // One with errors cannot be compiled: what uses it has it against the crates as they were saved.
            if !is_macro && (is_compiled || held.contains(unit) || !changed.is_empty()) {
                others.insert(unit, file.clone());
            }
            found.changed.insert(file.clone(), changed.clone());
            found.uses.insert(file, if is_macro { HashSet::new() } else { uses.clone() });
        }
        found.changed.insert(unit.clone(), changed);
        found.uses.insert(unit.clone(), uses);
    }
    Some(found)
}
