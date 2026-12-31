/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A struct handed to a macro by its bare path (`diagnostics![.., TypedHole<'db>, ..]`) keeps its shape only if the
//! macro cannot build or destructure it: a `macro_rules!` body naming none of its fields cannot, since a literal or
//! pattern of a struct with named fields spells them (`$t { .. }` matches a tuple struct as well).

use super::action_parse::mask_comments_and_strings;
use super::action_parse_items::{contains_word, skip_balanced};
use super::action_struct_conv_outside::enclosing_open;
use ridx_format::{DefKind, WorkspaceIndex};

/// Macro bodies can have no source reference at the constructor or the tuple field.
/// Look in the document and in files defining macros of this crate, including exported macros.
pub(crate) fn uses_shape(masked: &str, name: &str, arity: usize, ws: Option<&WorkspaceIndex>, file: &str) -> bool {
    if body_uses_shape(masked, name, arity) {
        return true;
    }
    let Some(ws) = ws else { return false };
    let mut seen = std::collections::HashSet::new();
    let own = ridx_format::canonicalize_best_effort(std::path::Path::new(file));
    for idx in ws.reader_indices_for_file(file) {
        let reader = &ws.readers()[idx];
        for d in reader.definitions().iter().filter(|d| d.kind == DefKind::Macro as u8) {
            let key = reader.get_file(d.span.file_id());
            if key.is_empty() || !seen.insert((ws.source_root_at(idx), key)) {
                continue;
            }
            let Some(path) = super::safe_delete_fresh::resolve(ws, idx, key) else { return true };
            if ridx_format::canonicalize_best_effort(&path) == own {
                continue;
            }
            let Ok(src) = std::fs::read_to_string(path) else { return true };
            if (arity > 0 || src.contains(name)) && body_uses_shape(&mask_comments_and_strings(&src), name, arity) {
                return true;
            }
        }
    }
    false
}

fn body_uses_shape(masked: &str, name: &str, arity: usize) -> bool {
    let b = masked.as_bytes();
    ridx_format::raw_names::places(masked, "macro_rules").any(|word| {
        let Some(tail) = masked[word.end..].trim_start().strip_prefix('!') else { return false };
        let Some((_, end)) = super::action_parse_decl::next_ident_token(masked, masked.len() - tail.len()) else { return true };
        let open = masked.len() - masked[end..].trim_start().len();
        let closer = match b.get(open) {
            Some(b'(') => b')',
            Some(b'[') => b']',
            Some(b'{') => b'}',
            _ => return true,
        };
        let Some(close) = skip_balanced(b, open, b[open], closer) else { return true };
        let body = &masked[open..close];
        if ridx_format::raw_names::places(body, name).any(|at| {
            let (_, end) = super::action_struct_conv_helpers::skip_optional_turbofish(body, body, at.end);
            body[end..].trim_start().starts_with(if arity == 0 { '{' } else { '(' })
        }) {
            return true;
        }
        arity > 0
            && body.match_indices('.').any(|(dot, _)| {
                if body[..dot].ends_with(|c: char| c == '.' || c.is_ascii_digit()) {
                    return false;
                }
                let tail = body[dot + 1..].trim_start();
                let n = tail.bytes().take_while(u8::is_ascii_digit).count();
                n > 0 && tail[..n].parse::<usize>().is_ok_and(|i| i < arity)
            })
    })
}

/// Whether the macro whose call holds byte `b` of `masked` may use the struct by its `fields`: a `macro_rules!` of
/// that name whose body names one of them, or a macro whose body cannot be read (a procedural one).
pub(crate) fn macro_may_use_fields(ws: &WorkspaceIndex, masked: &str, b: usize, fields: &[&str]) -> bool {
    let Some(name) = macro_name_at(masked, b) else { return true };
    macro_rules_bodies(ws, name).is_none_or(|bodies| bodies.iter().any(|body| fields.iter().any(|f| contains_word(body, f))))
}

/// The masked bodies of every `macro_rules! name` the index knows; `None` when there is none or one cannot be read
/// (a procedural macro, a file gone from disk).
pub(crate) fn macro_rules_bodies(ws: &WorkspaceIndex, name: &str) -> Option<Vec<String>> {
    let defs: Vec<_> = ws.exact_symbols_by_name(name).into_iter().filter(|s| s.kind == DefKind::Macro).collect();
    if defs.is_empty() {
        return None;
    }
    defs.iter()
        .map(|d| {
            let path = match d.source_root {
                Some(root) if !std::path::Path::new(d.file).is_absolute() => ridx_format::join_resolving_overlap(root, std::path::Path::new(d.file)),
                _ => ws.resolve_path_for_crate(d.crate_name, d.file),
            };
            macro_rules_body(&mask_comments_and_strings(&std::fs::read_to_string(path).ok()?), name)
        })
        .collect()
}

/// The name of the innermost macro call (`name!(…)`, `name![…]`, `name! {…}`) around byte `b`.
fn macro_name_at(masked: &str, b: usize) -> Option<&str> {
    let mut at = b;
    while let Some(open) = enclosing_open(masked, at) {
        let before = masked[..open].trim_end();
        if let Some(head) = before.strip_suffix('!') {
            let start = head.trim_end_matches(|c: char| c.is_alphanumeric() || c == '_').len();
            return Some(&head[start..]).filter(|n| !n.is_empty());
        }
        at = open;
    }
    None
}

/// The body of `macro_rules! name { … }` in the masked text.
fn macro_rules_body(masked: &str, name: &str) -> Option<String> {
    let b = masked.as_bytes();
    masked.match_indices("macro_rules!").find_map(|(p, _)| {
        let rest = masked[p + 12..].trim_start();
        let after_name = rest.strip_prefix(name).filter(|r| !r.starts_with(|c: char| c.is_alphanumeric() || c == '_'))?;
        let open = masked.len() - after_name.trim_start().len();
        let close_ch = match *b.get(open)? {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            _ => return None,
        };
        let close = skip_balanced(b, open, b[open], close_ch)?;
        Some(masked[open..close].to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::{macro_name_at, macro_rules_body};

    #[test]
    fn the_macro_around_a_path_and_its_body_are_read() {
        let s = "diagnostics![AnyDiagnostic -> TypedHole, Other];";
        assert_eq!(macro_name_at(s, s.find("TypedHole").unwrap()), Some("diagnostics"));
        let def = "macro_rules! diagnostics { ($($d:ident),*) => { $(impl From<$d> for Any { fn from(d: $d) -> Any { Any::$d(d) } })* } }";
        let body = macro_rules_body(def, "diagnostics").unwrap();
        assert!(body.contains("impl From") && !body.contains("expr:"));
        assert_eq!(macro_rules_body(def, "diag"), None);
    }
}
