/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The items of a trait in the code that a workspace's procedural macros write, and the types in front of `::` that a rename has to change.

use super::decl_lookup::{collect_enum_variant_idents_from_source, pm_declares_derive_for_trait};
use super::*;
use crate::raw_names::{columns, places};
use crate::workspace::TargetKind;
use std::collections::HashSet;

/// How many lines the header of an `impl` can have.
const HEADER: usize = 12;

/// The `impl`s in the text of a procedural macro that declare an item: `impl #generics #path::SystemParam for #name { type Item = …; }`.
struct QuotedImpls<'t> {
    lines: &'t [&'t str],
    /// The traits that these are of.
    declare_it: HashSet<String>,
}

impl<'t> QuotedImpls<'t> {
    fn with(lines: &'t [&'t str], item: &str) -> Self {
        let code = |line: usize| lines[line].split("//").next().unwrap_or_default();
        let is_declared = |before: &str| before.ends_with("type") || before.ends_with("fn");
        let declares = |line: &str| places(line, item).any(|place| is_declared(line[..place.start].trim_end()));
        let declare_it = (0..lines.len()).filter(|&line| declares(code(line))).filter_map(|line| trait_around(lines, line)).collect();
        Self { lines, declare_it }
    }

    /// Whether the item behind `before` in a line, given by its number, is one of another trait than `of`.
    fn is_of_another(&self, (before, line): (&str, usize), of: &str) -> bool {
        let around = trait_around(self.lines, line).filter(|around| around != of);
        // Behind `Self::` it can be an item of a trait above that of the `impl`, which has none of its own then.
        around.is_some_and(|around| before.ends_with("type") || before.ends_with("fn") || is_of_type(before) && self.declare_it.contains(&around))
    }
}

/// Whether `before` ends with a type that tells no trait: `Self::`, `<#field>::`.
fn is_of_type(before: &str) -> bool {
    let Some(ty) = before.strip_suffix(">::") else { return before.ends_with("Self::") };
    let mut depth = 1i32;
    let start = ty.char_indices().rev().find(|(_, c)| {
        depth += i32::from(*c == '>') - i32::from(*c == '<');
        depth == 0
    });
    // `Vec::<u8>::` and `Vec<u8>::` are of what is in front.
    start.is_some_and(|(start, _)| !ty[start..].contains(" as ") && !ty[..start].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | ':')))
}

/// The name of the trait in the header of the `impl` around the line with the number `line`: `impl #generics #path::SystemParam<#a> for #name #where {`.
fn trait_around(lines: &[&str], line: usize) -> Option<String> {
    let above = opened_around(lines, line)?;
    let is_impl = |number: &usize| lines[*number].trim_start().trim_start_matches("unsafe ").starts_with("impl");
    let is_of_header = |number: &usize| *number == above || !lines[*number].contains(['}', ';']);
    let Some(start) = (0..=above).rev().take(HEADER).take_while(is_of_header).find(is_impl) else { return trait_around(lines, above) };
    let header = lines[start..=above].join(" ");
    let (before, _) = header.split_once(" for ")?;
    // Without its arguments, which can have paths of their own.
    let mut depth = 0i32;
    let mut name = String::new();
    for c in before.chars().rev() {
        depth += i32::from(c == '>') - i32::from(c == '<');
        name.extend(Some(c).filter(|c| depth == 0 && *c != '<'));
    }
    let name: String = name.chars().rev().collect();
    let path = name.split_whitespace().last()?;
    let (of, name) = path.rsplit_once("::").unwrap_or(("", path));
    // `Display` of the standard library is none of the workspace that is called so.
    let is_of_std = of.split("::").any(|part| matches!(part, "alloc" | "core" | "std"));
    name.starts_with(char::is_uppercase).then(|| if is_of_std { path } else { name }.to_string())
}

/// Whether the text has an `impl` of the trait `of`: `#path::WorldQuery for #name`.
fn is_implemented(content: &str, of: &str) -> bool {
    let is_header = |behind: &str| {
        let mut depth = 0i32;
        let behind = behind.trim_start().trim_start_matches(|c: char| {
            depth += i32::from(c == '<');
            let is_inside = depth > 0;
            depth -= i32::from(c == '>');
            is_inside
        });
        behind.trim_start().strip_prefix("for").is_some_and(|rest| rest.starts_with(char::is_whitespace))
    };
    places(content, of).any(|place| is_header(&content[place.end..]))
}

