/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Refuse edits that leave a macro input or an import pointing at the old name.

use super::found::{documents_of, starts};
use super::{byte_at, uri_to_path, Asked};
use crate::lsp::error::{LspError, LspResult};
use crate::lsp::navigation::declared::field_of;
use crate::lsp::position_converter::PositionConverter;
use crate::overlay::{DocumentOverlay, OverlayManager};
use ridx_format::{raw_names, DefKind, ResolvedDefinition, WorkspaceIndex};
use ridx_syntax::{NodeId, SyntaxKind as K, SyntaxTree, Token};
use serde_json::Value;
use std::collections::HashSet;

fn refusal(name: &str, file: &str, line: u32, reason: &str) -> LspError {
    LspError::request_failed(format!("Cannot rename `{name}`: {reason} in line {line} of {file}"))
}

/// A use in another target is not a declaration in this file's scope.
fn other_import(ws: &WorkspaceIndex, file: &str, def: &ResolvedDefinition<'_>) -> bool {
    let Some(reader) = def.reader_idx.filter(|_| def.kind == DefKind::Use) else { return false };
    ws.target_kind_at(reader).is_some_and(|kind| !kind.is_lib()) && !ws.resolved_reader_file_ids(file).iter().any(|&(i, _)| i == reader)
}

/// An alias can be how an expansion in a different target names this item.
/// The index records the target but not the spelling in the generated code.
fn generated_use(ws: &WorkspaceIndex, def: &ResolvedDefinition<'_>) -> Option<(String, u32)> {
    let target = ws.full_path(def);
    // The library and its test harness can both compile the definition.
    // Neither needs the re-export to refer to it, for instance in a derive.
    let own = ws.resolved_reader_file_ids(&super::typed::file_of(def));
    for (i, reader) in ws.readers().iter().enumerate() {
        if ws.is_reader_external(i) || Some(i) == def.reader_idx {
            continue;
        }
        for edge in reader.references() {
            if edge.is_macro_expansion() && edge.target_line() == def.start_line && edge.target_col() == def.start_col && reader.get_str(edge.target_path_offset()) == target {
                let span = edge.span();
                if def.reader_idx.is_some_and(|unit| ws.readers()[unit].crate_name() == reader.crate_name()) && own.contains(&(i, span.file_id())) {
                    continue;
                }
                let file = reader.get_file(span.file_id());
                let line = span.start_line();
                let root = ws.source_root_at(i).or_else(|| ws.workspace_root());
                let path = root.map(|r| ridx_format::join_resolving_overlap(r, std::path::Path::new(file)));
                if path.as_deref().is_some_and(|p| declarative_call(ws, p, line, span.start_col())) {
                    continue;
                }
                return Some((file.to_owned(), line));
            }
        }
    }
    None
}

/// The existing resolver can edit the body of a local macro_rules! definition.
/// The span can be inside another invocation, such as assert_eq!(app::make!(), 1).
fn declarative_call(ws: &WorkspaceIndex, path: &std::path::Path, line: u32, col: u32) -> bool {
    let Some(text) = std::fs::read_to_string(path).ok() else { return false };
    let Some(row) = text.lines().nth(line.saturating_sub(1) as usize) else { return false };
    let start = super::places::byte_of_col(row, col);
    let mut last = None;
    let mut bang = false;
    for t in ridx_syntax::lex(&row[start..]).into_iter().filter(|t| !t.is_trivia()) {
        match t.text(&row[start..]) {
            "!" => {
                bang = true;
                break;
            }
            ":" => continue,
            _ if t.kind == ridx_syntax::TokenKind::Ident || t.kind == ridx_syntax::TokenKind::RawIdent => last = Some(t),
            _ => return false,
        }
    }
    let Some(name) = last.filter(|_| bang) else { return false };
    let c = row[..start + name.start as usize].chars().count() as u32 + 1;
    let Some(def) = ws.find_definition_at(&path.to_string_lossy(), line, c).filter(|d| d.kind == DefKind::Macro) else { return false };
    let Some((idx, number)) = ws.number_of(&def) else { return false };
    !ws.is_reader_external(idx) && ws.readers()[idx].macro_def_for_def(number).is_some_and(|d| d.is_macro_rules())
}

