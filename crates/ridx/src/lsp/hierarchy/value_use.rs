/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Function values in the call hierarchy of indexed and edited code.

use crate::overlay::macro_args::MacroArgs;
use ridx_format::{DefKind, WorkspaceIndex};
use std::collections::HashSet;

pub(crate) type Arguments = std::cell::OnceCell<MacroArgs>;

/// Skip local variables and paths that the index has only as macro expansions.
pub(super) fn indexed_functions(ws: &WorkspaceIndex, file: &str, first: u32, last: u32) -> HashSet<(u32, u32)> {
    let mut names = HashSet::new();
    for (unit, fid) in ws.resolved_reader_file_ids(file) {
        let refs = ws.readers()[unit].references_in_file(fid);
        let start = refs.partition_point(|r| r.span().start_line() < first);
        for r in refs[start..].iter().take_while(|r| r.span().start_line() <= last) {
            if !r.is_macro_expansion() && matches!(DefKind::from(r.kind), DefKind::Fn | DefKind::AssocFn) {
                names.insert((r.span().start_line(), r.span().start_col()));
            }
        }
    }
    names
}

/// A reference used as a value is the last segment of a path expression.
/// The surrounding expression may be inside a closure of the enclosing function.
pub(crate) fn is_value(tree: &ridx_syntax::SyntaxTree<'_>, at: usize, args: &Arguments) -> bool {
    use ridx_syntax::SyntaxKind as K;
    let segment = tree.covering(at);
    if tree.kind(segment) == K::TokenTree {
        // A macro's arguments have no PathExpr. Check the token itself, including nested stringify! calls.
        let Some(word) = ridx_format::raw_names::token_at(tree.src, at) else { return false };
        if word.start != at || tree.src[word.end..].trim_start().starts_with("::") && !tree.src[word.end..].trim_start().starts_with("::<") {
            return false;
        }
        let Some(arg) = args.get_or_init(|| MacroArgs::of(tree.src)).at(&word) else {
            return false;
        };
        return arg.call.is_some()
            && arg.literal.is_none()
            && arg.can_be_use(tree.src)
            && tree.ancestors(segment).find(|&p| tree.kind(p).is_item() && tree.kind(p) != K::MacroCall).is_some_and(|p| tree.kind(p) == K::Fn);
    }
    if tree.kind(segment) != K::PathSegment {
        return false;
    }
    let Some(path) = tree.parent(segment).filter(|&n| tree.kind(n) == K::Path) else {
        return false;
    };
    if tree.children(path).filter(|&n| tree.kind(n) == K::PathSegment).last() != Some(segment) {
        return false;
    }
    if !tree.parent(path).is_some_and(|p| tree.kind(p) == K::PathExpr) {
        return false;
    }
    tree.ancestors(path).find(|&n| tree.kind(n).is_item()).is_some_and(|n| tree.kind(n) == K::Fn)
}

/// A derive can put a function's reference over an unrelated token in the source.
pub(super) fn spelled(line: &str, name: &str, start: u32, end: u32) -> bool {
    if start >= end || name.is_empty() {
        return false;
    }
    let token: String = line.chars().skip(start.saturating_sub(1) as usize).take((end - start) as usize).collect();
    ridx_format::raw_names::is_token_of(&token, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_reference_over_another_token_is_no_value_use_of_the_function() {
        assert!(!spelled("Var(u32),", "serialize", 5, 8));
        assert!(!spelled("Var(u32),", "", 5, 8));
        assert!(spelled("let f=r#gen;", "gen", 7, 12));
    }
    #[test]
    fn a_function_passed_on_is_a_value_use() {
        for body in
            ["xs.iter().map(name).count();", "(name, other);", "name.after(s);", "let f = name;", "run(name::<u8>);", "let f = T::name;", "return name;", "let _=|| name(1);"]
        {
            let text = format!("fn outer() {{ {body} }}");
            assert!(is_value(&ridx_syntax::parse(&text), text.find("name").unwrap(), &Arguments::new()), "{text}");
        }
    }
    #[test]
    fn declarations_imports_and_attributes_are_not_values() {
        for text in
            ["fn outer(){use crate::name;}", "fn outer(){use a::{name,other};}", "#[derive(name)] struct S;", "fn name(){}", "const F:fn()=name;", "fn outer(){name::run();}"]
        {
            assert!(!is_value(&ridx_syntax::parse(text), text.find("name").unwrap(), &Arguments::new()), "{text}");
        }
    }
}
