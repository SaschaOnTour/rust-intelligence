/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Prelude names the trait's own module shadows (`pub type Result = …` in `core::fmt`, `pub use self::error::Result`
//! in `std::io`, a crate's `pub type Result<T>`): in a copied default body they mean the trait module's item, never the
//! prelude's, so they are written through the trait's module or kept bare only where the impl's module sees them.

use super::action_default_prelude::prelude_names;
use super::action_default_qualify::path_from;
use super::action_default_scope::{collect_module_scope_idents, enclosing_module_span};
use super::action_parse::is_ident_byte;
use super::action_parse_decl::next_ident_token;
use std::collections::{HashMap, HashSet};

/// A local alias can stay bare if both names are explicitly imported from the same module.
/// An unrelated Result declared at the destination is no evidence for it.
pub(crate) fn imported_together(items: &str, trait_name: &str, name: &str) -> bool {
    use super::action_default_use::find_imported_path_for;
    let parent = |s: &str| {
        let hit = find_imported_path_for(items, s)?;
        let suffix = hit.suffix?;
        Some((hit.root_crate, hit.is_local_rel, suffix.rsplit_once("::").map(|(p, _)| p.to_string())))
    };
    parent(name).is_some_and(|base| Some(base) == parent(trait_name))
}

/// The prelude names the module holding the trait body (opened at `body_open` of `masked`) defines or imports.
pub(crate) fn trait_shadowed_prelude(masked: &str, body_open: usize) -> HashSet<String> {
    let (lo, hi) = enclosing_module_span(masked, body_open);
    let scope = collect_module_scope_idents(&masked[lo..hi]);
    prelude_names().filter(|n| scope.contains(*n)).map(str::to_string).collect()
}

/// The path each shadowed name is written as from crate `dest_crate`, for the names the trait's module (`module`, its
/// complete path) declares `pub` or re-exports with `pub use`; names reached by no known public path are left out.
pub(crate) fn shadowed_paths(masked: &str, body_open: usize, shadowed: &HashSet<String>, module: Option<&str>, dest_crate: &str) -> HashMap<String, String> {
    // Other crates may re-export a trait from a private module. For those, only use
    // the paths that qualify_member_paths could verify through the index.
    let Some(module) = module.filter(|m| matches!(m.split("::").next(), Some("std" | "core"))) else { return HashMap::new() };
    let (lo, hi) = enclosing_module_span(masked, body_open);
    let items = &masked[lo..hi];
    shadowed.iter().filter(|n| publicly_declared(items, n)).filter_map(|n| Some((n.clone(), path_from(dest_crate, "", &format!("{module}::{n}"))?))).collect()
}

/// Whether the module text `items` declares `name` at its top level as `pub` (`pub type Result`, `pub use x::{Result}`).
pub(crate) fn publicly_declared(items: &str, name: &str) -> bool {
    let b = items.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'p' if depth == 0 && items[i..].starts_with("pub ") && (i == 0 || !is_ident_byte(b[i - 1])) => {
                let Some((kw, after)) = next_ident_token(items, i + 3) else { return false };
                if kw == "use" {
                    let end = items[after..].find(';').map_or(items.len(), |e| after + e);
                    if use_leaf_is(&items[after..end], name) {
                        return true;
                    }
                    i = end;
                    continue;
                }
                if matches!(kw, "type" | "struct" | "enum" | "trait" | "fn" | "const" | "static" | "union")
                    && next_ident_token(items, after).is_some_and(|(n, _)| n.strip_prefix("r#").unwrap_or(n) == name)
                {
                    return true;
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

/// Whether the use tree `tree` brings `name` in under its own name (`a::{B, Result}`, not `Result as R`).
fn use_leaf_is(tree: &str, name: &str) -> bool {
    let mut i = 0usize;
    while let Some(p) = tree[i..].find(name).map(|p| p + i) {
        let b = tree.as_bytes();
        let bounded = (p == 0 || !is_ident_byte(b[p - 1])) && b.get(p + name.len()).is_none_or(|c| !is_ident_byte(*c));
        let rest = tree[p + name.len()..].trim_start();
        if bounded && !rest.starts_with("::") && !rest.starts_with("as ") {
            return true;
        }
        i = p + name.len();
    }
    false
}

/// The bare (unqualified) uses of the names `pick` selects in `masked`, as `(start, end, name)`.
pub(crate) fn bare_uses<'a>(masked: &'a str, pick: &dyn Fn(&str) -> bool) -> Vec<(usize, usize, &'a str)> {
    let b = masked.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if (b[i].is_ascii_alphabetic() || b[i] == b'_') && (i == 0 || !is_ident_byte(b[i - 1])) {
            if let Some((tok, end)) = next_ident_token(masked, i) {
                let before = masked[..i].trim_end();
                if pick(tok) && !before.ends_with("::") && !before.ends_with('.') {
                    out.push((i, end, tok));
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `src` (masked as `masked`) with each bare shadowed name the impl does not see written as its path in `paths`.
pub(crate) fn write_shadowed(src: &str, masked: &str, paths: &HashMap<String, String>, impl_sees: &dyn Fn(&str) -> bool) -> String {
    let mut out = src.to_string();
    let uses = bare_uses(masked, &|t| paths.contains_key(t) && !impl_sees(t));
    if uses.is_empty() {
        return out;
    }
    let tree = ridx_syntax::parse(src);
    // A parameter or local item of the same name precludes a textual substitution.
    if tree.descendants(tree.root()).any(|id| tree.kind(id) == ridx_syntax::SyntaxKind::Name && paths.contains_key(ridx_syntax::sema_fn::norm_ident(tree.text(id)))) {
        return out;
    }
    for (lo, hi, tok) in uses.into_iter().rev() {
        out.replace_range(lo..hi, &paths[tok]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn method_generics_and_unrelated_aliases_are_not_module_items() {
        let paths = HashMap::from([("Result".to_string(), "std::io::Result".to_string())]);
        let method = "fn make<Result>(r: Result) -> Result { r }";
        assert_eq!(write_shadowed(method, method, &paths, &|_| false), method);
        assert!(!imported_together("use a::Decoder; type Result = u16;", "Decoder", "Result"));
        assert!(!imported_together("use a::Decoder; use b::Result;", "Decoder", "Result"));
        assert!(imported_together("use crate::tokenizer::{Decoder, Result};", "Decoder", "Result"));
    }
}