fn code(tree: &SyntaxTree<'_>, id: NodeId) -> Vec<Token> {
    tree.tokens_of(id).iter().filter(|t| !t.is_trivia()).copied().collect()
}

fn module(tree: &SyntaxTree<'_>, id: NodeId) -> Option<NodeId> {
    tree.ancestors(id).find(|&node| tree.kind(node) == K::Module)
}

/// Whether the module of `node` lies in `outer` and has all its names through `use super::*`, as test modules do.
fn sees_parent(tree: &SyntaxTree<'_>, node: NodeId, outer: Option<NodeId>) -> bool {
    let Some(own) = module(tree, node) else { return false };
    let parent = tree.parent(own).and_then(|above| module(tree, above));
    let is_glob =
        |&id: &NodeId| tree.kind(id) == K::Use && module(tree, id) == Some(own) && code(tree, id).iter().map(|t| t.text(tree.src)).collect::<String>().ends_with("usesuper::*;");
    parent == outer && tree.descendants(own).any(|id| is_glob(&id))
}

/// A macro that discards all captures cannot use the name through them.
fn discards_arguments(tree: &SyntaxTree<'_>, call: NodeId) -> bool {
    let Some(path) = tree.child(call, K::Path) else { return false };
    let name = tree.text(path);
    let mut definitions = tree.descendants(tree.root()).filter(|&n| tree.kind(n) == K::MacroRules && tree.child(n, K::Name).is_some_and(|id| tree.text(id) == name));
    let Some(def) = definitions.next() else {
        return name == "stringify"
            && !tree
                .descendants(tree.root())
                .any(|id| tree.kind(id) == K::Use && tree.tokens_of(id).iter().any(|t| matches!(t.text(tree.src), "stringify" | "r#stringify" | "*")));
    };
    if tree.range(def).end > tree.range(call).start || tree.child(def, K::Attr).is_some() || !tree.parent(def).is_some_and(|scope| tree.ancestors(call).any(|id| id == scope)) {
        return false;
    }
    let arms = ridx_syntax::name_res::macro_arms(tree, def);
    definitions.next().is_none() && !arms.is_empty() && arms.iter().all(|(_, body)| body.iter().all(|t| t.text(tree.src) != "$"))
}

/// A name passed to another macro need not survive expansion as a reference.
fn unedited_argument(tree: &SyntaxTree<'_>, at: usize, name: &str, changed: &HashSet<usize>, known_value: impl Fn(u32, u32) -> bool) -> Option<usize> {
    let decl = tree.covering_of(at, K::Name)?;
    let kind = tree.kind(tree.parent(decl)?);
    let is_type = matches!(kind, K::Struct | K::Enum | K::Union | K::TypeAlias | K::Trait);
    if kind != K::MacroRules && !is_type {
        return None;
    }
    for node in tree.descendants(tree.root()).filter(|&n| tree.kind(n) == K::MacroCall) {
        let outer_macro = kind == K::MacroRules && at < tree.range(node).start && module(tree, decl).is_none_or(|outer| tree.ancestors(node).any(|id| id == outer));
        let in_scope = outer_macro
            || module(tree, node) == module(tree, decl)
            || sees_parent(tree, node, module(tree, decl))
            || changed.iter().any(|&start| tree.covering_of(start, K::Use).is_some_and(|id| module(tree, id) == module(tree, node)));
        if !in_scope {
            continue;
        }
        let Some(args) = tree.child(node, K::TokenTree) else { continue };
        let words = code(tree, args);
        if is_type {
            for part in words.windows(4) {
                if matches!(part[0].text(tree.src), "(" | "[" | "{" | ",")
                    && raw_names::is_token_of(part[1].text(tree.src), name)
                    && part[2].text(tree.src) == ":"
                    && part[3].text(tree.src) != ":"
                    && !changed.contains(&(part[1].start as usize))
                    && !discards_arguments(tree, node)
                {
                    return Some(part[1].start as usize);
                }
            }
            continue;
        }
        for part in words.windows(3) {
            let arg = part[1];
            if !matches!(part[0].text(tree.src), "(" | "[" | "{" | "," | ";")
                || !matches!(part[2].text(tree.src), ")" | "]" | "}" | "," | ";")
                || changed.contains(&(arg.start as usize))
                || !raw_names::is_token_of(arg.text(tree.src), name)
                || discards_arguments(tree, node)
            {
                continue;
            }
            let doc = DocumentOverlay::new("", "", 1, tree.src.to_owned());
            let (line, col) = doc.byte_to_char_line_col(arg.start as usize);
            if doc.find_definition_at(line, col).is_some_and(|d| d.kind == DefKind::Local) || known_value(line, col) {
                continue;
            }
            return Some(arg.start as usize);
        }
    }
    None
}

