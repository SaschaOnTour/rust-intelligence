/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Index-backed, compile-safe `Implement default members` code action builder.

use super::action_default_extract::{collect_top_level_member_names, extract_default_fn_members, DefaultFnMember};
use super::action_default_macro::macro_defined_words;
use super::action_default_methods::resolvable_method_calls;
use super::action_default_prelude::{shadows_prelude_name, unshadow_prelude};
use super::action_default_qualify::{path_heads, qualify_member_paths, MemberOrigin};
use super::action_default_resolve::{resolve_trait_definition, split_trait_path_and_args, trait_generic_defaults};
use super::action_default_safety::is_rust_kw_or_prelude;
use super::action_default_scope::{collect_module_scope_idents, enclosing_module_span, has_top_level_macro_call, is_default_fn_compile_safe};
use super::action_default_shadow::{bare_uses, shadowed_paths, trait_shadowed_prelude, write_shadowed};
use super::action_default_text::{extract_first_paren_masked, reindent_member_block, replace_ident_or_lt, substitute_trait_generics};
use super::action_default_ufcs::{alpha_rename_colliding_fn_generics, collect_trait_fn_receivers, parse_fn_receiver, qualify_trait_self_calls};
use super::action_generics_sub::{collect_tokens_and_lifetimes, parse_generics_list, GenKind};
use super::action_parse::{byte_to_utf16_pos, is_ident_byte, mask_comments_and_strings, EnclosingContext, ItemKindInfo, ParsedCursorItem};
use super::action_parse_decl::next_ident_token;
use crate::overlay::OverlayManager;
use ridx_format::{DefKind, WorkspaceIndex};
use std::collections::HashSet;

