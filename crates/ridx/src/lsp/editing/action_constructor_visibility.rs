/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Private fields may use types that a public constructor cannot expose.

use super::action_generics_sub::{split_top_level_colon, split_top_level_commas};
use super::action_parse::ParsedCursorItem;
use ridx_syntax::{sema_fn::norm_ident, NodeId, SyntaxKind as K, SyntaxTree};
use std::collections::HashSet;

fn module_path(tree: &SyntaxTree<'_>, n: NodeId) -> Vec<String> {
    let mut path: Vec<_> =
        tree.ancestors(n).filter(|&a| tree.kind(a) == K::Module).filter_map(|a| tree.child(a, K::Name)).map(|id| norm_ident(tree.text(id)).to_string()).collect();
    path.reverse();
    path
}

/// A smaller depth reaches more callers. Public items are visible outside the crate.
fn depth(vis: &str, module: usize) -> usize {
    let compact = vis.split_whitespace().collect::<String>();
    match compact.as_str() {
        "pub" => 0,
        "pub(crate)" | "pub(incrate)" => 1,
        "pub(super)" | "pub(insuper)" => module.max(1),
        path if path.starts_with("pub(incrate::") => 1 + path.matches("::").count(),
        _ => module + 1,
    }
}

fn type_paths(params: &str, module: &[String], generics: &HashSet<String>) -> HashSet<Vec<String>> {
    let mut names = HashSet::new();
    for param in split_top_level_commas(params) {
        let Some(ty) = split_top_level_colon(&param).1 else { continue };
        let ty = ty.replace(" ::", "::").replace(":: ", "::");
        for word in ty.split(|c: char| !c.is_alphanumeric() && !matches!(c, '_' | '#' | ':')) {
            if word.is_empty() || generics.contains(word) {
                continue;
            }
            let mut path = module.to_vec();
            for part in word.split("::") {
                match part {
                    "crate" | "" => path.clear(),
                    "self" => {}
                    "super" => {
                        path.pop();
                    }
                    _ => path.push(norm_ident(part).to_string()),
                }
            }
            names.insert(path);
        }
    }
    names
}

pub(super) fn exposes_private_type(doc: &str, item: &ParsedCursorItem, params: &str, generics: &HashSet<String>) -> bool {
    let tree = ridx_syntax::parse(doc);
    let owner = tree.covering(item.name_byte);
    let module = module_path(&tree, owner);
    let reach = depth(&item.vis_prefix, module.len());
    let types = type_paths(params, &module, generics);
    let mut items = tree.descendants(tree.root());
    items.any(|d| {
        if !matches!(tree.kind(d), K::Struct | K::Enum | K::Union | K::TypeAlias | K::Trait) {
            return false;
        }
        let Some(name) = tree.child(d, K::Name) else { return false };
        let mut path = module_path(&tree, d);
        let vis = tree.child(d, K::Visibility).map(|v| tree.text(v)).unwrap_or("");
        let narrower = depth(vis, path.len()) > reach;
        path.push(norm_ident(tree.text(name)).to_string());
        narrower && types.contains(&path)
    })
}