/// Where the text of a procedural macro has the item `item`, one of `kind`, of the trait `of` in the code that it writes: the number of the line, and the bytes there.
fn quoted_items(content: &str, (kind, item): (DefKind, &str), of: &str, unique: bool, include: impl Fn(Option<&str>) -> bool) -> Vec<(usize, std::ops::Range<usize>)> {
    let names_trait = content.contains(of);
    if !content.contains("quote") || !content.contains(item) || (!names_trait && kind != DefKind::AssocTy) {
        return Vec::new();
    }
    let lines: Vec<&str> = content.lines().collect();
    let (impls, is_implemented) = (QuotedImpls::with(&lines, item), is_implemented(content, of));
    let mut found = Vec::new();
    for (line, text) in lines.iter().enumerate() {
        let code = text.split("//").next().unwrap_or(text);
        for place in places(code, item) {
            let (before, after) = (code[..place.start].trim_end(), code[place.end..].trim_start());
            let is_one = if kind == DefKind::AssocFn {
                // The function that is the macro is none of the trait.
                let is_macro = || line.checked_sub(1).is_some_and(|above| lines[above].trim_start().starts_with("#[proc_macro"));
                let is_named = before.ends_with(">::") && before.contains(of) || before.ends_with(&format!("::{of}::"));
                let is_called = after.starts_with('(') || after.starts_with("::<");
                // A function of the macro itself is in no `quote!`.
                let has_quote = |line: usize| lines[line].contains("quote!") || lines[line].contains("quote_spanned!");
                let is_quoted =
                    || trait_around(&lines, line).is_some_and(|around| around == of) || std::iter::successors(Some(line), |&line| opened_around(&lines, line)).any(has_quote);
                before.ends_with("fn") && after.starts_with(['(', '<']) && is_implemented && !is_macro() && is_quoted()
                    || is_called && (is_named || is_implemented && is_of_type(before) && is_quoted())
            } else {
                names_trait && before.ends_with(">::") && before.contains(of)
            };
            if is_one && !impls.is_of_another((before, line), of) {
                found.push((line, place));
            }
        }
    }
    if kind == DefKind::AssocTy {
        found.extend(quoted_types::projections(content, item, unique.then_some(of), include));
        found.sort_unstable_by_key(|(line, place)| (*line, place.start));
    }
    found
}

/// The number of the line with the brace that opens the block around the line with the number `line`.
fn opened_around(lines: &[&str], line: usize) -> Option<usize> {
    let mut depth = 0i32;
    (0..line).rev().find(|&number| {
        let code = lines[number].split("//").next().unwrap_or_default();
        code.bytes().rev().any(|b| {
            depth += i32::from(b == b'}') - i32::from(b == b'{');
            depth < 0
        })
    })
}

