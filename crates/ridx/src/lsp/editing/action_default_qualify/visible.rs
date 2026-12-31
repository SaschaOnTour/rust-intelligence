/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Visibility checks for the paths `Implement default members` writes: a `crate::…` path must not go through a private
//! module the impl's module cannot enter (`crate::model::tool::Item` when `tool` is private and `model` re-exports the
//! item), and `Type::f` must not name an associated function private to the type's module.

use super::super::action_parse::{is_ident_byte, mask_comments_and_strings};
use super::super::action_parse_decl::next_ident_token;
use super::super::public_path::crate_path;
use ridx_format::{ResolvedDefinition, WorkspaceIndex};
use std::path::{Path, PathBuf};

/// The crate root file of the crate defining `def`, located on disk from the definition's own file.
fn crate_root_file(ws: &WorkspaceIndex, def: &ResolvedDefinition<'_>) -> Option<PathBuf> {
    let reader = def.reader_idx.and_then(|i| ws.readers().get(i))?;
    let root = reader.get_file(0);
    if root.is_empty() {
        return None;
    }
    let def_path = def.resolved_path();
    def_path.ancestors().find(|a| a.join(root).is_file()).map(|a| a.join(root))
}

/// The path to write for `p` (a path `path_for` produced for `def`): `p` itself unless it is `crate::…`, else the path
/// through modules the whole crate sees (`crate::model::Item` re-exported past a private `mod tool`). `Err` when the
/// crate's sources show no such path; `Ok(p)` unchanged when they cannot be read (nothing known either way).
pub(super) fn visible_crate_path(ws: &WorkspaceIndex, def: &ResolvedDefinition<'_>, dest_crate: &str, p: String) -> Result<String, ()> {
    let Some(rest) = p.strip_prefix("crate::") else {
        return Ok(p);
    };
    if dest_crate.is_empty() {
        return Ok(p);
    }
    let Some(root) = crate_root_file(ws, def) else {
        return Ok(p);
    };
    visible_from_root(&root, dest_crate, rest).ok_or(())
}

/// `crate::rest` as reachable from anywhere in crate `krate` rooted at `root`.
pub(super) fn visible_from_root(root: &Path, krate: &str, rest: &str) -> Option<String> {
    let found = crate_path(root, &format!("{krate}::{rest}"))?;
    found.strip_prefix(krate).and_then(|r| r.strip_prefix("::")).map(|r| format!("crate::{r}"))
}

/// Whether `src` (a file's text) declares the associated function `f` of the type `ty` in an inherent impl only with a
/// visibility the impl's module lacks: private, `pub(super)`, `pub(self)`, `pub(in …)`, or `pub(crate)` from another
/// crate. A function not found there (a trait's, or one in another file) is not known to be private.
pub(crate) fn assoc_fn_hidden(src: &str, ty: &str, f: &str, same_crate: bool) -> bool {
    let masked = mask_comments_and_strings(src);
    let b = masked.as_bytes();
    let (mut seen, mut hidden) = (false, false);
    let mut i = 0usize;
    while let Some(off) = masked[i..].find("impl") {
        let at = i + off;
        i = at + 4;
        if (at > 0 && is_ident_byte(b[at - 1])) || b.get(at + 4).is_some_and(|&c| is_ident_byte(c)) {
            continue;
        }
        let Some(open) = masked[at..].find(['{', ';']).map(|o| at + o).filter(|&o| b[o] == b'{') else {
            continue;
        };
        let header = &masked[at + 4..open];
        if header.split_whitespace().any(|w| w == "for") || impl_self_name(header) != Some(ty) {
            continue;
        }
        let Some(close) = matching_brace(b, open) else {
            continue;
        };
        for vis in fn_visibilities(&masked[open + 1..close], f) {
            seen |= vis == "pub" || (same_crate && vis == "pub(crate)");
            hidden |= !(vis == "pub" || (same_crate && vis == "pub(crate)"));
        }
        i = close;
    }
    hidden && !seen
}

