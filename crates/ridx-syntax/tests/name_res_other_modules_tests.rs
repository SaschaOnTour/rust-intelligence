/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The map of a crate in another configuration, where it has other modules: what [`CrateSnapshot::with_dirty_files`] makes of the items that
//! are known has to be what the crate has when all of it is read.

use std::collections::BTreeMap;

use ridx_syntax::name_res::{
    CrateDefMap, CrateId, CrateSnapshot, Edition, FileId, GlobalDefId, ItemKind, MemItemDb, MemSourceDb, ModuleId, ModuleTree, OverlaySourceDb, OwnedDef, PerNs, ResolvedBinding,
    VisKind,
};

/// Numbers that look random, and are the same in each run. The second tells whether there are macros.
struct Random(u64, bool);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % end
    }

    fn one<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len())]
    }
}

/// How many files a crate has beside its root, and those that it includes.
const FILES: usize = 9;
const PARTS: usize = 2;

/// Items for a module, with those that are written in it. `deep`: how many modules there are around it in its text.
fn items(random: &mut Random, deep: usize, next: &mut Vec<usize>) -> String {
    let mut text = String::new();
    for _ in 0..random.below(7) + 1 {
        let (n, m) = (random.below(6), random.below(FILES));
        let cfg = random.one(&["", "", "", "#[cfg(on)] ", "#[cfg(off)] ", "#[cfg(not(on))] "]);
        let vis = random.one(&["", "pub ", "pub(crate) ", "pub(super) "]);
        let kind = random.below(20);
        let item = match if random.1 || ![4, 9, 10].contains(&kind) { kind } else { 0 } {
            0 => format!("{vis}struct S{n};"),
            1 => format!("{vis}enum E{n} {{ A, B(u8) }}"),
            2 => format!("{vis}trait T{n} {{ fn go(&self); }}"),
            3 => format!("impl T{n} for S{} {{ fn go(&self) {{}} }}", random.below(6)),
            4 => format!("impl S{n} {{ {vis}fn new{m}() {{}} mk{}! {{ fn made() {{}} }} }}", random.below(3)),
            5 => format!("{vis}use crate::m{m}::*;"),
            6 => format!("{vis}use crate::m{m}::S{n};"),
            7 => format!("use crate::m{m}::T{n} as _;"),
            8 => format!("{vis}use crate::m{m}::{{E{n} as Other{n}, inner::*}};"),
            9 => format!(
                "macro_rules! mk{} {{ ($($i:item)*) => {{ {}$($i)* }} }}",
                random.below(3),
                random.one(&["", "", "pub struct Extra; ", "#[cfg(on)] mod extra { pub struct S0; } "])
            ),
            10 => format!("mk{}! {{ {vis}struct S{n}; mod made {{ pub struct S{m}; }} }}", random.below(3)),
            11 if deep < 2 => {
                let (macros, name) = (random.one(&["", "#[macro_use] "]), random.one(&["inner", "outer", "ext"]));
                // The compiler takes no path that starts with a crate and with a module which a `*` brings.
                let vis = if name == "ext" { "" } else { vis };
                format!("{macros}{vis}mod {name} {{ {} }}", items(random, deep + 1, next))
            }
            // One of the files that are nothing else, or the one of a module.
            12 if random.below(4) == 0 => format!("include!(\"m{m}.rs\");"),
            12 => format!("include!(\"part{}.rs\");", random.below(PARTS)),
            13 => format!("{vis}type A{n} = crate::m{m}::S{n};"),
            // Another crate, which a module can hide.
            14 => format!("{vis}use ext::{};", random.one(&["X", "Show as _", "*", "X as S1"])),
            15 => format!("{vis}use crate::m{m}::ext::X;"),
            16 if deep == 0 => random.one(&["extern crate ext as other;", "extern crate ext;", "use other::X as S2;"]).to_string(),
            // The module of the next file, in one of the ways to declare it.
            _ if deep == 0 && !next.is_empty() => {
                let of = next.remove(0);
                let declared = format!("{vis}mod m{of};");
                match random.below(4) {
                    0 if random.1 => format!("mk{}! {{ {declared} }}", random.below(3)),
                    1 => format!("#[macro_use] {declared}"),
                    _ => declared,
                }
            }
            _ => format!("{vis}fn f{n}() {{}}"),
        };
        text.push_str(&format!("{cfg}{item}\n"));
    }
    text
}

