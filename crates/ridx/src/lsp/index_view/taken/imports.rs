/*
 * Rust Intelligence — compiler-backed Rust code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A glob can bring the new name into a file with no edits.
use super::super::{
    edited,
    typed::{Texts, Uses},
    without_index::item_at,
    Asked, IndexView, World,
};
use super::{documents_of, uri_to_path, K};
use crate::live::LiveLocation;
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::in_threads::in_threads;
use ridx_format::{raw_names, DefKind, ResolvedDefinition};
use ridx_syntax::{use_leaves, NodeId, SyntaxTree};
use std::path::Path;

fn type_item(kind: DefKind) -> bool {
    matches!(kind, DefKind::Struct | DefKind::Enum | DefKind::Trait | DefKind::Union | DefKind::TyAlias | DefKind::Mod)
}

fn value_item(kind: DefKind) -> bool {
    matches!(kind, DefKind::Fn | DefKind::Const | DefKind::Static | DefKind::StructCtor | DefKind::VariantCtor | DefKind::Variant)
}

fn prelude(name: &str) -> bool {
    matches!(
        name,
        "String"
            | "Vec"
            | "Option"
            | "Result"
            | "Box"
            | "Copy"
            | "Clone"
            | "Default"
            | "Send"
            | "Sync"
            | "From"
            | "Into"
            | "Iterator"
            | "IntoIterator"
            | "AsRef"
            | "AsMut"
            | "Drop"
            | "PartialEq"
            | "Eq"
            | "Ord"
            | "PartialOrd"
            | "ToString"
            | "ToOwned"
            | "Sized"
            | "TryFrom"
            | "TryInto"
            | "FromIterator"
            | "Fn"
            | "FnMut"
            | "FnOnce"
            | "AsyncFn"
            | "AsyncFnMut"
            | "AsyncFnOnce"
            | "Extend"
            | "DoubleEndedIterator"
            | "ExactSizeIterator"
            | "Unpin"
            | "Some"
            | "None"
            | "Ok"
            | "Err"
    )
}

fn kind_of(texts: &Texts<'_>, found: &Found<'_>) -> DefKind {
    match found {
        Ok(def) => def.kind,
        Err(place) => texts.new_at(place.clone()).kind,
    }
}

fn is_type(texts: &Texts<'_>, found: &Found<'_>) -> bool {
    let kind = kind_of(texts, found);
    // `V {}` can be a variant that a glob brings, and has the names of types.
    type_item(kind) || kind == DefKind::Variant
}

/// Whether it can stand in an expression. Record structs have no constructor in the value namespace.
fn is_value(texts: &Texts<'_>, found: &Found<'_>) -> bool {
    let kind = kind_of(texts, found);
    if kind != DefKind::Struct {
        return value_item(kind);
    }
    let place = match found {
        Ok(def) => texts.on_kept_line(def).or_else(|| texts.place_now(def)),
        Err(place) => Some(place.clone()),
    };
    let Some(place) = place else { return false };
    let Some(src) = texts.text_now(&super::super::typed::name_of(&place.file)) else { return false };
    let t = ridx_syntax::parse(&src);
    let at = super::super::byte_of_place(&src, &place);
    t.parent(t.covering(at)).is_some_and(|n| t.kind(n) == K::Struct && !t.child(n, K::TokenTree).is_some_and(|body| t.text(body).starts_with('{')))
}

/// What a name stands for: a definition of the index, or the place where new text declares it.
type Found<'a> = Result<ResolvedDefinition<'a>, LiveLocation>;

fn is_same(texts: &Texts<'_>, one: &Found<'_>, other: &Found<'_>) -> bool {
    match (one, other) {
        (Ok(one), Ok(other)) => texts.ws.is_same_declaration(one, other),
        (Err(one), Err(other)) => one == other,
        _ => false,
    }
}

/// Resolve the value of a glob path separately. A function and a module can share a name.
fn as_value<'a>(texts: &Texts<'a>, file: &str, at: usize, path: &str) -> Option<Found<'a>> {
    let before = "\nfn r#written() { let _ = ";
    let name = before.len() + raw_names::token_at(path, path.len())?.start;
    let probe = format!("{before}{path}; }} ");
    let db = crate::lsp::navigation::live_db_for(texts.ws);
    let target = db.lock().unwrap_or_else(|e| e.into_inner()).name_targets_if_written(texts.ws, file, at as u32, &probe, &[name as u32], Some(texts.now))?.pop()??;
    texts.known_target(target).filter(|found| is_value(texts, found))
}

fn standard(texts: &Texts<'_>, def: &ResolvedDefinition<'_>) -> bool {
    let krate = def.reader_idx.and_then(|i| texts.ws.readers().get(i)).map(|reader| reader.crate_name()).or_else(|| def.path.split_once("::").map(|(name, _)| name));
    matches!(krate, Some("core" | "alloc" | "std"))
}

fn conflict(file: &str, text: &str, pos: usize, name: &str) -> LspError {
    let line = text[..pos].matches('\n').count() + 1;
    LspError::request_failed(format!("Cannot rename to {name}: the name is already taken at {file}:{line}"))
}

fn from_glob(t: &SyntaxTree<'_>, scope: NodeId, name: &str, file: &str, texts: &Texts<'_>, target: &ResolvedDefinition<'_>, root_use: bool) -> Option<usize> {
    let mut brings = Vec::new();
    let mut others = Vec::new();
    let mut types = Vec::new();
    let mut values = Vec::new();
    let value_target = value_item(target.kind);
    if !t.children(scope).any(|n| t.kind(n) == K::Use && t.text(n).contains('*')) {
        return None;
    }
    for node in t.descendants(scope) {
        let Some(owner) = t.parent(node) else { continue };
        if owner != scope && t.kind(owner) != K::BlockExpr {
            continue;
        }
        if t.kind(node) != K::Use {
            if t.child(node, K::Name).is_some_and(|n| raw_names::is_token_of(t.text(n), name)) {
                let at = t.range(node).start;
                if matches!(t.kind(node), K::Struct | K::Enum | K::Trait | K::TypeAlias | K::Union | K::Module) {
                    types.push((owner, at));
                }
                if matches!(t.kind(node), K::Fn | K::Const | K::Static) || (t.kind(node) == K::Struct && !t.child(node, K::TokenTree).is_some_and(|b| t.text(b).starts_with('{'))) {
                    values.push((owner, at));
                }
            }
            continue;
        }
        let at = t.range(node).start;
        for leaf in use_leaves(t, node) {
            // `use a::b::{self}` brings the module `b`, and no function of that name.
            let is_module = leaf.path.len() > 1 && leaf.path.last().is_some_and(|last| &t.src[last.clone()] == "self");
            let path = &leaf.path[..leaf.path.len() - usize::from(is_module)];
            let prefix = path.iter().map(|r| &t.src[r.clone()]).collect::<Vec<_>>().join("::");
            if !leaf.is_glob {
                if leaf.alias.or_else(|| path.last().cloned()).is_some_and(|r| raw_names::is_token_of(&t.src[r], name)) {
                    let ty = texts.if_written(file, at, &prefix);
                    if ty.as_ref().is_some_and(|found| is_type(texts, found)) {
                        types.push((owner, at));
                    }
                    if is_module {
                        continue;
                    }
                    if ty.is_some_and(|found| is_value(texts, &found)) || as_value(texts, file, at, &prefix).is_some() {
                        values.push((owner, at));
                    }
                }
                continue;
            }
            if owner != scope {
                continue;
            }
            let resolve = |n: &str| texts.if_written(file, at, &format!("{prefix}::{n}"));
            let original = if value_target { as_value(texts, file, at, &format!("{prefix}::{}", target.name)) } else { resolve(target.name) };
            if original.is_some_and(|def| def.is_ok_and(|def| texts.ws.is_same_declaration(&def, target))) {
                brings.push(at);
            } else {
                if let Some(def) = resolve(name) {
                    others.push((at, def));
                }
                if value_target || (t.src.contains(name) && target.kind == DefKind::Struct) {
                    if let Some(d) = as_value(texts, file, at, &format!("{prefix}::{name}")) {
                        others.push((at, d));
                    }
                }
            }
        }
    }
    if brings.is_empty() || (!prelude(name) && others.is_empty()) {
        return None;
    }
    let cond = |pos| super::conditions_around(t, pos, &Default::default());
    let apart = |a, b| super::super::setting::are_apart(&cond(a), &cond(b));
    let visible = |at, pos, value| {
        let shadows = if value { &values } else { &types };
        let blocked: Vec<_> = shadows.iter().filter(|(owner, _)| t.range(*owner).contains(&pos)).map(|&(_, s)| cond(s)).collect();
        if blocked.is_empty() {
            return !apart(at, pos);
        }
        let mut both = cond(at);
        both.extend(cond(pos));
        super::super::setting::can_be_without(&both, &blocked)
    };
    if root_use && scope == t.root() {
        for &at in &brings {
            // Two globs can supply the same name until something actually names it.
            let is_of_kind = |found: &Found<'_>| if value_target { is_value(texts, found) } else { is_type(texts, found) };
            if let Some((other, _)) = others.iter().find(|(other, found)| is_of_kind(found) && visible(at, *other, value_target)) {
                let path = format!("crate::{}", target.name);
                let original = if value_target { as_value(texts, file, at, &path) } else { texts.if_written(file, at, &path) };
                if original.is_some_and(|d| d.is_ok_and(|d| texts.ws.is_same_declaration(&d, target))) {
                    return Some(*other);
                }
            }
        }
    }
    let has_constructor = std::cell::LazyCell::new(|| is_value(texts, &Ok(target.clone())));
    raw_names::places(t.src, name).map(|word| word.start).find(|&pos| {
        let n = t.covering(pos);
        if t.kind(n) != K::PathSegment || !t.ancestors(n).take_while(|&p| t.kind(p) != K::Module).any(|p| p == scope) {
            return false;
        }
        let Some(path) = t.parent(n) else { return false };
        let parent = t.parent(path).map(|p| t.kind(p));
        if t.range(path).start != pos || !matches!(parent, Some(K::PathType | K::Path | K::TypeBound | K::RecordExpr | K::PathExpr | K::TupleStructPat | K::PathPat | K::RecordPat))
        {
            return false;
        }
        let Some(found) = texts.target_at(file, t.src, pos) else { return false };
        // `Array<COUNT>` is read as one with a type.
        let is_argument = value_target && parent == Some(K::PathType) && t.ancestors(path).nth(1).is_some_and(|n| t.kind(n) == K::TypeArg);
        let value = (is_argument || matches!(parent, Some(K::PathExpr | K::TupleStructPat | K::PathPat))) && !super::items::qualified(t, path);
        if value {
            // `Vec<UNIT>` with a struct that has a value, too.
            if is_argument && is_type(texts, &found) || !(value_target || *has_constructor) || !is_value(texts, &found) {
                return false;
            }
        } else if value_target || !is_type(texts, &found) {
            return false;
        }
        brings.iter().any(|&at| {
            visible(at, pos, value)
                && (others.iter().any(|(start, def)| !apart(*start, pos) && !apart(at, *start) && is_same(texts, def, &found))
                    || prelude(name) && found.as_ref().is_ok_and(|d| standard(texts, d)))
        })
    })
}

pub(super) fn check(view: &mut IndexView, asked: &Asked, text: &str, name: &str, answer: &serde_json::Value, world: &mut World<'_>) -> LspResult<()> {
    let Some((ws, at)) = world.mr.find_workspace_for_path(Path::new(&asked.file)).zip(asked.at) else { return Ok(()) };
    let Some(word) = raw_names::token_at(text, super::super::byte_at(text, at)) else { return Ok(()) };
    let files = edited(world.mr, world.ov);
    let texts = Texts { ws, now: world.ov, files: &files };
    let Some(Ok(target)) = item_at(asked, (at, text, word.start), &texts, true) else { return Ok(()) };
    if !(type_item(target.kind) || matches!(target.kind, DefKind::Fn | DefKind::Const | DefKind::Static)) || !raw_names::is_token_of(&text[word], target.name) {
        return Ok(());
    }
    let sources = view.sources.of(ws);
    let new = view.left_out.new_files(ws, &mut view.sources);
    // The index does not have a name of new text, nor one that only a `use a as Name` gives.
    let is_indexed = || ws.exact_symbols_by_name(name).iter().any(|s| type_item(s.kind) || value_item(s.kind));
    let is_in_new_text = || files.keys().any(|file| texts.text_now(file).is_some_and(|text| text.contains(name)));
    let is_on_disk = || {
        let all: Vec<&str> = sources.iter().map(|(file, _)| file.as_str()).chain(new.iter().map(String::as_str)).collect();
        in_threads(&all, |file| std::fs::read_to_string(file).is_ok_and(|text| text.contains(name))).contains(&true)
    };
    if !prelude(name) && !is_indexed() && !is_in_new_text() && !is_on_disk() {
        return Ok(());
    }
    let root_use = documents_of(answer).into_iter().any(|(uri, edits)| {
        let f = uri_to_path(uri);
        let Some(src) = texts.text_now(&f) else { return false };
        edits.as_array().into_iter().flatten().filter_map(|e| super::span(&e["range"])).any(|(from, _)| src[..super::super::byte_at(&src, from)].trim_end().ends_with("crate::"))
    });
    let indexed = texts.target_of(Ok(target.clone()));
    let uses = Uses { texts, name: target.name, target: &indexed };
    let mut candidates = std::collections::BTreeSet::new();
    candidates.extend(sources.iter().map(|(f, _)| f.as_str()));
    candidates.extend(files.keys().map(String::as_str));
    candidates.extend(new.iter().map(String::as_str));
    // No crate of the index has a new file, and its text tells what it can name.
    for file in candidates.into_iter().filter(|f| new.iter().any(|new| new == f) || uses.can_be_in(f)) {
        let Some(src) = texts.text_now(file) else { continue };
        if !src.contains('*') || !src.contains("use") || (!src.contains(name) && !(root_use && src.contains("pub use"))) {
            continue;
        }
        let t = ridx_syntax::parse(&src);
        for scope in t.descendants(t.root()).filter(|&n| matches!(t.kind(n), K::SourceFile | K::ItemList | K::BlockExpr)) {
            if let Some(pos) = from_glob(&t, scope, name, file, &texts, &target, root_use) {
                return Err(conflict(file, &src, pos, name));
            }
        }
    }
    Ok(())
}
