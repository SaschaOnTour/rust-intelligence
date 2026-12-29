/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Resolve an associated type used as Self::Item inside a quoted trait impl.

use super::*;
use ridx_syntax::{lex, Token};
use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, Default)]
struct Scope {
    quoted: bool,
    body: Option<usize>,
    header: Option<usize>,
    angles: usize,
}

struct Body<'a> {
    owner: Option<&'a str>,
    declares: bool,
    depth: usize,
    /// The bounds of a trait declared inside of a quoted impl: it has a `Self` of its own.
    nested: Option<Vec<&'a str>>,
}

fn standard(path: &str) -> bool {
    matches!(path.split("::").next(), Some("core" | "alloc" | "std"))
}

/// The path that ends with token `i`. In `#g ::app::Trait` the leading separator starts a new path.
fn path_ending<'a>(tokens: &[Token], i: usize, source: &'a str) -> &'a str {
    let mut start = i;
    while start >= 3
        && tokens[start - 1].text(source) == ":"
        && tokens[start - 2].text(source) == ":"
        && tokens[start - 3].end == tokens[start - 2].start
        && tokens[start - 3].text(source).starts_with(|c: char| c == '_' || c.is_alphabetic())
    {
        start -= 3;
    }
    if start > 0 && tokens[start - 1].text(source) == "#" {
        start -= 1;
    }
    &source[tokens[start].start as usize..tokens[i].end as usize]
}

/// The traits in the bounds of a trait: `Clone` and `app::Made` for `Local<T>: Clone + app::Made`.
fn bounds<'a>(header: &[Token], source: &'a str) -> Vec<&'a str> {
    let mut depth = 0usize;
    let (mut found, mut last, mut inside) = (Vec::new(), None, false);
    for (i, token) in header.iter().enumerate() {
        match token.text(source) {
            "<" | "(" => depth += 1,
            ">" | ")" => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            "where" => break,
            ":" if !inside => inside = true,
            "+" => found.extend(last.take()),
            word if inside && word.starts_with(|c: char| c == '_' || c.is_alphabetic()) => last = Some(path_ending(header, i, source)),
            _ => {}
        }
    }
    found.extend(last);
    found
}

/// Read the name before `for`, leaving out generic arguments and interpolated paths.
fn implemented<'a>(header: &[Token], source: &'a str) -> Option<&'a str> {
    let mut depth = 0usize;
    let mut name = None;
    for (i, token) in header.iter().enumerate() {
        let word = token.text(source);
        match word {
            "<" => depth += 1,
            ">" => depth = depth.saturating_sub(1),
            _ if depth > 0 => {}
            "for" => return name,
            _ => name = Some(path_ending(header, i, source)),
        }
    }
    None
}