/// The same text where some conditions are turned round.
fn turned(random: &mut Random, text: &str) -> String {
    let mut parts = text.split("#[cfg(");
    let first = parts.next().unwrap_or_default().to_string();
    parts.fold(first, |known, part| {
        let (condition, rest) = part.split_once(")] ").unwrap();
        let condition = if random.below(3) == 0 { random.one(&["on", "off"]) } else { condition };
        format!("{known}#[cfg({condition})] {rest}")
    })
}

fn def(krate: CrateId, index: u32) -> GlobalDefId {
    GlobalDefId::new(krate, index)
}

/// All that a map tells, with names and places for what is numbered.
fn told(tree: &ModuleTree, map: &CrateDefMap) -> BTreeMap<String, Vec<String>> {
    let path = |module: ModuleId| if module.is_some() { tree.crate_path(module).to_string() } else { "-".to_string() };
    let made: BTreeMap<String, String> =
        map.items.iter().filter(|item| item.index_def.is_overlay()).map(|item| (format!("{:?}", item.index_def), format!("{}#{}", item.file.0, item.span_start))).collect();
    let named = |of: GlobalDefId| made.get(&format!("{of:?}")).cloned().unwrap_or_else(|| if of.is_overlay() { "new".to_string() } else { format!("{of:?}") });
    let binding = |b: ResolvedBinding| {
        let item = b.local.is_some().then(|| map.item(b.local)).map(|item| format!("{} {}#{} in {}", map.item_name(b.local), item.file.0, item.span_start, path(item.module)));
        let body = b.local.is_some().then(|| map.local_macro_body(b.local)).flatten();
        // Two imports can give one name, as `pub(super)` and as `pub(crate)`. In a module of the root that is the same.
        let is_public = b.vis == VisKind::Public;
        format!("{:?} {is_public} {} {:?} {:?} {item:?} {body:?} {} {}", b.kind, path(b.vis_mod), b.origin, b.ambiguous, path(b.local_mod), named(b.def))
    };
    let all = |pns: PerNs| [pns.types, pns.values, pns.macros].map(|b| b.map(binding));
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for module in tree.modules.iter().filter(|module| module.parent.is_some() || module.id == ModuleId::ROOT) {
        let scope = map.scope(module.id);
        let mut lines: Vec<String> = scope.entries.iter().filter(|(_, pns)| !pns.is_empty()).map(|(name, pns)| format!("{name}: {:?}", all(*pns))).collect();
        lines.extend(scope.by_place.iter().map(|(name, b)| format!("{name}! {:?}", map.local_macro_body(b.local))));
        lines.extend(scope.unnamed_traits.iter().map(|b| format!("_: {}", binding(*b))));
        lines.push(format!("{:?} {:?} {:?} {}", module.file, module.vis, module.flags, named(scope.index_def)));
        lines.sort();
        found.insert(path(module.id), lines);
    }
    for of in &map.local_impls.impls {
        let mut target = format!("{:?}", of.target);
        made.iter().for_each(|(number, place)| target = target.replace(number, place));
        let members: Vec<_> = map.local_impls.impl_assocs(of).iter().map(|item| format!("{} {:?} {}", map.local_impls.assoc_name(item), item.vis, item.span_start)).collect();
        found.entry("impls".to_string()).or_default().push(format!("{} {:?}#{} {target} {} {members:?}", path(of.module), of.file, of.span_start, named(of.trait_def)));
    }
    found.values_mut().for_each(|lines| lines.sort());
    found
}

