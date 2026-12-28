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
struct Scope<'a> {
    quoted: bool,
    owner: Option<&'a str>,
    header: Option<usize>,
    angles: usize,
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
            "std" | "core" | "alloc" => return None,
            _ => {
                let mut start = i;
                while start >= 3 && header[start - 1].text(source) == ":" && header[start - 2].text(source) == ":" {
                    start -= 3;
                }
                if start > 0 && header[start - 1].text(source) == "#" {
                    start -= 1;
                }
                name = Some(&source[header[start].start as usize..token.end as usize]);
            }
        }
    }
    None
}

/// The owner of a projection is the impl inside this quote. Nested quotes start
/// afresh. A fragment without a header is checked but never edited on a guess.
pub(super) fn projections(source: &str, item: &str, include: impl Fn(Option<&str>) -> bool) -> Vec<(usize, Range<usize>)> {
    let tokens: Vec<_> = lex(source).into_iter().filter(|t| !t.is_trivia()).collect();
    let text = |i: usize| tokens[i].text(source);
    let starts: Vec<_> = std::iter::once(0).chain(source.match_indices('\n').map(|(i, _)| i + 1)).collect();
    let mut stack = Vec::new();
    let mut scope = Scope::default();
    let mut found = Vec::new();
    let mut owners = HashMap::new();
    for (at, t) in tokens.iter().enumerate() {
        match t.text(source) {
            "impl" if scope.quoted && scope.header.is_none() && (at == 0 || text(at - 1) != ">") => scope.header = Some(at + 1),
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
                        inner.owner = implemented(&tokens[start..at], source);
                    }
                }
                stack.push(scope);
                scope = inner;
            }
            ")" | "]" | "}" => scope = stack.pop().unwrap_or_default(),
            name if scope.quoted && at >= 3 && crate::raw_names::is_token_of(name, item) && text(at - 1) == ":" && text(at - 2) == ":" && text(at - 3) == "Self" => {
                if *owners.entry(scope.owner).or_insert_with(|| include(scope.owner)) {
                    let line = starts.partition_point(|&start| start <= t.start as usize) - 1;
                    found.push((line, t.start as usize - starts[line]..t.end as usize - starts[line]));
                }
            }
            _ => {}
        }
    }
    found
}

impl WorkspaceIndex {
    /// Whether the trait in the impl gets this type from the trait being renamed.
    /// An ambiguous trait name or more than one provider leaves the projection unresolved.
    pub(super) fn projection_of(&self, item: &ResolvedDefinition<'_>, owner: &str) -> Option<bool> {
        let declared = self.find_trait_item_declaration(item);
        let item = declared.as_ref().unwrap_or(item);
        // An unqualified name can be an alias at the expansion site.
        let (_, name) = owner.rsplit_once("::")?;
        let owner = owner.strip_prefix("crate::").unwrap_or(owner);
        let mut traits = self.exact_symbols_by_name(name).into_iter().filter(|s| s.kind == DefKind::Trait).filter_map(|s| {
            let unit = self.readers_for_crate_fast(s.crate_name).iter().copied().find(|&idx| self.unit_keys.get(idx).and_then(|u| u.as_deref()) == s.unit_key)?;
            let path = self.complete_path(Some(unit), s.path);
            // A derive can supply the path to a re-export as `#path::query::QueryData`.
            (owner.starts_with('#') || path == owner || path.ends_with(&format!("::{owner}"))).then_some(path)
        });
        let path = traits.next()?;
        // Exact lookup already folds copies of one declaration from different builds.
        if traits.next().is_some() {
            return None;
        }
        let supplies = |of: &str| {
            let def = self.find_definition_by_path(&format!("{of}::{}", item.name))?;
            (def.kind == DefKind::AssocTy).then(|| self.is_same_declaration(item, &def))
        };
        if let Some(own) = supplies(&path) {
            return Some(own);
        }
        let above = self.resolve_deref_chain_canonical(&path, 32);
        let mut providers = above.iter().filter_map(|of| supplies(of));
        let only = providers.next()?;
        providers.next().is_none().then_some(only)
    }
}

#[cfg(test)]
mod tests {
    use super::projections;

    #[test]
    fn the_enclosing_quoted_impl_owns_the_projection() {
        let helper = "impl other::Contiguous for Helper {\n    fn get(_: Self::Item) {}\n}\nfn tokens() { quote! {} }";
        assert!(projections(helper, "Item", |_| true).is_empty());
        for src in [
            "quote!(\n impl Child for #name {\n fn f() -> Self::Item {}\n }\n)",
            "quote![ impl Child for Row { fn f() -> Self::Item {} } ]",
            "quote! { impl Child for Row { fn f() -> Self::Item {} } }",
            "quote! { impl Child<{1 + 1}> for Row { fn f() -> Self::Item {} } }",
            "quote! { impl Child for Row { fn f() -> impl Iterator<Item = ()> { use_type::<Self::Item>(); } } }",
            r#"quote! { impl Child for X { fn f() { let s = "impl Other for X {"; use_ty::<Self::Item>(); } } }"#,
            "quote! { impl Child for X { fn f() { /* impl Other for X { */ use_ty::<Self::Item>(); } } }",
        ] {
            let found = projections(src, "Item", |owner| owner == Some("Child"));
            assert_eq!(found.len(), 1, "{src}");
        }
        let external = "quote! { impl dependency::Child for Row { fn f() -> Self::Item {} } }";
        assert!(projections(external, "Item", |owner| owner == Some("Child")).is_empty());
    }
}
