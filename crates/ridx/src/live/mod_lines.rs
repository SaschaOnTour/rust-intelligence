/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The lines of a text that declare modules in files of their own.

use ridx_format::raw_names;
use ridx_syntax::sema_fn::norm_ident;
use ridx_syntax::SyntaxKind;

use super::parsed::CachedParsed;

/// Where `text` has the name of `mod name;`. The path to it starts with the modules around the line that are written in the text.
pub(super) fn lines_of(text: &CachedParsed, path: &[&str]) -> Option<Vec<u32>> {
    let (st, (name, around)) = (text.tree(), path.split_last()?);
    let name_of = |module, name: &str| st.child(module, SyntaxKind::Name).filter(|&known| norm_ident(st.text(known)) == name);
    let modules_in = |list| st.children(list).filter(|&item| st.kind(item) == SyntaxKind::Module);
    let mut lists = vec![st.root()];
    for outer in around {
        let modules = lists.iter().flat_map(|&list| modules_in(list)).filter(|&module| name_of(module, outer).is_some());
        lists = modules.filter_map(|module| st.child(module, SyntaxKind::ItemList)).collect();
    }
    let lines = lists.iter().flat_map(|&list| modules_in(list)).filter(|&module| st.child(module, SyntaxKind::ItemList).is_none());
    let names = lines.filter_map(|module| name_of(module, name)).map(|known| st.range(known).start as u32);
    Some(names.collect()).filter(|names: &Vec<u32>| !names.is_empty())
}

/// Whether a macro is called with `mod name;` in `text`, as `cfg_if!` is.
pub(super) fn is_in_a_call(text: &CachedParsed, name: &str) -> bool {
    let st = text.tree();
    let mut calls = st.children(st.root()).filter(|&item| st.kind(item) == SyntaxKind::MacroCall);
    calls.any(|call| {
        let code: Vec<&str> = st.tokens_of(call).iter().filter(|token| !token.is_trivia()).map(|token| token.text(&text.src)).collect();
        code.windows(3).any(|line| line[0] == "mod" && raw_names::of_token(line[1]) == name && line[2] == ";")
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ridx_syntax::name_res::FileId;

    use super::super::meta::LineIndex;
    use super::*;

    #[test]
    fn a_module_has_its_line() {
        let parsed = |text: &str| CachedParsed::indexed(FileId(0), Arc::new(text.to_string()), LineIndex::new(text), None);
        for (text, line, call) in [
            ("mod made;", true, false),
            ("use a;\n    pub(crate) mod  made ;\n", true, false),
            ("#[cfg(test)] mod made;", true, false),
            ("// mod made;\n", false, false),
            ("/* mod made; */", false, false),
            ("cfg_if! { if #[cfg(unix)] { mod made; } }", false, true),
            ("cfg_if! { mod r#made /* so */ ; }", false, true),
            ("ignore! { /* mod made; */ \"mod made;\" }", false, false),
            ("mod other { mod made; }", false, false),
            ("mod made { }", false, false),
            ("use mod_made; mod other;", false, false),
        ] {
            assert_eq!((lines_of(&parsed(text), &["made"]).is_some(), is_in_a_call(&parsed(text), "made")), (line, call), "{text}");
        }
        assert_eq!((lines_of(&parsed("mod r#type;"), &["type"]), lines_of(&parsed("mod made;"), &["mad"])), (Some(vec![4]), None));
        assert_eq!(lines_of(&parsed("#[cfg(a)] mod made; mod made;"), &["made"]), Some(vec![14, 24]));
        let nested = parsed("mod a { mod b { mod made; } mod made; } mod b { mod made; }");
        for (path, at) in [(&["a", "b", "made"][..], Some(20)), (&["a", "made"], Some(32)), (&["b", "made"], Some(52)), (&["made"], None), (&["b", "a", "made"], None)] {
            assert_eq!(lines_of(&nested, path), at.map(|at| vec![at]), "{path:?}");
        }
    }
}