#[allow(clippy::too_many_arguments)]
pub fn build_implement_default_members(
    doc_text: &str,
    masked_doc: &str,
    starts: &[usize],
    current_file: &str,
    item: &ParsedCursorItem,
    ws: &WorkspaceIndex,
    overlay_mgr: &OverlayManager,
) -> Option<(u32, u32, String)> {
    if !matches!(item.kind, ItemKindInfo::Fn { .. } | ItemKindInfo::AssocOrTypeAlias { .. }) {
        return None;
    }
    let EnclosingContext::TraitImpl { generics_src, trait_ty, self_ty, where_src, indent, body_open_byte, body_close_byte, .. } = &item.enclosing else {
        return None;
    };

    let impl_body_masked = &masked_doc[body_open_byte + 1..*body_close_byte];
    // Members the impl's macros may define count as implemented.
    let mut implemented_fns = if has_top_level_macro_call(impl_body_masked) { macro_defined_words(ws, impl_body_masked)? } else { HashSet::new() };
    implemented_fns.extend(collect_top_level_member_names(impl_body_masked));

    let (trait_path, mut trait_args) = split_trait_path_and_args(trait_ty)?;
    let simple_trait = trait_path.rsplit("::").next()?.trim();
    let simple_clean = simple_trait.strip_prefix("r#").unwrap_or(simple_trait);
    if simple_clean.is_empty() {
        return None;
    }

    let resolved_trait = resolve_trait_definition(doc_text, masked_doc, current_file, *body_open_byte, trait_path, simple_clean, ws, overlay_mgr)?;
    // Parameters the impl leaves out take the trait's defaults (`PartialOrd` is `PartialOrd<Rhs = Self>`).
    if trait_args.len() < resolved_trait.generics.len() {
        let defaults = trait_generic_defaults(&resolved_trait.src[..resolved_trait.body_open], simple_clean);
        for d in defaults.iter().skip(trait_args.len()).take(resolved_trait.generics.len() - trait_args.len()) {
            trait_args.push(d.clone()?);
        }
    }
    if resolved_trait.generics.len() != trait_args.len() {
        return None;
    }
    if resolved_trait.generics.iter().any(|g| g.kind == GenKind::Const) {
        return None;
    }

    let trait_body_src = &resolved_trait.src[resolved_trait.body_open + 1..resolved_trait.body_close];
    let trait_body_masked = &resolved_trait.masked[resolved_trait.body_open + 1..resolved_trait.body_close];
    if has_top_level_macro_call(trait_body_masked) {
        return None;
    }

    let all_trait_fns = collect_top_level_member_names(trait_body_masked);
    let trait_receivers = collect_trait_fn_receivers(trait_body_src, trait_body_masked);
    let compiled = |name: &str| resolved_trait.def_path.as_ref().map(|p| ws.find_definition_by_path(&format!("{p}::{name}")).is_some());
    let default_fns = extract_default_fn_members(trait_body_src, trait_body_masked, resolved_trait.same_crate, &compiled)?;
    let missing: Vec<&DefaultFnMember> = default_fns.iter().filter(|m| !implemented_fns.contains(&m.name)).collect();
    if missing.is_empty() {
        return None;
    }

    let colliding_methods = collect_colliding_self_methods(masked_doc, *body_open_byte, *body_close_byte, self_ty, &all_trait_fns, ws);
    let (mod_lo, mod_hi) = enclosing_module_span(masked_doc, *body_open_byte);
    let doc_scope = collect_module_scope_idents(&masked_doc[mod_lo..mod_hi]);
    let impl_params = parse_generics_list(generics_src);
    let impl_non_lt_gens: HashSet<String> = impl_params.iter().filter(|g| g.kind != GenKind::Lifetime).map(|g| g.name.clone()).collect();
    let mut impl_hdr_idents = collect_tokens_and_lifetimes(generics_src);
    impl_hdr_idents.extend(collect_tokens_and_lifetimes(self_ty));
    impl_hdr_idents.extend(collect_tokens_and_lifetimes(trait_ty));
    impl_hdr_idents.extend(collect_tokens_and_lifetimes(where_src));

    // A standard library trait's default bodies call public standard library methods (`is_some_and`): one the index
    // holds under `core`/`alloc`/`std` is callable from the impl too.
    let std_trait = resolved_trait.file.as_deref().is_some_and(|f| f.contains("/library/"));
    let std_method = |name: &str| {
        std_trait
            && ws.exact_symbols_by_name(name).iter().any(|s| {
                matches!(s.kind, DefKind::AssocFn | DefKind::Fn)
                    && (s.path.starts_with("core::")
                        || s.path.starts_with("alloc::")
                        || s.path.starts_with("std::")
                        || s.path.starts_with("<core::")
                        || s.path.starts_with("<alloc::")
                        || s.path.starts_with("<std::"))
            })
    };
    let no_scope: HashSet<String> = HashSet::new();
    let member_indent = format!("{indent}    ");
    let mut rendered_members = Vec::with_capacity(missing.len());

    // The crate the impl lives in: names from it are written `crate::…`.
    // An integration test (or bench, example) is a crate of its own though it carries the package's name: names of
    // the trait's crate are written through that crate there, never `crate::`.
    let trait_units: Vec<usize> = resolved_trait.file.as_deref().map(|f| ws.resolved_reader_file_ids(f).into_iter().map(|p| p.0).collect()).unwrap_or_default();
    let same_unit = trait_units.is_empty() || ws.resolved_reader_file_ids(current_file).iter().any(|p| trait_units.contains(&p.0));
    let dest_crate =
        if same_unit { ws.reader_indices_for_file(current_file).first().map(|&i| ws.readers()[i].crate_name().replace('-', "_")).unwrap_or_default() } else { String::new() };
    let dest_links = ws.extern_crate_names_for_file(current_file);
    // The crate links `std` unless its root says `no_std` (also under `cfg_attr`).
    let dest_std = ws.reader_indices_for_file(current_file).first().is_some_and(|&i| {
        let root = ws.resolve_path_for_crate(ws.readers()[i].crate_name(), ws.readers()[i].get_file(0));
        std::fs::read_to_string(root).is_ok_and(|t| !super::action_parse_items::contains_word(&mask_comments_and_strings(&t), "no_std"))
    });
    let trait_gen_names: HashSet<&str> = resolved_trait.generics.iter().map(|g| g.name.as_str()).collect();
    // Only names that start a path in the impl header are in scope there (`E: de::Error` does not bring `Error`).
    let mut allowed_idents = path_heads(&format!("{generics_src} {self_ty} {trait_ty} {where_src}"));
    allowed_idents.extend(impl_hdr_idents.iter().filter(|t| t.starts_with('\'')).cloned());
    let hdr_heads = allowed_idents.clone();
    // Prelude names the trait's module shadows (`core::fmt`'s `Result`): written through that module unless the impl's
    // module sees them itself (`use crate::tokenizer::Result`); a bare one left over would mean the prelude's item.
    let trait_shadowed = if resolved_trait.same_module { HashSet::new() } else { trait_shadowed_prelude(&resolved_trait.masked, resolved_trait.body_open) };
    let trait_module = resolved_trait.def_path.as_deref().and_then(|p| p.rsplit_once("::")).map(|(m, _)| m);
    let shadow_paths = shadowed_paths(&resolved_trait.masked, resolved_trait.body_open, &trait_shadowed, trait_module, &dest_crate);
    let impl_sees = |t: &str| {
        !std_trait
            && !impl_params.iter().any(|g| g.kind == GenKind::Type && g.name == t)
            && doc_scope.contains(t)
            && super::action_default_shadow::imported_together(&masked_doc[mod_lo..mod_hi], simple_clean, t)
    };
    let unshadow_scope: HashSet<String> = doc_scope.difference(&trait_shadowed).cloned().collect();
    allowed_idents.extend(shadow_paths.values().filter_map(|p| p.split("::").next()).map(str::to_string));
    // The trait's file is located among the index's units once for all its members.
    let trait_file_ids = match (&resolved_trait.file, resolved_trait.same_module) {
        (Some(f), false) => ws.resolved_reader_file_ids(f),
        _ => Vec::new(),
    };

    let definitions = resolved_trait.file.as_deref().map(|file| ridx_format::workspace::FileDefinitions::new(ws, file, &trait_file_ids));
    let mut paths = std::collections::HashMap::new();
    for m in missing {
        // Names the impl's module does not see are written as the paths the index resolved them to.
        let (fn_src, fn_masked, params_masked, member_methods) = match (&resolved_trait.file, resolved_trait.same_module) {
            (Some(trait_file), false) => {
                let origin = MemberOrigin {
                    trait_src: &resolved_trait.src,
                    definitions: definitions.as_ref()?,
                    start: resolved_trait.body_open + 1 + m.start,
                    trait_path: resolved_trait.def_path.as_deref(),
                };
                // A standard library name the impl's module also defines (clap's own `FlatMap`) means another item
                // there: a standard library trait's names are written as full paths unless the prelude has them.
                let visible = |t: &str| {
                    if trait_shadowed.contains(t) {
                        return impl_sees(t) || shadow_paths.contains_key(t);
                    }
                    t == "Self"
                        || is_rust_kw_or_prelude(t)
                        || (!std_trait && (doc_scope.contains(t) || hdr_heads.contains(t)))
                        || m.fn_gen_names.contains(t)
                        || trait_gen_names.contains(t)
                };
                // A visible type may have a private associated function in another file.
                if !std_trait && m.fn_masked.contains("::") {
                    let mut within = None;
                    super::action_inline_callers_members::assoc_calls_reachable(&m.fn_src, origin.trait_src, trait_file, origin.start, ws, &dest_crate, !same_unit, &mut within)?;
                    if let Some(scope) = within {
                        let mut dest = ws.module_of_file(current_file)?;
                        super::action_default_scope::append_inline_modules(doc_text, *body_open_byte, &mut dest);
                        if !super::action_inline_callers_vis::inside(&dest, &scope) {
                            return None;
                        }
                    }
                }
                let Some((src, roots)) = qualify_member_paths(&m.fn_src, &origin, ws, &dest_crate, dest_std, &visible, &mut paths) else {
                    if std_trait {
                        continue;
                    }
                    return None;
                };
                let src = write_shadowed(&src, &mask_comments_and_strings(&src), &shadow_paths, &impl_sees);
                // Methods the body calls that the index resolves to something reachable from the impl.
                let trait_in_scope = |t: &str| is_rust_kw_or_prelude(t) || (!std_trait && (doc_scope.contains(t) || hdr_heads.contains(t)));
                let methods = resolvable_method_calls(&m.fn_src, &origin, ws, &dest_crate, &trait_in_scope);
                // A standard library body names only the standard library; a name the index placed elsewhere (another
                // crate's `Map`) is a different item.
                if std_trait && roots.iter().any(|r| !matches!(r.as_str(), "core" | "alloc" | "std")) {
                    continue;
                }
                // Another crate's path needs that crate linked by the impl's unit (`rand_core` behind `rand` is not).
                if roots.iter().any(|r| !matches!(r.as_str(), "crate" | "core" | "alloc" | "std") && dest_links.as_ref().is_some_and(|l| !l.contains(&r.as_str()))) {
                    return None;
                }
                allowed_idents.extend(roots);
                let masked = mask_comments_and_strings(&src);
                let params = extract_first_paren_masked(&masked).unwrap_or_else(|| m.params_masked.clone());
                (src, masked, params, methods)
            }
            _ => (m.fn_src.clone(), m.fn_masked.clone(), m.params_masked.clone(), HashSet::new()),
        };
        let member_method = |name: &str| std_method(name) || member_methods.contains(name);
        // Check names from the trait before replacing parameters with types written by the impl.
        let unresolved = |t: &str| trait_shadowed.contains(t) && !trait_gen_names.contains(t) && !m.fn_gen_names.contains(t) && !impl_sees(t);
        if !bare_uses(&fn_masked, &unresolved).is_empty() {
            if std_trait {
                continue;
            }
            return None;
        }
        let (sub_src, sub_masked, sub_params) = substitute_trait_generics(&fn_src, &fn_masked, &params_masked, &resolved_trait.generics, &trait_args, &m.fn_gen_names);
        // A placeholder lifetime in the impl header cannot be copied into a where bound (E0637).
        if sub_masked.contains("'_") && trait_args.iter().any(|a| a.contains("'_")) {
            use ridx_syntax::SyntaxKind as K;
            let tree = ridx_syntax::parse(&sub_src);
            if tree.descendants(tree.root()).any(|n| matches!(tree.kind(n), K::WhereClause | K::GenericParamList) && tree.text(n).contains("'_")) {
                return None;
            }
        }
        // A standard library trait has members whose bodies use the library's internals: those are left out and the
        // others implemented; any other trait's members are implemented all or not at all.
        let Some((alpha_src, eff_gen_names)) = alpha_rename_colliding_fn_generics(&sub_src, &m.fn_gens, &m.fn_gen_names, &impl_non_lt_gens, doc_text, replace_ident_or_lt) else {
            if std_trait {
                continue;
            }
            return None;
        };
        let alpha_masked = mask_comments_and_strings(&alpha_src);
        // A prelude name the body relies on (`Result`, `Option`, …) that the impl's module redefines or imports
        // (`type Result<T> = …`) would change meaning once copied: it is written as its full path.
        let (alpha_src, alpha_masked) = if !resolved_trait.same_module && shadows_prelude_name(&alpha_masked, &unshadow_scope) {
            let Some(src) = unshadow_prelude(&alpha_src, &alpha_masked, &unshadow_scope, dest_std) else {
                if std_trait {
                    continue;
                }
                return None;
            };
            let masked = mask_comments_and_strings(&src);
            (src, masked)
        } else {
            (alpha_src, alpha_masked)
        };
        let alpha_params = extract_first_paren_masked(&alpha_masked).unwrap_or(sub_params);
        // A standard library body's `unsafe` leans on the library's internals, and `[const]`/`~const` bounds are unstable
        // syntax: neither is copied.
        let unstable = alpha_masked.contains("[const]") || alpha_masked.contains("~const");
        if unstable || (std_trait && super::action_parse_items::has_keyword(&alpha_masked, "unsafe")) {
            if std_trait {
                continue;
            }
            return None;
        }
        // The macros of the trait's crate that the impl's file already calls (serde's `tri!`) are in scope there.
        if !std_trait && super::action_inline_callers_macros::macros_in_scope(&alpha_src, doc_text) {
            let mb = alpha_masked.as_bytes();
            let calls = (0..mb.len()).filter(|&i| mb[i] == b'!' && mb.get(i + 1) != Some(&b'=') && i > 0 && is_ident_byte(mb[i - 1]));
            allowed_idents.extend(calls.map(|i| alpha_masked[..i].rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("").to_string()));
        }
        if !is_default_fn_compile_safe(
            &alpha_masked,
            &alpha_params,
            &eff_gen_names,
            resolved_trait.same_module && same_unit,
            resolved_trait.same_crate && same_unit,
            &all_trait_fns,
            // The impl's module names nothing a standard library body means (it may define a different `FlatMap`).
            if std_trait { &no_scope } else { &doc_scope },
            &allowed_idents,
            &member_method,
        ) {
            if std_trait {
                continue;
            }
            return None;
        }
        let caller_recv = parse_fn_receiver(&alpha_params);
        let Some(qualified_src) = qualify_trait_self_calls(&alpha_src, trait_ty, caller_recv, &trait_receivers, &colliding_methods) else {
            if std_trait {
                continue;
            }
            return None;
        };
        let reindented = reindent_member_block(&qualified_src, &member_indent);
        if m.cfg_attrs.is_empty() {
            rendered_members.push(reindented);
        } else {
            let mut with_cfg = String::new();
            for c in &m.cfg_attrs {
                with_cfg.push_str(&member_indent);
                with_cfg.push_str(c);
                with_cfg.push('\n');
            }
            with_cfg.push_str(&reindented);
            rendered_members.push(with_cfg);
        }
    }

    if rendered_members.is_empty() {
        return None;
    }
    let before_close = &doc_text[..*body_close_byte];
    let close_line_start = before_close.rfind('\n').map(|p| p + 1).unwrap_or(0);
    let only_ws_before_close = doc_text[close_line_start..*body_close_byte].chars().all(|c| c == ' ' || c == '\t');
    let (ins_byte, new_text) = if only_ws_before_close && close_line_start > *body_open_byte {
        (close_line_start, format!("\n{}\n", rendered_members.join("\n\n")))
    } else {
        (*body_close_byte, format!("\n{}\n{indent}", rendered_members.join("\n\n")))
    };
    let (line0, col_u16) = byte_to_utf16_pos(doc_text, starts, ins_byte);
    Some((line0, col_u16, new_text))
}