/// Resolve declarations before uses: a method may precede its associated type.
/// A fragment without an impl is checked but never edited on a guess.
pub(super) fn projections(source: &str, item: &str, direct: Option<&str>, include: impl Fn(Option<&str>) -> bool) -> Vec<(usize, Range<usize>)> {
    let tokens: Vec<_> = lex(source).into_iter().filter(|t| !t.is_trivia()).collect();
    let text = |i: usize| tokens[i].text(source);
    let starts: Vec<_> = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let mut stack = Vec::new();
    let mut scope = Scope::default();
    let mut uses = Vec::new();
    let mut bodies = Vec::new();
    for (at, t) in tokens.iter().enumerate() {
        match t.text(source) {
            "impl" | "trait" if scope.quoted && scope.header.is_none() && (at == 0 || text(at - 1) != ">") => scope.header = Some(at + 1),
            "<" if scope.header.is_some() => scope.angles += 1,
            ">" if scope.angles > 0 && text(at - 1) != "-" => scope.angles -= 1,
            ";" => scope.header = None,
            open @ ("(" | "[" | "{") => {
                let quote = at >= 2 && text(at - 1) == "!" && matches!(text(at - 2), "quote" | "quote_spanned" | "parse_quote" | "parse_quote_spanned");
                let mut inner = Scope { header: None, angles: 0, ..scope };
                if quote {
                    inner = Scope { quoted: true, ..Scope::default() };
                } else if open == "{" && scope.angles == 0 {
                    if let Some(start) = scope.header.take() {
                        inner.body = Some(bodies.len());
                        let is_trait = text(start - 1) == "trait";
                        let nested = (is_trait && scope.body.is_some()).then(|| bounds(&tokens[start + 1..at], source));
                        let owner = if is_trait { Some(text(start)) } else { implemented(&tokens[start..at], source) };
                        bodies.push(Body { owner, declares: false, depth: stack.len() + 1, nested });
                    }
                }
                stack.push(scope);
                scope = inner;
            }
            ")" | "]" | "}" => scope = stack.pop().unwrap_or_default(),
            name if scope.quoted && at > 0 && crate::raw_names::is_token_of(name, item) => {
                if text(at - 1) == "type" {
                    if let Some(id) = scope.body {
                        if bodies[id].depth != stack.len() {
                            continue;
                        }
                        bodies[id].declares = true;
                    }
                } else if at < 3 || text(at - 1) != ":" || text(at - 2) != ":" || text(at - 3) != "Self" {
                    continue;
                }
                uses.push((scope.body, t));
            }
            _ => {}
        }
    }
    let mut owners = HashMap::new();
    let belongs = |body: &Body<'_>| {
        if let Some(above) = &body.nested {
            // Without a declaration of its own, it has the type from a trait above it.
            return !body.declares && if above.is_empty() { include(None) } else { above.iter().any(|&of| include(Some(of))) };
        }
        if body.owner.is_some_and(standard) {
            return false;
        }
        if body.declares && direct.is_some() && body.owner == direct {
            return true;
        }
        // A different spelling could be an alias. Require proof before ignoring it.
        include(body.owner)
    };
    uses.into_iter()
        .filter_map(|(id, t)| {
            // A separate fragment can go with the one possible owner in this file.
            let fragment = || include(None) || !bodies.is_empty() && bodies.iter().all(&belongs);
            let keep = *owners.entry(id).or_insert_with(|| id.map_or_else(fragment, |id| belongs(&bodies[id])));
            let line = starts.partition_point(|&start| start <= t.start as usize) - 1;
            keep.then_some((line, t.start as usize - starts[line]..t.end as usize - starts[line]))
        })
        .collect()
}

impl WorkspaceIndex {
    /// When two traits share the name, even an impl with its own declaration
    /// needs a path to decide which trait is being renamed.
    pub(super) fn unique_trait_name(&self, name: &str) -> bool {
        self.exact_symbols_by_name(name).iter().filter(|s| s.kind == DefKind::Trait).count() == 1
    }

