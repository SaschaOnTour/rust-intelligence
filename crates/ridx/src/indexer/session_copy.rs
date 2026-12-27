/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The copy of the published index that a session of unsaved buffers works in.

use std::fs;
use std::path::Path;

/// The variant a published manifest names, only as `variants/<id>` with a plain id: an absolute path or `..` would
/// make the session's copy the published directory itself, or put it outside the session (review of ca0c1ec7).
pub(super) fn published_variant(manifest: &[u8]) -> Result<String, String> {
    let m: serde_json::Value = serde_json::from_slice(manifest).map_err(|e| format!("manifest: {e}"))?;
    let dir = m["variant_dir"].as_str().unwrap_or_default();
    let id = dir.strip_prefix("variants/").unwrap_or_default();
    let plain = !id.is_empty() && id != "." && id != ".." && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    plain.then(|| dir.to_string()).ok_or_else(|| format!("manifest names an invalid variant directory {dir:?}"))
}

/// Puts every file of `from` into `to`, never its subdirectories: a shard as a link (they are large and only ever
/// replaced, never written in place), anything else as a copy, since the driver rewrites sidecars in place and a
/// link would carry that into the published index.
pub(super) fn link_files(from: &Path, to: &Path) -> Result<(), String> {
    for entry in fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?.flatten() {
        let path = entry.path();
        if path.is_file() {
            let dest = to.join(entry.file_name());
            let is_shard = path.extension().is_some_and(|x| x == "ridx");
            if !is_shard || fs::hard_link(&path, &dest).is_err() {
                fs::copy(&path, &dest).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
    }
    Ok(())
}