#[test]
fn a_crate_with_other_modules_is_told_as_when_all_of_it_is_read() {
    let (mut other_trees, mut same_trees, mut with_impls, mut kept) = (0, 0, 0, 0);
    for seed in 0..1500 {
        let mut random = Random(seed * 7919 + 1, seed % 3 != 0);
        let mut next: Vec<usize> = (0..FILES).collect();
        let mut sources = MemSourceDb::new();
        let mut texts: Vec<(FileId, String)> = Vec::new();
        for file in 0..=FILES + PARTS {
            let name = match file {
                0 => "src/lib.rs".to_string(),
                _ if file <= FILES => format!("src/m{}.rs", file - 1),
                _ => format!("src/part{}.rs", file - FILES - 1),
            };
            // Most of the files are modules of the root, and one can be that of another one.
            let mut text = items(&mut random, usize::from(file > FILES), &mut next);
            if file == 0 {
                (0..5.min(next.len())).for_each(|_| text.push_str(&format!("{}pub mod m{};\n", random.one(&["", "", "#[cfg(on)] ", "#[cfg(off)] "]), next.remove(0))));
            }
            let id = sources.add_file(&name, &text);
            texts.push((id, text));
        }
        let mut db = MemItemDb::new();
        let krate = db.add_crate("app", Edition::Edition2021);
        db.add_cfg_flag(krate, "on");
        let ext = db.add_crate("ext", Edition::Edition2021);
        db.set_crate_root_def(ext, def(ext, 0));
        db.add_extern_crate(krate, "ext", ext);
        for (number, (name, kind)) in [("X", ItemKind::Struct), ("Show", ItemKind::Trait)].into_iter().enumerate() {
            let id = def(ext, number as u32 + 1);
            db.set_def_kind(id, kind);
            db.add_module_def(def(ext, 0), OwnedDef { id, name: name.into(), kind, vis: VisKind::Public, has_value_ctor: false });
        }
        // Without a root in the index all impls are read, and with one those in files that changed.
        if seed % 2 == 0 {
            db.set_crate_root_def(krate, def(krate, 0));
            let known = OwnedDef { id: def(krate, 1), name: "S0".into(), kind: ItemKind::Struct, vis: VisKind::Public, has_value_ctor: true };
            db.add_module_def(def(krate, 0), known);
        }
        let root = texts[0].0;
        let snapshot = CrateSnapshot::build_clean(&db, &sources, krate, root);
        for _ in 0..4 {
            let mut changed = OverlaySourceDb::new(&sources, sources.len() as u32);
            for (file, text) in &texts {
                let now = turned(&mut random, text);
                if now != *text && random.below(3) > 0 {
                    changed.set_file_override(*file, now);
                }
            }
            let (tree, map) = snapshot.with_dirty_files(&db, &changed, changed.dirty_files(), |_| None);
            other_trees += usize::from(tree.is_some());
            // Where the modules are the same a changed file has the macros above it from the index, and here that has none.
            if tree.is_none() && random.1 {
                continue;
            }
            same_trees += usize::from(tree.is_none() && !changed.dirty_files().is_empty());
            let tree = tree.as_deref().unwrap_or(&snapshot.mod_tree);
            let all = ModuleTree::build(&db, &changed, krate, root);
            let expected = CrateDefMap::build_cached(&db, &changed, &all, changed.dirty_files(), |_| None);
            for (at, item) in map.items.iter().enumerate().filter(|(_, item)| item.module.is_some()) {
                assert_eq!(item.id.0 as usize, at, "seed {seed}");
                let is_variant = |owner: usize| (map.items[owner].var_start as usize..map.items[owner].var_start as usize + usize::from(map.items[owner].var_len)).contains(&at);
                assert!(!item.parent_enum.is_some() || is_variant(item.parent_enum.0 as usize), "seed {seed}");
            }
            let clean = &snapshot.clean_def_map;
            kept += map
                .items
                .iter()
                .zip(&clean.items)
                .filter(|(now, was)| now.module.is_some() && changed.dirty_files().contains(&now.file) && now.span_start == was.span_start)
                .count();
            let (found, expected) = (told(tree, &map), told(&all, &expected));
            for (module, lines) in &expected {
                assert_eq!(found.get(module), Some(lines), "seed {seed}, {module}\n{texts:?}\nnow {:?}", changed.dirty_files());
            }
            assert_eq!(found.len(), expected.len(), "seed {seed}");
            with_impls += usize::from(expected.contains_key("impls"));
        }
    }
    assert!(other_trees > 1000 && same_trees > 300 && with_impls > 300 && kept > 1000, "{other_trees} {same_trees} {with_impls} {kept}");
}