    /// The trait that a written path leads to: `::facade::prelude::Made` in the crate that it names, `#path::api::Made` in any.
    fn written_trait(&self, path: &str) -> Option<ResolvedDefinition<'_>> {
        if path.starts_with('#') {
            return self.trait_through_uses(path.split_once("::")?.1, None);
        }
        let in_crate = path.split_once("::").and_then(|(of, rest)| self.trait_through_uses(rest, Some(of)));
        in_crate.or_else(|| self.trait_through_uses(path, None))
    }

    /// The trait at `suffix` in the library `of`, or in the one library that has it. A named derive and a trait from a
    /// glob can coexist at the same path.
    fn trait_through_uses(&self, suffix: &str, of: Option<&str>) -> Option<ResolvedDefinition<'_>> {
        use crate::UseOwner;
        let mut found = None;
        let mut add = |target| {
            if found.as_ref().is_some_and(|last| !self.is_same_declaration(last, &target)) {
                return None;
            }
            found = Some(target);
            Some(())
        };
        for i in 0..self.readers().len() {
            if of.is_some_and(|of| self.readers()[i].crate_name() != of) {
                continue;
            }
            if self.is_reader_external(i) || self.target_kind_at(i).is_some_and(|kind| !kind.is_lib()) {
                continue;
            }
            if let Some(target) = self.item_through_uses(i, suffix).filter(|d| d.kind == DefKind::Trait) {
                add(target)?;
                continue;
            }
            let (owner, name) = if let Some((module, name)) = suffix.rsplit_once("::") {
                let Some(def) = self.item_through_uses(i, module).filter(|d| d.kind == DefKind::Mod) else { continue };
                let Some((idx, number)) = self.number_of(&def) else { continue };
                ((idx, UseOwner::Def(number)), name)
            } else {
                ((i, UseOwner::CrateRoot), suffix)
            };
            let (idx, module) = owner;
            for import in self.readers()[idx].glob_uses_for_owner(module) {
                for (alias, target) in self.items_of_glob(idx, &import) {
                    if alias == name && target.kind == DefKind::Trait {
                        add(target)?;
                    }
                }
            }
        }
        found
    }

    /// A trait absent under this name could still be imported as `use Made as X`.
    fn possible_alias(&self, item: &ResolvedDefinition<'_>, name: &str) -> bool {
        use crate::workspace::root_items::Namespace;
        for (idx, reader) in self.readers().iter().enumerate() {
            if self.is_reader_external(idx) {
                continue;
            }
            for import in reader.uses_iter().filter(|u| u.name == name) {
                let Some(id) = import.type_def else { continue };
                let Some(target) = self.use_target(idx, id, Namespace::Types) else { continue };
                if target.kind == DefKind::Trait && target.name != name && self.supplies(item, &self.complete_path(target.reader_idx, target.path)) != Some(false) {
                    return true;
                }
            }
        }
        // A generated import might not occur in any of the indexed configurations.
        self.rename_cache().proc_macro_files.iter().any(|file| {
            let text = &file.content;
            if !text.contains(name) || !text.contains("as") {
                return false;
            }
            let mut in_use = false;
            let mut after_as = false;
            for token in lex(text).into_iter().filter(|t| !t.is_trivia()) {
                let word = token.text(text);
                if after_as && crate::raw_names::is_token_of(word, name) {
                    return true;
                }
                if word == "use" {
                    in_use = true;
                }
                if word == ";" {
                    in_use = false;
                }
                after_as = in_use && word == "as";
            }
            false
        })
    }

    /// Whether the trait in the impl gets this type from the trait being renamed.
    /// An ambiguous trait name or more than one provider leaves the projection unresolved.
    pub(super) fn projection_of(&self, item: &ResolvedDefinition<'_>, owner: &str) -> Option<bool> {
        let declared = self.find_trait_item_declaration(item);
        let item = declared.as_ref().unwrap_or(item);
        let owner = owner.strip_prefix("crate::").unwrap_or(owner);
        let name = owner.rsplit("::").next()?;
        let indexed = self.exact_symbols_by_name(name);
        let mut traits = indexed.iter().filter(|s| s.kind == DefKind::Trait);
        if traits.clone().all(|s| matches!(s.crate_name, "core" | "std" | "alloc")) {
            if !self.possible_alias(item, name) {
                return Some(false);
            }
            // `::facade::Shape` for `pub use made::Made as Shape;`: a path says which trait it is, a name alone does not.
            let target = (name != owner).then(|| self.written_trait(owner))??;
            return self.supplies(item, &self.complete_path(target.reader_idx, target.path));
        }
        if name == owner && traits.nth(1).is_some() {
            return None;
        }
        if owner.starts_with('#') {
            let target = self.written_trait(owner)?;
            return self.supplies(item, &self.complete_path(target.reader_idx, target.path));
        }
        let mut traits = indexed.into_iter().filter(|s| s.kind == DefKind::Trait).filter_map(|s| {
            let unit = self.readers_for_crate_fast(s.crate_name).iter().copied().find(|&idx| self.unit_keys.get(idx).and_then(|u| u.as_deref()) == s.unit_key)?;
            let path = self.complete_path(Some(unit), s.path);
            (path == owner || path.ends_with(&format!("::{owner}"))).then_some(path)
        });
        let Some(path) = traits.next() else {
            if let Some(target) = self.written_trait(owner) {
                return self.supplies(item, &self.complete_path(target.reader_idx, target.path));
            }
            // A trait with this name in another module doesn't make this path an alias.
            return (!self.possible_alias(item, name)).then_some(false);
        };
        // Exact lookup already folds copies of one declaration from different builds.
        if traits.next().is_some() {
            return None;
        }
        self.supplies(item, &path)
    }

    fn supplies(&self, item: &ResolvedDefinition<'_>, path: &str) -> Option<bool> {
        let supplies = |of: &str| {
            let def = self.find_definition_by_path(&format!("{of}::{}", item.name))?;
            (def.kind == DefKind::AssocTy).then(|| self.is_same_declaration(item, &def))
        };
        if let Some(own) = supplies(path) {
            return Some(own);
        }
        let above = self.resolve_deref_chain_canonical(path, 32);
        let mut providers = above.iter().filter_map(|of| supplies(of));
        let only = providers.next()?;
        providers.next().is_none().then_some(only)
    }
}