impl WorkspaceIndex {
    pub(super) fn expand_trait_proc_macro_refs<'a>(
        &'a self,
        def: &ResolvedDefinition<'a>,
        item_name: &'a str,
        local_trait: &str,
        seen_locs: &mut HashSet<(String, u32, u32)>,
        out_refs: &mut Vec<WorkspaceReference<'a>>,
    ) {
        if !matches!(def.kind, DefKind::AssocTy | DefKind::AssocFn) || item_name.is_empty() {
            return;
        }
        let push_ref = |r_idx: usize, fid: u32, sp: crate::format::Span, is_mac: bool, seen: &mut HashSet<(String, u32, u32)>, out: &mut Vec<WorkspaceReference<'a>>| {
            let (reader, file) = (&self.readers[r_idx], self.readers[r_idx].get_file(fid));
            if seen.insert((file.to_string(), sp.start_line(), sp.start_col())) {
                let (source_root, unit_key) =
                    (self.source_roots.get(r_idx).and_then(|r| r.as_deref()).or(self.workspace_root.as_deref()), self.unit_keys.get(r_idx).and_then(|u| u.as_deref()));
                out.push(WorkspaceReference {
                    crate_name: reader.crate_name(),
                    file,
                    span: sp,
                    kind: def.kind,
                    is_write: false,
                    is_macro_expansion: is_mac,
                    written: crate::format::Written::Unknown,
                    source_root,
                    unit_key,
                });
            }
        };

        let cache = self.rename_cache();
        let trait_short = local_trait.rsplit("::").next().unwrap_or(local_trait);

        let is_non_lib =
            def.reader_idx.and_then(|ri| self.target_kind_at(ri)).is_some_and(|tk| matches!(tk, TargetKind::Bin | TargetKind::Example | TargetKind::Test | TargetKind::Bench));
        if is_non_lib {
            return;
        }
        // The derive can have another name: `#[derive(QueryData)]` implements `WorldQuery`.
        let is_of = |content: &str| pm_declares_derive_for_trait(content, trait_short) || content.contains("quote") && is_implemented(content, trait_short);
        let unique = def.kind == DefKind::AssocTy && self.unique_trait_name(trait_short);
        let of_macros: HashSet<&str> = cache.proc_macro_files.iter().filter(|file| is_of(&file.content)).map(|file| file.crate_name.as_str()).collect();
        for file in &cache.proc_macro_files {
            let Some((idx, fid)) = file.reader_idx.zip(file.file_id) else { continue };
            let belongs = |owner: Option<&str>| owner.and_then(|name| self.projection_of(def, name)) == Some(true);
            let items = if of_macros.contains(file.crate_name.as_str()) {
                quoted_items(&file.content, (def.kind, item_name), trait_short, unique, belongs)
            } else if def.kind == DefKind::AssocTy && file.content.contains(item_name) && file.content.contains("quote") {
                quoted_types::projections(&file.content, item_name, None, belongs)
            } else {
                continue;
            };
            for (line, place) in items {
                let ((from, to), number) = (columns(file.content.lines().nth(line).unwrap_or_default(), &place), line as u32 + 1);
                push_ref(idx, fid, crate::format::Span::new(fid, number, from, number, to), false, seen_locs, out_refs);
            }
        }
    }

    /// The bytes of `content`, a file of a procedural macro, where the code that it writes names `def`. None when that is no function or type of a trait.
    pub fn quoted_places(&self, def: &ResolvedDefinition<'_>, content: &str) -> Option<Vec<usize>> {
        let def = self.find_trait_item_declaration(def).unwrap_or_else(|| def.clone());
        let (of, _) = def.path.rsplit_once("::").filter(|_| matches!(def.kind, DefKind::AssocFn | DefKind::AssocTy))?;
        let (_, local, _) = self.resolve_workspace_trait_container(of, def.reader_idx, false)?;
        let of = local.rsplit("::").next().unwrap_or(&local);
        let starts: Vec<usize> = std::iter::once(0).chain(content.match_indices('\n').map(|(end, _)| end + 1)).collect();
        // The safety check must also see projections we couldn't attribute to any impl.
        let possible = |owner: Option<&str>| owner.and_then(|name| self.projection_of(&def, name)) != Some(false);
        let places = quoted_items(content, (def.kind, def.name), of, def.kind == DefKind::AssocTy && self.unique_trait_name(of), possible);
        Some(places.into_iter().map(|(line, place)| starts[line] + place.start).collect())
    }

    pub(super) fn expand_rename_type_prefixes<'a>(
        &'a self,
        def: &ResolvedDefinition<'a>,
        fn_bounds: Option<(u32, u32)>,
        seen_locs: &mut HashSet<(String, u32, u32)>,
        out_refs: &mut Vec<WorkspaceReference<'a>>,
    ) {
        let make_ref =
            |crate_name: &'a str, file: &'a str, span: crate::format::Span, kind: DefKind, is_macro_expansion: bool, source_root: Option<&'a Path>, unit_key: Option<&'a str>| {
                WorkspaceReference { crate_name, file, span, kind, is_write: false, is_macro_expansion, written: crate::format::Written::Unknown, source_root, unit_key }
            };
        let target_crate = def.reader_idx.map(|ri| self.readers[ri].crate_name()).unwrap_or_else(|| super::qualified_path::extract_root_crate(def.path));
        let global_path = self.complete_path(def.reader_idx, def.path);

        let mut child_tails: HashSet<String> = HashSet::new();
        let def_readers = self.readers_for_crate_fast(target_crate);
        let single_reader_only = def.reader_idx.filter(|&ri| {
            fn_bounds.is_some() || self.target_kind_at(ri).is_some_and(|tk| matches!(tk, TargetKind::Bin | TargetKind::Example | TargetKind::Test | TargetKind::Bench))
        });
        let owner_scan_readers: Vec<usize> = match single_reader_only {
            Some(ri) => vec![ri],
            None => def_readers.iter().copied().chain(def.reader_idx).collect(),
        };
        for &ri in &owner_scan_readers {
            let Some(r) = self.readers.get(ri) else { continue };
            let own_path = r.recorded(&global_path);
            for d in r.find_definitions_by_owner(&own_path) {
                if DefKind::from(d.kind) != DefKind::Field {
                    let name = r.get_str(d.name_offset());
                    if !name.is_empty() && !name.contains("::") {
                        child_tails.insert(name.to_string());
                    }
                }
            }
            if child_tails.is_empty() && def.kind == DefKind::Mod {
                for d in r.definitions() {
                    let tail = r.get_str(d.path_offset()).strip_prefix(&*own_path).and_then(|rest| rest.strip_prefix("::"));
                    if let Some(tail) = tail.filter(|t| !t.is_empty() && !t.contains("::")) {
                        child_tails.insert(tail.to_string());
                    }
                }
            }
        }
        if def.kind == DefKind::Enum {
            if let Some(def_src) = self.read_source_file(def.file) {
                collect_enum_variant_idents_from_source(&def_src, def.name, def.start_line, &mut child_tails);
            }
        }

        if !child_tails.is_empty() {
            let source_readers: Vec<usize> = def.reader_idx.map_or_else(|| def_readers.into_owned(), |ri| vec![ri]);
            let reader_indices: Vec<usize> = match single_reader_only {
                Some(ri) => vec![ri],
                None => (0..self.readers.len()).filter(|&i| !self.is_reader_external(i)).collect(),
            };
            for i in reader_indices {
                let reader = &self.readers[i];
                // Another target or package can have a crate of the name, with an item of its own at the path.
                let is_own = def.reader_idx.map_or_else(|| reader.crate_name() == target_crate, |of| self.are_of_one_crate(of, i));
                if !is_own && !source_readers.is_empty() && !self.is_reader_in_dep_graph(&source_readers, i) {
                    continue;
                }
                let source_root = self.source_roots.get(i).and_then(|r| r.as_deref()).or(self.workspace_root.as_deref());
                let unit_key = self.unit_keys.get(i).and_then(|u| u.as_deref());
                let own_path = reader.recorded(&global_path);
                let own_path = (is_own && own_path != global_path).then_some(&own_path);
                for path in child_tails.iter().flat_map(|tail| own_path.into_iter().chain([&global_path]).map(move |path| format!("{path}::{tail}"))) {
                    for r in reader.find_references(&path) {
                        if r.is_macro_expansion() || self.is_outdated((i, r.span().file_id())) {
                            continue;
                        }
                        let (sp, file) = (r.span(), reader.get_file(r.span().file_id()));
                        if fn_bounds.is_some_and(|(fs, fe)| file != def.file || sp.start_line() < fs || sp.start_line() > fe) {
                            continue;
                        }
                        let Some(content) = self.read_source_file(file) else { continue };
                        let Some(line) = content.lines().nth(sp.start_line().saturating_sub(1) as usize) else { continue };
                        let known_in = [(i, sp.file_id())];
                        // The reference starts at the name before `::`, or right behind it.
                        let qualifiers = places(line, def.name).filter(|place| line[place.end..].starts_with("::")).map(|place| columns(line, &place));
                        let qualifier = qualifiers.filter(|&(from, to)| from == sp.start_col() || to + 2 == sp.start_col()).min_by_key(|&(from, _)| from != sp.start_col());
                        // `T::Made::new()` names a type of a trait there.
                        if let Some((from, to)) = qualifier.filter(|&(from, _)| !self.is_of_another(&known_in, (sp.start_line(), from), def.name, &global_path)) {
                            if seen_locs.insert((file.to_string(), sp.start_line(), from)) {
                                let span = crate::format::Span::new(sp.file_id(), sp.start_line(), from, sp.start_line(), to);
                                out_refs.push(make_ref(reader.crate_name(), file, span, def.kind, false, source_root, unit_key));
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_item_in_a_quoted_impl_is_of_its_trait() {
        let text = "quote! {
    unsafe impl<#generics> #path::system::SystemParam for
        #name <#(#lifetimes,)*> #where_clause
    {
        type Item<'w> = #name;
        fn get(state: &Self::State) -> Self::Item<'w> { #(<#fields>::get(state);)* Self::get(state) }
    }
    impl #generics #path::query::QueryData
        for #name {
        type Item<'w> = #item;
    }
    impl #generics #path::query::Contiguous for #name {
        // type Item<'w> = u8;
        fn get(item: Self::Item<'w>) {}
    }
}
";
        let lines: Vec<&str> = text.lines().collect();
        let impls = QuotedImpls::with(&lines, "Item");
        let is_other = |mark: &str, of: &str| {
            let line = lines.iter().position(|line| line.contains(&mark.replace('|', ""))).unwrap();
            let at = lines[line].find(&mark.replace('|', "")).unwrap() + mark.find('|').unwrap();
            impls.is_of_another((lines[line][..at].trim_end(), line), of)
        };
        assert_eq!(["type |Item<'w> = #name", "-> Self::|Item", "type |Item<'w> = #item", "item: Self::|Item"].map(|mark| is_other(mark, "QueryData")), [true, true, false, false]);
        assert_eq!(["type |Item<'w> = #name", "-> Self::|Item", "type |Item<'w> = #item", "fn |get(state"].map(|mark| is_other(mark, "SystemParam")), [false, false, true, false]);
        assert!(is_other("fn |get(item", "SystemParam"));
        let places = |kind: DefKind, item: &str, of: &str| -> Vec<usize> {
            quoted_items(text, (kind, item), of, true, |owner| {
                let name = owner.and_then(|path| path.rsplit("::").next());
                name == Some(of) || name == Some("Contiguous") && of == "QueryData"
            })
            .into_iter()
            .map(|(line, _)| line)
            .collect()
        };
        assert_eq!([places(DefKind::AssocTy, "Item", "SystemParam"), places(DefKind::AssocTy, "Item", "QueryData")], [vec![4, 5], vec![9, 13]]);
        let inline = "quote! { impl Base for Row { type Item = (); fn f() -> Self::Item {} } }";
        assert_eq!(quoted_items(inline, (DefKind::AssocTy, "Item"), "Base", true, |owner| owner == Some("Base")).len(), 2);
        assert_eq!([places(DefKind::AssocFn, "get", "SystemParam"), places(DefKind::AssocFn, "get", "Contiguous")], [vec![5, 5, 5], vec![13]]);
        let helper = format!("fn get() {{}}\nimpl M {{\n    fn quote_a() {{ Self::get() }}\n}}\n{text}fn f() {{ quote! {{\n    fn get() {{}}\n}} }}\n");
        let lines: Vec<usize> = quoted_items(&helper, (DefKind::AssocFn, "get"), "SystemParam", true, |_| false).into_iter().map(|(line, _)| line).collect();
        assert_eq!(lines, [9, 9, 9, 21]);
        // The macro can have its name on a line of its own, or other brackets.
        let split = "f(quote!\n(\n    impl #path::Draw for #name {\n        fn draw() { Self::draw() }\n    }\n))";
        assert_eq!(quoted_items(split, (DefKind::AssocFn, "draw"), "Draw", true, |_| false).len(), 2);
        for (before, expected) in
            [("a(Self::", true), ("<#field>::", true), ("let a = <#a<'_, B>>::", true), ("<Self as #path::A>::", false), ("Vec::<u8>::", false), ("#path::A::", false)]
        {
            assert_eq!(is_of_type(before), expected, "{before}");
        }
    }

    #[test]
    fn a_trait_that_a_macro_implements() {
        for (text, expected) in [
            ("#path::Draw for #name", true),
            ("Draw\n    for\n        #name", true),
            ("Draw<'a, Vec<u8>> for X", true),
            ("T: Draw + Copy", false),
            ("Draw format", false),
            ("MyDraw for X", false),
            ("Draw<'a>", false),
        ] {
            assert_eq!(is_implemented(text, "Draw"), expected, "{text}");
        }
        // One of the standard library.
        let text = "quote! {\n    impl ::core::fmt::Display for #name {\n        fn fmt(&self) {}\n    }\n}\n";
        assert!(quoted_items(text, (DefKind::AssocFn, "fmt"), "Display", true, |_| false).is_empty());
        assert_eq!(quoted_items(&text.replace("::core::fmt", "#path"), (DefKind::AssocFn, "fmt"), "Display", true, |_| false).len(), 1);
    }
}
