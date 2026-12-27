/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whose flags count for a file. A package is compiled as several units, and an example or a test can have features that the library lacks.

use super::conditions::Flag;
use ridx_format::{WorkspaceIndex, NO_CFG_VALUE};
use std::collections::hash_map::DefaultHasher;
use std::collections::BTreeSet;
use std::hash::{Hash, Hasher};

/// The units that compile `file`, or that would where the index does not have it: those of the library of its package.
pub(super) fn units_for(ws: &WorkspaceIndex, file: &str) -> Vec<usize> {
    let compiled = ws.units_with_source(file);
    if !compiled.is_empty() {
        return compiled;
    }
    let units = ws.reader_indices_for_file(file);
    let of_library: Vec<usize> = units.iter().copied().filter(|&unit| ws.target_kind_at(unit).is_some_and(|kind| kind.is_lib())).collect();
    if of_library.is_empty() {
        units
    } else {
        of_library
    }
}

/// Whether one of the [units](units_for) of `file` is compiled with a flag.
pub(super) fn flags_of<'w>(ws: &'w WorkspaceIndex, file: &str) -> impl Fn(&Flag) -> bool + 'w {
    flags_of_units(ws, units_for(ws, file))
}

pub(super) fn flags_of_units(ws: &WorkspaceIndex, units: Vec<usize>) -> impl Fn(&Flag) -> bool + '_ {
    let lacks_tests = lacks_tests(ws, &units);
    move |(name, value)| {
        let has = |unit: &usize| {
            let reader = &ws.readers()[*unit];
            value.as_ref().map_or_else(|| reader.has_cfg_flag(name), |value| reader.has_cfg_key_value(name, value))
        };
        units.iter().any(has) || lacks_tests && name == "test"
    }
}

/// Whether the index lacks the tests of one of `units`.
fn lacks_tests(ws: &WorkspaceIndex, units: &[usize]) -> bool {
    let is_of_file = |target: &str| units.iter().any(|unit| ws.readers()[*unit].crate_name() == target.replace('-', "_"));
    ws.not_indexed().is_some_and(|missing| missing.iter().any(|of| of.tests && is_of_file(&of.target)))
}

/// The same number for units with the same flags.
pub(super) fn number_of_flags(ws: &WorkspaceIndex, units: &[usize]) -> u64 {
    let mut flags: BTreeSet<(&str, Option<&str>)> = BTreeSet::new();
    for reader in units.iter().map(|unit| &ws.readers()[*unit]) {
        let value = |offset: u32| (offset != NO_CFG_VALUE).then(|| reader.get_str(offset));
        flags.extend(reader.cfgs().iter().map(|flag| (reader.get_str(u32::from_le(flag.key_offset)), value(u32::from_le(flag.value_offset)))));
    }
    flags.extend(lacks_tests(ws, units).then_some(("test", None)));
    number_of(&flags)
}

/// Another number when a package of the workspace is compiled with other flags than before. A build script can set them without a change of the variant.
pub(super) fn number_of_all_flags(ws: &WorkspaceIndex) -> u64 {
    let units = (0..ws.readers().len()).filter(|&unit| !ws.is_reader_dependency(unit));
    number_of(&units.map(|unit| (ws.source_root_at(unit), number_of_flags(ws, &[unit]))).collect::<BTreeSet<_>>())
}

fn number_of(what: &impl Hash) -> u64 {
    let mut number = DefaultHasher::new();
    what.hash(&mut number);
    number.finish()
}