#[cfg(test)]
mod tests {
    use super::projections;

    #[test]
    fn a_leading_separator_after_impl_generics_starts_a_path() {
        for prefix in ["#g ", "<'a> "] {
            let src = format!("quote! {{ impl {prefix}::app_traits::Made for X {{type Item = ();}} impl {prefix}::core::iter::Iterator for X {{type Item = ();}} }}");
            let found = projections(&src, "Item", Some("Made"), |owner| {
                assert_eq!(owner, Some("app_traits::Made"));
                true
            });
            assert_eq!(found.len(), 1);
        }
    }

    #[test]
    fn a_fragment_needs_an_unambiguous_impl() {
        let fragment = "let f = quote! { type Item = (); fn f() -> Self::Item {} };";
        let made = format!("{fragment} quote! {{ impl app_traits::Made for X {{ #f }} }}");
        let mixed = format!("{made} quote! {{ impl Other for Y {{ #f }} }}");
        let count = |src: &str| projections(src, "Item", Some("Made"), |owner| owner == Some("app_traits::Made")).len();
        assert_eq!([count(fragment), count(&made), count(&mixed)], [0, 2, 0]);
    }

    #[test]
    fn the_enclosing_quoted_impl_owns_the_projection() {
        let helper = "impl other::Contiguous for Helper {\n    fn get(_: Self::Item) {}\n}\nfn tokens() { quote! {} }";
        assert!(projections(helper, "Item", None, |_| true).is_empty());
        for src in [
            "quote!(\n impl Child for #name {\n fn f() -> Self::Item {}\n }\n)",
            "quote![ impl Child for Row { fn f() -> Self::Item {} } ]",
            "quote! { impl Child for Row { fn f() -> Self::Item {} } }",
            "quote! { impl Child<{1 + 1}> for Row { fn f() -> Self::Item {} } }",
            "quote! { impl Child for Row { fn f() -> impl Iterator<Item = ()> { use_type::<Self::Item>(); } } }",
            r#"quote! { impl Child for X { fn f() { let s = "impl Other for X {"; use_ty::<Self::Item>(); } } }"#,
            "quote! { impl Child for X { fn f() { /* impl Other for X { */ use_ty::<Self::Item>(); } } }",
        ] {
            let found = projections(src, "Item", None, |owner| owner == Some("Child"));
            assert_eq!(found.len(), 1, "{src}");
        }
        let nested = "quote! { impl Base for X { fn f(_: Self::Item) { trait Other { type Item; fn f() -> Self::Item; } } type Item = (); } }";
        assert_eq!(projections(nested, "Item", Some("Base"), |_| true).len(), 2);
        for (bounds, count) in [(": Base", 2), ("<T>: Clone + ::app::Base<T> + 'static where T: Copy", 2), (": Clone", 1), (" where Self: Base", 1)] {
            let src = format!("quote! {{ impl Base for X {{ type Item = (); fn f() {{ trait Local{bounds} {{ fn f() -> Self::Item; }} }} }} }}");
            let found = projections(&src, "Item", Some("Base"), |owner| owner.is_some_and(|of| of.ends_with("Base") || of.ends_with("Base<T>")));
            assert_eq!(found.len(), count, "{bounds}");
        }
        let external = "quote! { impl dependency::Child for Row { fn f() -> Self::Item {} } }";
        assert!(projections(external, "Item", None, |owner| owner == Some("Child")).is_empty());
        let alias = "quote! { impl #path::other::Made for Row { type Item = (); } }";
        assert!(projections(alias, "Item", Some("Made"), |_| false).is_empty());
        let literal = "quote! { impl other::Made for Row { type Item = (); } }";
        assert!(projections(literal, "Item", Some("Made"), |_| false).is_empty());
        let both = "quote! { trait Made { type Item; } impl Made for Row { type Item = u8; } }";
        assert_eq!(projections(both, "Item", Some("Made"), |_| false).len(), 2);
        let two = "quote! { impl a::Made for Row { type Item = u8; } impl b::Made for Row { type Item = u16; } }";
        assert_eq!(projections(two, "Item", None, |owner| owner == Some("a::Made")).len(), 1);
    }
}
