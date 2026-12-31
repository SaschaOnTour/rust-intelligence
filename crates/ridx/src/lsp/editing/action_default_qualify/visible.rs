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

#[cfg(test)]
mod tests {
    use super::visible_from_root;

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
