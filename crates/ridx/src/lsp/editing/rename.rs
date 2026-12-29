/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Symbol rename operations, identifier validation, and linked editing ranges.

use super::ident::*;
use super::ref_span::span_covers_other_identifier;
use super::shorthand::Shorthands;
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::navigation::variable::places_in_text;
use crate::lsp::protocol::{path_to_uri, uri_to_path, PositionConverter};
use crate::overlay::OverlayManager;
use ridx_format::raw_names::is_token_of;
use ridx_format::{format_string, DefKind, WorkspaceIndex, Written};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::ops::Range;

pub use super::prepare_rename::handle_prepare_rename;
use super::prepare_rename::{get_cached_line, split_line_offsets, utf16_cols_on_line, utf16_to_char_col_in_line};

fn to_utf16_col(ov: Option<&crate::overlay::DocumentOverlay>, conv: &mut PositionConverter, file: &str, line: u32, col: u32) -> u32 {
    ov.map(|o| o.char_col_to_utf16_col(line, col)).unwrap_or_else(|| conv.char_col_to_utf16_col(file, line, col))
}

/// The bytes of the columns `from` to `to`, from 1, in the line `line`, from 0, of `text`. `start` is where the line starts, when that is known.
fn bytes_of(text: &str, start: Option<usize>, line: u32, (from, to): (u32, u32)) -> Range<usize> {
    let start = start.unwrap_or_else(|| text.split_inclusive('\n').take(line as usize).map(str::len).sum());
    let byte_of = |col: u32| text[start..].char_indices().nth(col as usize - 1).map_or(text.len(), |(byte, _)| start + byte);
    byte_of(from)..byte_of(to)
}

pub fn handle_rename(msg: &Value, workspace: Option<&WorkspaceIndex>, overlay_mgr: &OverlayManager, conv: &mut PositionConverter) -> LspResult<Value> {
    rename(msg, workspace, overlay_mgr, conv, false)
}

/// The edits of the uses of an item that a macro makes, which gets the new name from the macro.
pub(in crate::lsp) fn rename_uses_of_made(msg: &Value, workspace: Option<&WorkspaceIndex>, overlay_mgr: &OverlayManager, conv: &mut PositionConverter) -> LspResult<Value> {
    rename(msg, workspace, overlay_mgr, conv, true)
}

