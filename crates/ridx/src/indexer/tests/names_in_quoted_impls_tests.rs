/*
 * rust-intelligence — Compiler-backed, mmap-indexed code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A type declared by an impl owns its projections, whichever spelling names the trait.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::names_of_others_tests::WITH_MACROS;
use serde_json::json;

#[test]
fn an_alias_does_not_authorize_a_partial_rename() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Base { type Item; }
use Base as Alias;
#[derive(macros::Make)]
pub struct Row;
pub struct Other;
";
    let macros = "use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    quote! {
        impl Base for Row { type Item = (); }
        impl Alias for Other { type Item = (); }
    }.parse().unwrap()
}
";
    for alias in ["Alias", "Iterator"] {
        let (lib, macros) = (lib.replace("Alias", alias), macros.replace("Alias", alias));
        let files = [WITH_MACROS[0], WITH_MACROS[1], ("src/lib.rs", &lib), ("macros/src/lib.rs", &macros)];
        let Some(mut e) = Edited::of_files("unknown_alias", &files) else { return };
        let answer = e.ask("textDocument/rename", &e.lib.clone(), "type |Item;", json!({"newName":"Data"}));
        assert_eq!(answer["error"]["code"], -32803, "{answer}");
    }
}

#[test]
fn an_interpolated_path_needs_the_written_modules() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Base { type State; }
pub mod api {
    mod inner { pub trait Child: crate::Base { fn read(_: Self::State); } }
    pub use macros::Child;
    pub use inner::*;
}
#[derive(macros::Make)]
pub struct Row;
impl Base for Row { type State = u8; }
";
    for module in ["api", "missing"] {
        let macros = r#"use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
#[proc_macro_derive(Child)]
pub fn child(_: TokenStream) -> TokenStream { TokenStream::new() }
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    quote! { impl #path::MODULE::Child for Row { fn read(_: Self::State) {} } }
        .replace('#',"").replace("path","crate").replace("missing","api").parse().unwrap()
}
"#
        .replace("MODULE", module);
        let files = [WITH_MACROS[0], WITH_MACROS[1], ("src/lib.rs", lib), ("macros/src/lib.rs", &macros)];
        let Some(mut e) = Edited::of_files("path_of_derive", &files) else { return };
        let answer = e.ask("textDocument/rename", &e.lib.clone(), "type |State;", json!({"newName":"Data"}));
        if module == "api" {
            assert_eq!(e.after(&answer).unwrap_or_else(|| panic!("{answer}"))[&e.shapes], macros.replace("Self::State", "Self::Data"));
        } else {
            assert_eq!(answer["error"]["code"], -32803, "{answer}");
        }
    }
}

#[test]
fn a_quoted_impl_owns_its_own_item() {
    let _lock = lock_indexer_test();
    let traits = "pub trait Made {
    type Item;
    fn make(&self) -> Self::Item;
}
";
    let lib = "use app_traits::Made;
#[derive(macros::Make)]
pub struct Row;
";
    let manifest = WITH_MACROS[0].1.replace("[\"macros\"]", "[\"macros\",\"traits\",\"facade\"]") + "app_traits={path='traits'}\nfacade={path='facade'}\n";
    let iterator = "
        impl ::core::iter::Iterator for Row {
            type Item = u16;
            fn next(&mut self) -> Option<Self::Item> { None }
        }
";
    let bare_iterator = iterator.replace("::core::iter::Iterator", "Iterator");
    let into_iter =
        "impl<'a> IntoIterator for &'a Row { type Item = u8; type IntoIter = std::iter::Once<Self::Item>; fn into_iter(self) -> Self::IntoIter { std::iter::once(1) } }";
    for (case, path, extra) in [
        ("full", "::app_traits::Made", ""),
        ("bare", "Made", ""),
        ("iterator", "::app_traits::Made", iterator),
        ("iter_import", "Made", bare_iterator.as_str()),
        ("intoiter", "Made", into_iter),
        ("reexported", "::facade::Made", ""),
        ("in_module", "::facade::prelude::Made", ""),
        ("from_glob", "::facade::all::Made", ""),
        ("other_name", "::facade::Shape", ""),
        ("crate_name", "::facade::inner::Made", ""),
        ("dep_absent", "Made", "#[cfg(any())] impl ::absent::Stream for Row { type Item = u16; }"),
        ("deref", "Made", "impl Deref for Row { type Target = u16; fn deref(&self) -> &Self::Target { &0 } }"),
    ] {
        let macros = "use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    quote! {
        impl PATH for Row {
            type Item = u8;
            fn make(&self) -> Self::Item { 1 }
        }
        EXTRA
    }.parse().unwrap()
}
"
        .replace("PATH", path)
        .replace("EXTRA", extra);
        let word = if case == "deref" { "Target" } else { "Item" };
        let lib = format!("use std::ops::Deref;\nmod other {{pub trait Stream {{type Item;}}}}\nuse other::Stream;\n{lib}");
        let traits = traits.replace("Item", word);
        let macros = macros.replace("Item", word);
        let files = [
            ("Cargo.toml", manifest.as_str()),
            WITH_MACROS[1],
            ("traits/Cargo.toml", "[package]\nname='app_traits'\nversion='0.1.0'\nedition='2021'\n"),
            ("traits/src/lib.rs", &traits),
            ("macros/src/lib.rs", macros.as_str()),
            ("src/lib.rs", &lib),
            ("facade/Cargo.toml", "[package]\nname='facade'\nversion='0.1.0'\nedition='2021'\n[dependencies]\napp_traits={path='../traits'}\n"),
            (
                "facade/src/lib.rs",
                "pub use app_traits::Made;\npub use app_traits::Made as Shape;\npub use app_traits as inner;\npub mod prelude { pub use app_traits::Made; }\npub mod all { pub use app_traits::*; }\n",
            ),
        ];
        let Some(mut e) = Edited::of_files(case, &files) else { return };
        let renamed = e.renamed(&e.lib.clone(), &format!("type |{word};"), "Output");
        assert_eq!(renamed[&e.shapes], macros.replacen(word, "Output", 2), "{case}");
    }
}