/// The last segment of the self type an inherent impl header (`<T> Foo<T> where …`) names.
fn impl_self_name(header: &str) -> Option<&str> {
    let h = header.trim_start();
    let h = if h.starts_with('<') {
        let mut depth = 0i32;
        let end = h.char_indices().find(|&(_, c)| {
            depth += match c {
                '<' => 1,
                '>' => -1,
                _ => 0,
            };
            depth == 0
        })?;
        &h[end.0 + 1..]
    } else {
        h
    };
    let ty = h.trim_start().split(|c: char| c == '<' || c.is_whitespace()).next()?;
    ty.rsplit("::").next().filter(|s| !s.is_empty())
}

fn matching_brace(b: &[u8], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'{' => depth += 1,
            b'}' if depth == 1 => return Some(k),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The visibilities (`""`, `pub`, `pub(crate)`, …) of the functions named `f` at the top level of an impl body.
fn fn_visibilities(body: &str, f: &str) -> Vec<String> {
    let b = body.as_bytes();
    let (mut out, mut depth, mut i) = (Vec::new(), 0i32, 0usize);
    while i < b.len() {
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'f' if depth == 0 && body[i..].starts_with("fn") && (i == 0 || !is_ident_byte(b[i - 1])) => {
                if let Some((name, end)) = next_ident_token(body, i + 2) {
                    if name.strip_prefix("r#").unwrap_or(name) == f && body[i + 2..].trim_start().starts_with(name) {
                        let start = body[..i].rfind([';', '}', '{', ']']).map_or(0, |p| p + 1);
                        let quals: String = body[start..i].split_whitespace().collect();
                        let vis = quals.find("pub").map_or(String::new(), |p| {
                            let v = &quals[p..];
                            if v[3..].starts_with('(') {
                                v[..v.find(')').map_or(v.len(), |c| c + 1)].to_string()
                            } else {
                                "pub".to_string()
                            }
                        });
                        out.push(vis);
                    }
                    i = end;
                    continue;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{assoc_fn_hidden, visible_from_root};

    #[test]
    fn a_private_associated_function_is_hidden_and_a_public_one_is_not() {
        let src = "pub struct Pair<A, B>(A, B);\nimpl<A, B> Pair<A, B> {\n    fn new(a: A, b: B) -> Self { Self(a, b) }\n    pub fn make(a: A, b: B) -> Self { Self(a, b) }\n    pub(crate) fn inner(a: A, b: B) -> Self { Self(a, b) }\n}\nimpl<A: Default, B: Default> Default for Pair<A, B> { fn default() -> Self { Self(A::default(), B::default()) } }\n";
        assert!(assoc_fn_hidden(src, "Pair", "new", true));
        assert!(!assoc_fn_hidden(src, "Pair", "make", true));
        assert!(!assoc_fn_hidden(src, "Pair", "inner", true));
        assert!(assoc_fn_hidden(src, "Pair", "inner", false));
        assert!(!assoc_fn_hidden(src, "Pair", "default", true), "a trait's function is public");
        assert!(!assoc_fn_hidden(src, "Other", "new", true));
    }

    #[test]
    fn a_crate_path_goes_through_a_reexport_past_a_private_module() {
        let root = std::env::temp_dir().join(format!("ridx_default_visible_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src/model")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "pub mod model;\nmod hidden { pub struct Deep; }\n").unwrap();
        std::fs::write(root.join("src/model.rs"), "mod tool;\npub use tool::Note;\nmod meta { pub struct Meta; }\npub mod open { pub struct Open; }\n").unwrap();
        std::fs::write(root.join("src/model/tool.rs"), "pub struct Note;\n").unwrap();
        let lib = root.join("src/lib.rs");
        assert_eq!(visible_from_root(&lib, "fx", "model::tool::Note").as_deref(), Some("crate::model::Note"));
        assert_eq!(visible_from_root(&lib, "fx", "model::open::Open").as_deref(), Some("crate::model::open::Open"));
        assert_eq!(visible_from_root(&lib, "fx", "model::meta::Meta"), None, "no visible path: withheld");
        assert_eq!(visible_from_root(&lib, "fx", "hidden::Deep").as_deref(), Some("crate::hidden::Deep"), "the crate root's private module is seen crate-wide");
        let _ = std::fs::remove_dir_all(&root);
    }
}