fn rename(msg: &Value, workspace: Option<&WorkspaceIndex>, overlay_mgr: &OverlayManager, conv: &mut PositionConverter, is_made: bool) -> LspResult<Value> {
    let new_name = msg["params"]["newName"].as_str().unwrap_or("");
    let uri = msg["params"]["textDocument"]["uri"].as_str().unwrap_or("");
    let file = uri_to_path(uri);
    let line_0based = msg["params"]["position"]["line"].as_u64().unwrap_or(0) as u32;
    let utf16_col_0based = msg["params"]["position"]["character"].as_u64().unwrap_or(0) as u32;
    let line_1based = line_0based + 1;

    let overlay_opt = overlay_mgr.get(&file);
    let mut disk_text = if overlay_opt.is_none() { conv.text_of(&file) } else { None };
    let pre = disk_text.as_deref();
    let full_text = overlay_opt.map(|o| o.text.as_str()).or(pre);
    let cur_line = full_text.and_then(|t| t.lines().nth(line_0based as usize));
    if let Some((msg, _)) = full_text.and_then(|text| super::alias_again::about_item(msg, text)) {
        return rename(&msg, workspace, overlay_mgr, conv, is_made);
    }

    let col_1based = if let Some(overlay) = overlay_opt {
        overlay.utf16_col_to_char_col(line_1based, utf16_col_0based)
    } else if let Some(line_s) = cur_line {
        utf16_to_char_col_in_line(line_s, utf16_col_0based)
    } else {
        conv.utf16_col_to_char_col(&file, line_1based, utf16_col_0based)
    };

    if let Some((text, at)) = super::rename_special::quoted_place(full_text, line_1based, col_1based) {
        if let Some(edits) = super::rename_lifetime::edits(text, at, new_name) {
            let changes = HashMap::from([(uri.to_string(), edits?)]);
            return Ok(super::rename_unindexed::build_workspace_edit_json(changes, Vec::new(), overlay_mgr));
        }
    }
    super::rename_special::check_cursor_not_keyword(&file, line_1based, col_1based, overlay_mgr, pre, "No renameable symbol found at this position")?;

    if !is_valid_rust_ident(new_name) {
        return Err(LspError::request_failed(format!("Invalid name '{new_name}': not a valid Rust identifier")));
    }

    if let Some(places) = super::alias_names::of_name_at(workspace, (&file, line_1based, col_1based), overlay_mgr, conv) {
        let edits = |ranges: Vec<Value>| ranges.into_iter().map(|range| json!({ "range": range, "newText": new_name })).collect();
        let changes = places.map_err(LspError::request_failed)?.into_iter().map(|(file, ranges)| (path_to_uri(&file), edits(ranges))).collect();
        return Ok(super::rename_unindexed::build_workspace_edit_json(changes, Vec::new(), overlay_mgr));
    }

    let mut changes_map: HashMap<String, Vec<Value>> = HashMap::new();
    let mut mod_file_rename: Vec<(String, String)> = Vec::new();

    if let Some(overlay) = overlay_opt {
        let local_refs = places_in_text(workspace, overlay, line_1based, col_1based).all;
        if !local_refs.is_empty() {
            let (text, shorthands) = (&overlay.text, Shorthands::of(&overlay.text));
            let mut edits = Vec::new();
            for (sl, sc, el, ec) in local_refs {
                let place = overlay.line_char_col_to_byte(sl, sc)..overlay.line_char_col_to_byte(el, ec);
                // `r#` is no part of a name in a format string.
                let new_name = if overlay.is_opaque(place.start) && format_string::can_have(text, &place) { new_name.trim_start_matches("r#") } else { new_name };
                let of_place = shorthands.edits(place.clone(), &text[place], DefKind::Local, new_name).into_iter();
                edits.extend(of_place.map(|(range, new_text)| json!({ "range": super::alias_again::range_of(text, &range), "newText": new_text })));
            }
            changes_map.insert(uri.to_string(), edits);
            validate_and_dedup_edits(&mut changes_map)?;
            return Ok(super::rename_unindexed::build_workspace_edit_json(changes_map, Vec::new(), overlay_mgr));
        }
    }

    if let Some(ws) = workspace {
        let is_dirty = overlay_opt.map(|o| o.is_dirty()).unwrap_or(false);
        if !is_dirty {
            let tok_is_self = cur_line.and_then(|l| extract_ident_at_col(l, col_1based)).is_some_and(|t| t == "Self");
            let mut loc_res_opt = if tok_is_self {
                if let Some(self_res) = super::rename_special::resolve_self_keyword_target(ws, &file, line_1based, col_1based, overlay_mgr, pre) {
                    let (tf, tl, tc) = self_res?;
                    ws.try_find_rename_references_at(&tf, tl, tc)
                } else {
                    ws.rename_references_at(&file, (line_1based, col_1based), is_made)
                }
            } else {
                ws.rename_references_at(&file, (line_1based, col_1based), is_made)
            };
            if loc_res_opt.is_none() {
                if let Some((tf, tl, tc)) =
                    super::detached_rename::collect_detached_rename_edits(ws, &file, line_1based, col_1based, new_name, overlay_mgr, pre, conv, &mut changes_map)
                        .map_err(|r| LspError::request_failed(r.message()))?
                {
                    loc_res_opt = ws.try_find_rename_references_at(&tf, tl, tc);
                }
            }
            if let Some(loc_res) = loc_res_opt {
                let loc_refs = loc_res.map_err(|r| LspError::request_failed(r.message()))?;
                let target_name = loc_refs.target_symbol.rsplit("::").next().unwrap_or(loc_refs.target_symbol);
                let mut file_cache: HashMap<String, (String, Vec<(usize, usize)>)> = HashMap::new();
                let mut shorthands: HashMap<String, Shorthands> = HashMap::new();
                if let Some(owned) = disk_text.take() {
                    let offs = split_line_offsets(&owned);
                    file_cache.insert(file.clone(), (owned, offs));
                }
                let decl_path = loc_refs.target_resolved_path();
                let decl_str = decl_path.to_str().unwrap_or(loc_refs.target_file);
                let mut decl_final_line = None;

                // What the body of a macro declares is among the references.
                if !loc_refs.is_declared_in_macro && !loc_refs.target_file.is_empty() && loc_refs.target_file != "external" {
                    let decl_uri = path_to_uri(decl_str);
                    let decl_ov = overlay_mgr.get(decl_str);
                    if let Some(dov) = decl_ov {
                        // A file that is gone, and with it the text that was indexed.
                        if dov.text.is_empty() {
                            return Err(LspError::declaration_moved());
                        }
                        if dov.is_dirty() && dov.imports_changed_for(target_name) {
                            return Err(LspError::request_failed("Cannot rename symbol in file with modified imports; save document first"));
                        }
                    }

                    let mapped = if let Some(dov) = decl_ov.filter(|d| d.is_dirty()) {
                        dov.map_compiled_to_live(loc_refs.target_line, loc_refs.target_col)
                            .ok_or_else(|| LspError::request_failed("Cannot map symbol position in modified file"))?
                    } else {
                        (loc_refs.target_line, loc_refs.target_col)
                    };

                    let (final_line, cols, (sc, ec)) = if let Some(dov) = decl_ov {
                        let decl_lines_ref: Vec<&str> = dov.text.lines().collect();
                        let (fl, ic) = declaration_ident_at(&decl_lines_ref, mapped, target_name, loc_refs.target_kind)
                            .ok_or_else(|| LspError::request_failed("Cannot find declaration identifier at mapped position"))?;
                        if loc_refs.target_kind == DefKind::Mod {
                            let own = super::rename_unindexed::detect_module_file_rename(decl_str, &decl_lines_ref, fl, target_name, new_name);
                            let made = || super::rename_alias_mod::moves_of_made(ws, &loc_refs, (&decl_lines_ref, (fl, ic)), new_name);
                            mod_file_rename = own.and_then(|own| if own.is_empty() { made() } else { Ok(own) }).map_err(LspError::request_failed)?;
                        }
                        let written = dov.get_ident_at(fl, ic).filter(|ident| is_token_of(ident, target_name));
                        let written = written.ok_or_else(|| LspError::request_failed(format!("Identifier at mapped location does not match '{target_name}'")))?;
                        let ec_char = ic + written.chars().count() as u32;
                        (fl, (ic, ec_char), (dov.char_col_to_utf16_col(fl, ic), dov.char_col_to_utf16_col(fl, ec_char)))
                    } else {
                        let entry = file_cache.entry(decl_str.to_string()).or_insert_with(|| {
                            let t = conv.text_of(decl_str).unwrap_or_default();
                            let offs = split_line_offsets(&t);
                            (t, offs)
                        });
                        let decl_lines_ref: Vec<&str> = entry.1.iter().map(|&(s, e)| &entry.0[s..e]).collect();
                        let (fl, ic) = declaration_ident_at(&decl_lines_ref, mapped, target_name, loc_refs.target_kind)
                            .ok_or_else(|| LspError::request_failed("Cannot find declaration identifier at mapped position"))?;
                        if loc_refs.target_kind == DefKind::Mod {
                            let own = super::rename_unindexed::detect_module_file_rename(decl_str, &decl_lines_ref, fl, target_name, new_name);
                            let made = || super::rename_alias_mod::moves_of_made(ws, &loc_refs, (&decl_lines_ref, (fl, ic)), new_name);
                            mod_file_rename = own.and_then(|own| if own.is_empty() { made() } else { Ok(own) }).map_err(LspError::request_failed)?;
                        }
                        let written = get_cached_line(entry, fl).and_then(|line| extract_ident_at_col(line, ic)).unwrap_or(target_name);
                        let ec_char = ic + written.chars().count() as u32;
                        let u16_pair = get_cached_line(entry, fl)
                            .map(|ls| utf16_cols_on_line(ls, ic, ec_char))
                            .unwrap_or_else(|| (to_utf16_col(None, conv, decl_str, fl, ic), to_utf16_col(None, conv, decl_str, fl, ec_char)));
                        (fl, (ic, ec_char), u16_pair)
                    };
                    decl_final_line = Some(final_line);
                    let sl = final_line.saturating_sub(1);
                    let edits = changes_map.entry(decl_uri).or_default();
                    if loc_refs.target_kind == DefKind::Local {
                        // `Size { w, .. }` declares it and names a field.
                        let text = decl_ov.map(|open| open.text.as_str()).or(file_cache.get(decl_str).map(|entry| entry.0.as_str())).unwrap_or_default();
                        let of_file = shorthands.entry(decl_str.to_string()).or_insert_with(|| Shorthands::of(text));
                        let name = bytes_of(text, None, sl, cols);
                        let written = of_file.edits(name.clone(), &text[name], DefKind::Local, new_name).into_iter();
                        edits.extend(written.map(|(range, new_text)| json!({ "range": super::alias_again::range_of(text, &range), "newText": new_text })));
                    } else {
                        edits.push(json!({ "range": { "start": { "line": sl, "character": sc }, "end": { "line": sl, "character": ec } }, "newText": new_name }));
                    }
                }

                // A use of it under a name that a `use … as` gives stays.
                for r in loc_refs.references.iter().filter(|r| r.written != Written::OtherName) {
                    let r_path = r.resolved_path();
                    if ws.is_external_path(&r_path) {
                        continue;
                    }
                    let r_str = r_path.to_str().unwrap_or(r.file);
                    let r_uri = path_to_uri(r_str);

                    let ref_ov = overlay_mgr.get(r_str);
                    let (mut mapped_line, mut mapped_col) = if let Some(rov) = ref_ov.filter(|o| o.is_dirty()) {
                        let pos = rov
                            .map_compiled_to_live(r.span.start_line(), r.span.start_col())
                            .ok_or_else(|| LspError::request_failed("Cannot map symbol position in modified file"))?;
                        // The reference as it stands now: its name, its path's first segment, or the trait a method
                        // comes from may be imported otherwise than when the index was built.
                        if rov.imports_changed_for(target_name) || rov.imports_changed_at(pos.0, pos.1) {
                            return Err(LspError::request_failed("Cannot rename symbol in caller file with modified imports; save document first"));
                        }
                        if let Some(local_def) = rov.find_definition_at(pos.0, pos.1) {
                            if r_str != decl_str || decl_final_line != Some(local_def.start_line) {
                                return Err(LspError::request_failed("Symbol shadowed by local definition"));
                            }
                        }
                        pos
                    } else {
                        (r.span.start_line(), r.span.start_col())
                    };

                    let cached_entry = if ref_ov.is_none() {
                        Some(file_cache.entry(r_str.to_string()).or_insert_with(|| {
                            let t = conv.text_of(r_str).unwrap_or_default();
                            let offs = split_line_offsets(&t);
                            (t, offs)
                        }))
                    } else {
                        None
                    };

                    let mut occ_name: Option<String> = if let Some(rov) = ref_ov {
                        rov.get_ident_at(mapped_line, mapped_col)
                    } else {
                        cached_entry.as_deref().and_then(|e| get_cached_line(e, mapped_line)).and_then(|line| extract_ident_at_col(line, mapped_col).map(String::from))
                    };

                    if !occ_name.as_deref().is_some_and(|written| is_token_of(written, target_name))
                        && !r.is_macro_expansion
                        && r.span.start_line() > 0
                        && (r.span.end_line() > r.span.start_line() || r.span.end_col().saturating_sub(r.span.start_col()) as usize > target_name.chars().count())
                    {
                        let lines_ref: Vec<&str> = if let Some(rov) = ref_ov {
                            rov.text.lines().collect()
                        } else if let Some(e) = cached_entry.as_deref() {
                            let max_l = (r.span.end_line().max(mapped_line) as usize).min(e.1.len());
                            e.1[..max_l].iter().map(|&(s, en)| &e.0[s..en]).collect()
                        } else {
                            Vec::new()
                        };
                        let max_line = (r.span.end_line().max(mapped_line) as usize).min(lines_ref.len());
                        // Past the span the name is another item's: the variable in `other!(name)`, a call of the macro
                        // `name` imported as `other`.
                        let lines_below = r.span.end_line() - r.span.start_line();
                        let end_col = if lines_below == 0 { mapped_col + r.span.end_col() - r.span.start_col() } else { r.span.end_col() };
                        let in_span = |at: &(u32, u32)| (mapped_line, mapped_col) <= *at && *at < (mapped_line + lines_below, end_col);
                        if let Some((dl, dc)) = find_declaration_ident_in_lines(&lines_ref[..max_line], mapped_line, target_name, r.kind).filter(in_span) {
                            mapped_line = dl;
                            mapped_col = dc;
                            occ_name = lines_ref.get(dl.saturating_sub(1) as usize).and_then(|line| extract_ident_at_col(line, dc)).map(String::from);
                        }
                    }

                    let occ_str = match occ_name {
                        Some(s) if !s.is_empty() => s,
                        _ => {
                            if r.is_macro_expansion
                                || span_covers_other_identifier(ref_ov.is_none().then_some(r_str), (r.span.start_line(), r.span.start_col(), r.span.end_line(), r.span.end_col()))
                                // A file that is gone, and with it the text that was indexed.
                                || ref_ov.is_some_and(|open| open.text.is_empty())
                            {
                                continue;
                            }
                            return Err(LspError::request_failed("Failed to locate identifier at reference position"));
                        }
                    };
                    // `{type}` in a format string is `r#type`.
                    let is_bare = r.written == Written::Name && target_name.strip_prefix("r#") == Some(occ_str.as_str());
                    if !is_token_of(&occ_str, target_name) && !is_bare {
                        continue;
                    }

                    let end_col = mapped_col + occ_str.chars().count() as u32;
                    let cached_line = cached_entry.as_deref().and_then(|e| get_cached_line(e, mapped_line));
                    // Where the index does not have the name itself, the text around it tells whether it is this one.
                    if let Some(line_str) = cached_line.filter(|_| r.written == Written::Unknown) {
                        if ![loc_refs.target_kind, r.kind].contains(&DefKind::Macro) && line_str.chars().nth(end_col.saturating_sub(1) as usize) == Some('!') {
                            continue;
                        }
                        if r_str == decl_str && matches!(loc_refs.target_kind, DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::Trait) {
                            let prefix: String = line_str.chars().take(mapped_col.saturating_sub(1) as usize).collect();
                            if let Some(before_colons) = prefix.strip_suffix("::") {
                                let seg = before_colons.rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_').next().unwrap_or("");
                                let is_in = |path: &str| path.contains(&format!("{seg}::"));
                                if !seg.is_empty()
                                    && !matches!(seg, "self" | "super" | "crate")
                                    && !is_in(loc_refs.target_path)
                                    && !loc_refs.renamed_with.iter().any(|other| is_in(other.path))
                                {
                                    continue;
                                }
                            }
                        }
                    }

                    let (sc, ec) = if let Some(line_str) = cached_line {
                        utf16_cols_on_line(line_str, mapped_col, end_col)
                    } else {
                        (to_utf16_col(ref_ov, conv, r_str, mapped_line, mapped_col), to_utf16_col(ref_ov, conv, r_str, mapped_line, end_col))
                    };
                    let sl = mapped_line.saturating_sub(1);
                    let text = cached_entry.as_deref().map(|entry| entry.0.as_str()).or(ref_ov.map(|open| open.text.as_str())).unwrap_or_default();
                    let start = cached_entry.as_deref().and_then(|entry| Some(entry.1.get(sl as usize)?.0));
                    let name = bytes_of(text, start, sl, (mapped_col, end_col));
                    let end = name.end;
                    let written = if matches!(loc_refs.target_kind, DefKind::Field | DefKind::Local) {
                        let of_file = shorthands.entry(r_str.to_string()).or_insert_with(|| Shorthands::of(text));
                        of_file.edits(name.clone(), &occ_str, loc_refs.target_kind, new_name)
                    } else {
                        vec![(name.clone(), new_name.to_string())]
                    };
                    let edits = changes_map.entry(r_uri).or_default();
                    for (range, new_text) in written {
                        let here = || json!({ "start": { "line": sl, "character": sc }, "end": { "line": sl, "character": ec } });
                        let range = if range == name { here() } else { super::alias_again::range_of(text, &range) };
                        if !edits.iter().any(|e| e["range"] == range) {
                            edits.push(json!({ "range": range, "newText": new_text }));
                        }
                    }
                    if let Some(again) = super::alias_again::named_again(text, end, target_name) {
                        edits.push(json!({ "range": super::alias_again::range_of(text, &again), "newText": new_name }));
                    }
                }

                super::rename_unindexed::expand_unindexed_cargo_target_edits(ws, &loc_refs, target_name, new_name, (overlay_mgr, conv), &mut changes_map)
                    .map_err(|r| LspError::request_failed(r.message()))?;
            }
        }
    }

    if changes_map.is_empty() {
        return Err(LspError::request_failed("No renameable symbol found at this position"));
    }

    validate_and_dedup_edits(&mut changes_map)?;
    Ok(super::rename_unindexed::build_workspace_edit_json(changes_map, mod_file_rename, overlay_mgr))
}

