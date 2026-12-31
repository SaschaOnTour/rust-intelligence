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
use std::collections::{HashMap, HashSet};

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

type TypeUse = (Vec<String>, usize);
type AliasUses = HashMap<Vec<String>, Vec<(Option<usize>, TypeUse)>>;

fn type_paths(params: &str, module: &[String], generics: &HashSet<String>) -> HashSet<TypeUse> {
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
            let end = word.as_ptr() as usize - ty.as_ptr() as usize + word.len();
            let (args, _) = super::action_parse_decl::extract_angle_generics(&ty, &ty, end);
            let supplied = split_top_level_commas(&args).iter().filter(|s| !s.trim().is_empty() && !s.trim().starts_with('\'')).count();
            names.insert((path, supplied));
        }
    }
    names
}

pub(super) fn exposes_private_type(doc: &str, item: &ParsedCursorItem, params: &str, generics: &HashSet<String>) -> bool {
    let tree = ridx_syntax::parse(doc);
    let owner = tree.covering(item.name_byte);
    let module = module_path(&tree, owner);
    let reach = depth(&item.vis_prefix, module.len());
    // An alias exposes its underlying type. Follow alias chains in the module of each declaration.
    let mut types = type_paths(params, &module, generics);
    let mut queue: Vec<_> = types.iter().cloned().collect();
    let mut aliases = AliasUses::new();
    let mut imports: HashMap<Vec<String>, Vec<Vec<String>>> = HashMap::new();
    for n in tree.descendants(tree.root()).filter(|&d| matches!(tree.kind(d), K::TypeAlias | K::Use)) {
        if tree.ancestors(n).any(|p| matches!(tree.kind(p), K::Impl | K::Trait | K::Fn | K::BlockExpr)) {
            continue;
        }
        let path = module_path(&tree, n);
        if tree.kind(n) == K::Use {
            let Some((_, stmt)) = tree.text(n).split_once("use") else { continue };
            for leaf in crate::lsp::intelligence::use_tree::use_leaves(stmt.trim().trim_end_matches(';')) {
                let Some(name) = leaf.name else { continue };
                let mut local = path.clone();
                local.push(name);
                let base = if leaf.path.starts_with("super::") || leaf.path.starts_with("self::") { path.as_slice() } else { &[] };
                let names = type_paths(&format!("_: {}", leaf.path), base, &HashSet::new());
                imports.entry(local).or_default().extend(names.into_iter().map(|(path, _)| path));
            }
            continue;
        }
        let Some(name) = tree.child(n, K::Name) else { continue };
        let Some(ty) = tree.children(n).find(|&c| tree.kind(c).is_type()) else { continue };
        let params = tree.child(n, K::GenericParamList).map(|p| tree.text(p)).unwrap_or("");
        let params = params.strip_prefix('<').and_then(|s| s.strip_suffix('>')).unwrap_or("");
        let bound = super::action_generics_sub::parse_generics_list(params).into_iter().map(|p| p.name).collect();
        let mut local = path.clone();
        local.push(norm_ident(tree.text(name)).to_string());
        let names = aliases.entry(local).or_default();
        names.extend(type_paths(&format!("_: {}", tree.text(ty)), &path, &bound).into_iter().map(|t| (None, t)));
        for (i, param) in split_top_level_commas(params).iter().filter(|p| !p.trim_start().starts_with('\'')).enumerate() {
            if let Some((_, default)) = param.split_once('=') {
                names.extend(type_paths(&format!("_: {default}"), &path, &bound).into_iter().map(|t| (Some(i), t)));
            }
        }
    }
    while let Some((path, supplied)) = queue.pop() {
        // A malformed import may expand to itself with more segments.
        if path.len() > 128 || types.len() > 2048 {
            return true;
        }
        for i in 1..=path.len() {
            if let Some(prefixes) = imports.get(&path[..i]) {
                for prefix in prefixes {
                    let mut full = prefix.clone();
                    full.extend_from_slice(&path[i..]);
                    if types.insert((full.clone(), supplied)) {
                        queue.push((full, supplied));
                    }
                }
            }
        }
        if let Some(names) = aliases.get(&path) {
            for (default, p) in names {
                if default.is_none_or(|i| i >= supplied) && types.insert(p.clone()) {
                    queue.push(p.clone());
                }
            }
        }
    }
    let types: HashSet<_> = types.into_iter().map(|(path, _)| path).collect();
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
        narrower && types.contains(&path) && !(tree.kind(d) == K::TypeAlias && aliases.contains_key(&path))
    })
}