fn collect_colliding_self_methods(masked_doc: &str, impl_open: usize, impl_close: usize, self_ty: &str, all_trait_fns: &HashSet<String>, ws: &WorkspaceIndex) -> HashSet<String> {
    let mut out = HashSet::new();
    for slice in [&masked_doc[..impl_open], &masked_doc[(impl_close + 1).min(masked_doc.len())..]] {
        let b = slice.as_bytes();
        let mut i = 0usize;
        while i + 2 <= b.len() {
            if &b[i..i + 2] == b"fn" && (i == 0 || !is_ident_byte(b[i - 1])) && (i + 2 == b.len() || !is_ident_byte(b[i + 2])) {
                if let Some((n, after_n)) = next_ident_token(slice, i + 2) {
                    let clean = n.strip_prefix("r#").unwrap_or(n);
                    if all_trait_fns.contains(clean) {
                        out.insert(clean.to_string());
                    }
                    i = after_n;
                    continue;
                }
            }
            i += 1;
        }
    }
    let self_base = self_ty.split('<').next().unwrap_or(self_ty).trim().trim_start_matches('&').trim_start_matches("mut ").trim();
    let self_leaf_raw = self_base.rsplit("::").next().unwrap_or(self_base).trim();
    let self_leaf = self_leaf_raw.strip_prefix("r#").unwrap_or(self_leaf_raw);
    if !self_leaf.is_empty() && self_leaf.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        let suffix_prefix = format!("::{self_leaf}::");
        for m in all_trait_fns {
            if out.contains(m) {
                continue;
            }
            let target_sfx = format!("{suffix_prefix}{m}");
            let exact_pair = format!("{self_leaf}::{m}");
            if ws.exact_symbols_by_name(m).into_iter().any(|s| s.path == exact_pair || s.path.ends_with(&target_sfx)) {
                out.insert(m.clone());
            }
        }
    }
    out
}