pub(crate) fn validate_and_dedup_edits(changes_map: &mut HashMap<String, Vec<Value>>) -> Result<(), LspError> {
    for (doc_uri, edits) in changes_map {
        edits.sort_by(|a, b| {
            let a_sl = a["range"]["start"]["line"].as_u64().unwrap_or(0);
            let b_sl = b["range"]["start"]["line"].as_u64().unwrap_or(0);
            let a_sc = a["range"]["start"]["character"].as_u64().unwrap_or(0);
            let b_sc = b["range"]["start"]["character"].as_u64().unwrap_or(0);
            (a_sl, a_sc).cmp(&(b_sl, b_sc))
        });
        let mut deduped: Vec<Value> = Vec::with_capacity(edits.len());
        for edit in edits.drain(..) {
            if let Some(prev) = deduped.last() {
                let prev_el = prev["range"]["end"]["line"].as_u64().unwrap_or(0);
                let prev_ec = prev["range"]["end"]["character"].as_u64().unwrap_or(0);
                let cur_sl = edit["range"]["start"]["line"].as_u64().unwrap_or(0);
                let cur_sc = edit["range"]["start"]["character"].as_u64().unwrap_or(0);
                if (cur_sl, cur_sc) < (prev_el, prev_ec) {
                    if prev["range"] == edit["range"] {
                        continue;
                    }
                    let doc_file = uri_to_path(doc_uri);
                    return Err(LspError::internal_error(format!("Overlapping rename edits in file: {doc_file}")));
                }
            }
            deduped.push(edit);
        }
        *edits = deduped;
    }
    Ok(())
}
