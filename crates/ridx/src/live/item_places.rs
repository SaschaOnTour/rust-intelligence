/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where the text of a crate as it is now has its items.

use std::path::Path;

use ridx_syntax::name_res::{CrateDefMap, FileId, GlobalDefId, ItemDb, LocalItemData, LocalItemId, ModuleId};
use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::{NodeId, SyntaxKind, SyntaxTree};

use super::kept::is_name_at;
use super::meta::LineIndex;
use super::parsed::CachedParsed;
use super::query::LiveLocation;
use super::v5_db::RidxV5ItemDb;

/// The text that the def map `dm` has the places of, for a file of its crate, and whether that is another one than was
/// indexed.
fn text_of<'d>(db: &'d RidxV5ItemDb<'_>, dm: &CrateDefMap, file: FileId) -> Option<(&'d str, &'d LineIndex, bool)> {
    let indexed = db.src.files.get(file.0 as usize)?;
    let changed = db.changed_texts.get(&(dm.krate, file)).filter(|_| dm.is_dirty_file(file));
    Some(changed.map_or((indexed.text.as_str(), &indexed.lines, false), |c| (c.parsed.src.as_str(), &c.parsed.lines, true)))
}

/// Bytes of a file of the crate of `dm` as a place in its text: the one it has now where that has other items.
pub(super) fn place_in_file(db: &RidxV5ItemDb<'_>, dm: &CrateDefMap, file: FileId, bytes: (u32, u32)) -> Option<LiveLocation> {
    let (text, lines, changed) = text_of(db, dm, file)?;
    Some(place(db.src.ws_root.join(&db.src.files[file.0 as usize].rel_path).as_path(), text, lines, bytes, changed))
}

/// The item of the crate's text that has the number `def`: the one of the index, or the one it got for want of that.
pub(super) fn item_numbered(dm: &CrateDefMap, def: GlobalDefId) -> Option<&LocalItemData> {
    dm.items.iter().find(|it| it.file.is_some() && (it.index_def == def || (def.is_overlay() && def.index == 0x8000_0000 | it.id.0)))
}

/// Where the text of the crate declares what has the number `def`: an item, a member of an `impl` or a trait, a module.
pub(super) fn place_of_number(db: &RidxV5ItemDb<'_>, dm: &CrateDefMap, def: GlobalDefId) -> Option<LiveLocation> {
    if let Some(module) = def.new_module() {
        return place_of_module(db, dm, module);
    }
    if let Some(it) = item_numbered(dm, def).filter(|it| it.span_end > it.span_start) {
        return place_in_file(db, dm, it.file, (it.span_start, it.span_end));
    }
    let member = dm.local_impls.assoc_items.iter().find(|m| m.def == def && m.span_end > m.span_start)?;
    place_in_file(db, dm, member.file, (member.span_start, member.span_end))
}

/// Where a module is that only the text of the crate has: the start of its file, or its name where it is declared.
fn place_of_module(db: &RidxV5ItemDb<'_>, dm: &CrateDefMap, module: ModuleId) -> Option<LiveLocation> {
    let m = dm.mod_tree.modules.get(module.0 as usize)?;
    if !m.is_inline() && m.file.is_some() {
        return place_in_file(db, dm, m.file, (0, 0));
    }
    let st = ridx_syntax::parse(text_of(db, dm, m.decl_file)?.0);
    let names = (0..st.nodes.len() as u32).map(NodeId).filter(|&n| st.kind(n) == SyntaxKind::Module).filter_map(|n| st.child(n, SyntaxKind::Name));
    // The module tree may have been made from the file as it was indexed: of two modules of one name, the closer one.
    let name = names.filter(|&n| norm_ident(st.text(n)) == dm.mod_tree.name(module)).min_by_key(|&n| (st.range(n).start as u32).abs_diff(m.decl_start))?;
    let bytes = st.range(name);
    place_in_file(db, dm, m.decl_file, (bytes.start as u32, bytes.end as u32))
}

pub(super) fn place(file: &Path, text: &str, lines: &LineIndex, (start, end): (u32, u32), live: bool) -> LiveLocation {
    let ((line, col), (end_line, end_col)) = (lines.to_line_col(text, start), lines.to_line_col(text, end));
    LiveLocation { file: file.to_path_buf(), line, col, end_line, end_col, live }
}

/// Whether the item at `place` is not the one of the index that it has the number of: where that is left out, another one stands for it.
pub(super) fn is_another(db: &RidxV5ItemDb<'_>, def: GlobalDefId, place: &LiveLocation) -> bool {
    let file = db.def_file(def);
    let before = || {
        let (at, text) = (db.place_before(def, file)?, &db.src.files[file.0 as usize]);
        Some(!is_name_at(at, text.lines.to_byte(&text.text, place.line, place.col)?))
    };
    place.live && file.is_some() && db.src.path_of(file) == place.file && before().unwrap_or_default()
}

/// The bytes of the name that starts at the byte `start` of `text`.
fn name_at(text: &str, start: u32) -> Option<std::ops::Range<usize>> {
    let start = start as usize;
    let len = text.get(start..)?.find(|c: char| !(c == '_' || c == '#' || c.is_alphanumeric()));
    Some(start..len.map_or(text.len(), |len| start + len))
}

/// Where the text of the crate declares the item `local`, or the one known as `def`.
pub(super) fn place_in_text(
    db: &RidxV5ItemDb<'_>,
    dm: &CrateDefMap,
    canon: &Path,
    parsed: &CachedParsed,
    st: &SyntaxTree<'_>,
    def: GlobalDefId,
    local: LocalItemId,
) -> Option<LiveLocation> {
    // An item inside a function body is numbered by its node, or by the byte its name starts at (a variant).
    let in_body = if def.is_overlay() { def.index >> 28 } else { 0 };
    if matches!(in_body, 0x9..=0xB) {
        let number = def.index & 0x0FFF_FFFF;
        let name = if in_body == 0x9 { st.range(st.child(NodeId(number), SyntaxKind::Name)?) } else { name_at(st.src, number)? };
        return Some(place(canon, &parsed.src, &parsed.lines, (name.start as u32, name.end as u32), true));
    }
    if let Some((text, start)) = db.text_with_place(def) {
        let name = name_at(&text.parsed.src, start)?;
        return place_in_file(db, dm, text.parsed.file, (name.start as u32, name.end as u32));
    }
    if let Some(it) = dm.items.get(local.0 as usize).filter(|it| it.file.is_some() && it.span_end > it.span_start) {
        return place_in_file(db, dm, it.file, (it.span_start, it.span_end));
    }
    if def.is_some() {
        place_of_number(db, dm, def)
    } else {
        None
    }
}