/// `build! { Target { field: Ty } }` can write both a builder field and
/// the initializer of a different field declared in Target.
fn unedited_field(tree: &SyntaxTree<'_>, at: usize, name: &str, changed: &HashSet<usize>) -> Option<usize> {
    let call = tree.covering_of(at, K::MacroCall)?;
    let args = code(tree, tree.child(call, K::TokenTree)?);
    let target = args.get(1)?.text(tree.src);
    if args.get(2)?.text(tree.src) != "{" || !args.windows(2).any(|w| w[0].start as usize == at && w[1].text(tree.src) == ":") {
        return None;
    }
    for id in tree.descendants(tree.root()).filter(|&n| tree.kind(n) == K::Struct) {
        let Some(decl) = tree.child(id, K::Name) else { continue };
        if module(tree, id) != module(tree, call) || tree.text(decl) != target {
            continue;
        }
        if let Some(field) = field_of(tree, tree.range(decl).start, name).filter(|f| !changed.contains(&f.start)) {
            return Some(field.start);
        }
    }
    None
}

pub(super) fn check(
    asked: &Asked,
    text: &str,
    item: Option<(&WorkspaceIndex, &ResolvedDefinition<'_>)>,
    answer: &Value,
    ov: &OverlayManager,
    conv: &mut PositionConverter,
) -> LspResult<()> {
    let Some(pos) = asked.at else { return Ok(()) };
    let Some(word) = raw_names::token_at(text, byte_at(text, pos)) else { return Ok(()) };
    let name = raw_names::of_token(&text[word.clone()]);
    if let Some((ws, def)) = item {
        if other_import(ws, &asked.file, def) {
            return Err(refusal(name, def.file, def.start_line, "the import belongs to a different target"));
        }
        if name == def.name && !matches!(def.kind, DefKind::Field | DefKind::Macro | DefKind::Struct | DefKind::Enum | DefKind::Union | DefKind::TyAlias | DefKind::Trait) {
            return Ok(());
        }
    }
    let origin = item.map(|(_, def)| super::typed::file_of(def));
    let alias = item.filter(|(_, d)| d.name != name);
    let mut reexport = false;
    for (uri, edits) in documents_of(answer) {
        let file = uri_to_path(uri);
        if alias.is_none() && file != asked.file && origin.as_ref() != Some(&file) {
            continue;
        }
        let disk;
        let src = if file == asked.file {
            text
        } else if let Some(doc) = ov.get(&file) {
            &doc.text
        } else {
            let Some(value) = conv.text_of(&file) else { continue };
            disk = value;
            &disk
        };
        let has_inputs = src.contains('!') && ["struct", "enum", "macro_rules", "trait", "type", "union"].iter().any(|word| src.contains(word));
        if !has_inputs && alias.is_none() {
            continue;
        }
        let mut all = HashSet::new();
        starts(edits, uri, &mut all);
        let changed: HashSet<_> = all.into_iter().map(|(_, p)| byte_at(src, p)).collect();
        let tree = std::cell::OnceCell::new();
        for &start in &changed {
            let Some(token) = raw_names::token_at(src, start) else { continue };
            if !raw_names::is_token_of(&src[token], name) {
                continue;
            }
            if alias.is_some() {
                let tree = tree.get_or_init(|| ridx_syntax::parse(src));
                if tree
                    .covering_of(start, K::Use)
                    .is_some_and(|id| tree.child(id, K::Visibility).is_some() && code(tree, id).windows(2).any(|pair| pair[0].text(src) == "as" && pair[1].start as usize == start))
                {
                    reexport = true;
                }
            }
            if !has_inputs {
                continue;
            }
            let tree = tree.get_or_init(|| ridx_syntax::parse(src));
            // A macro and a function can have the same name. At matches!(aa, _)
            // the index may know that the argument denotes the function.
            let known_value = |line, col| {
                let Some((ws, _)) = item else { return false };
                let Some((line, col)) = ov.get(&file).map_or(Some((line, col)), |doc| doc.map_live_to_compiled(line, col)) else { return false };
                ws.is_known_at(&ws.resolved_reader_file_ids(&file), (line, col), name) && ws.find_definition_at(&file, line, col).is_some_and(|d| d.kind != DefKind::Macro)
            };
            if let Some(left) = unedited_argument(tree, start, name, &changed, known_value).or_else(|| unedited_field(tree, start, name, &changed)) {
                return Err(refusal(name, &file, src[..left].matches('\n').count() as u32 + 1, "the edits may leave a macro input and its declaration out of sync"));
            }
        }
    }
    if let Some((ws, def)) = alias.filter(|_| reexport) {
        if let Some((path, line)) = generated_use(ws, def) {
            return Err(refusal(name, &path, line, "a macro expansion may use this re-export"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unedited_argument(tree: &SyntaxTree<'_>, at: usize, name: &str, changed: &HashSet<usize>) -> Option<usize> {
        super::unedited_argument(tree, at, name, changed, |_, _| false)
    }

    #[test]
    fn a_separator_or_an_imported_macro_can_still_pass_a_name() {
        for src in ["macro_rules! make { () => {} } pass!(make;);", "use dep::stringify; macro_rules! make { () => {} } stringify!(make);"] {
            let decl = src.find("make").unwrap();
            assert_eq!(unedited_argument(&ridx_syntax::parse(src), decl, "make", &HashSet::from([decl])), src.rfind("make"), "{src}");
        }
    }

    #[test]
    fn a_nested_call_can_receive_an_outer_macro() {
        let src = "mod hidden { macro_rules! pass { ($m:ident) => {} } } macro_rules! make { () => {} } mod child { pass!(make); }";
        let decl = src.find("make").unwrap();
        assert_eq!(unedited_argument(&ridx_syntax::parse(src), decl, "make", &HashSet::from([decl])), src.rfind("make"));
    }

    #[test]
    fn an_ignored_label_is_not_an_enum_use() {
        for src in ["enum Entry {} fn f() { stringify!(Entry: Bound); }", "macro_rules! ignore { ($label:ident: $t:ty) => {} } enum Entry {} ignore!(Entry: u8);"] {
            let decl = src.find("Entry").unwrap();
            assert_eq!(unedited_argument(&ridx_syntax::parse(src), decl, "Entry", &HashSet::from([decl])), None, "{src}");
        }
    }

    #[test]
    fn a_macro_as_a_later_argument_can_still_be_called() {
        let src = "macro_rules! make { () => {} } pass!(tag, make);";
        let decl = src.find("make").unwrap();
        assert_eq!(unedited_argument(&ridx_syntax::parse(src), decl, "make", &HashSet::from([decl])), src.rfind("make"));
    }

    #[test]
    fn an_unedited_type_in_a_later_argument() {
        let src = "enum /* docs */ Entry { First } require!(tag, Entry: Bound);";
        let decl = src.find("Entry").unwrap();
        let arg = src.rfind("Entry").unwrap();
        let tree = ridx_syntax::parse(src);
        assert_eq!(unedited_argument(&tree, decl, "Entry", &HashSet::from([decl])), Some(arg));
        assert_eq!(unedited_argument(&tree, decl, "Entry", &HashSet::from([decl, arg])), None);
    }
}
