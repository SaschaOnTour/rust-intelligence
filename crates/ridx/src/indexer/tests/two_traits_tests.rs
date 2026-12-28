/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Renames of an associated type in a file with another trait that has a type of its name. The index knows of which trait the one behind `Self::` is.

use super::lock_indexer_test;
use super::uses_left_out_tests::{assert_renamed, assert_renamed_in, project, project_with};

const LIB: &str = "pub mod plain;
pub trait System { type «sys.In»; fn run(&self, input: Self::«sys.In»); }
pub trait Adapt<S: System> { type «adapt.In»; fn adapt(&self, input: Self::«adapt.In», by: &S); }
pub struct Adapter<F, S> { pub func: F, pub system: S }
impl<F: Adapt<S>, S: System> System for Adapter<F, S> {
    type «sys.In» = F::«adapt.In»;
    fn run(&self, input: Self::«sys.In») { self.func.adapt(input, &self.system) }
}
impl<F: Adapt<S>, S: System> Adapter<F, S> {
    pub fn go(&self, input: F::«adapt.In») { self.run(input) }
    pub fn other(&self, input: S::«sys.In») { self.system.run(input) }
}
pub fn both<S: System<«sys.In» = u8>, F: Adapt<S, «adapt.In» = u8>>(func: &F, system: &S) {
    system.run(1);
    func.adapt(2, system);
}
";
const PLAIN: &str = "use crate::{Adapt, System};
pub struct Plain;
impl System for Plain {
    type «sys.In» = u8;
    fn run(&self, _: u8) {}
}
impl<S: System> Adapt<S> for Plain {
    type «adapt.In» = S::«sys.In»;
    fn adapt(&self, input: <S as System>::«sys.In», by: &S) {
        by.run(input)
    }
}
";

#[test]
fn a_rename_leaves_the_type_of_another_trait() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project("ridx_two_traits", &[("src/lib.rs", LIB), ("src/plain.rs", PLAIN)]) else { return };
    assert_renamed(&mut e, &files, ["sys.In", "adapt.In"].into_iter());
}

/// The crate of the macro uses none that it writes code for.
#[test]
fn a_rename_changes_the_type_in_the_code_that_a_procedural_macro_writes() {
    let _lock = lock_indexer_test();
    let manifests = [
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"macros\"]\n\n[dependencies]\nmacros = { path = \"macros\" }\n",
        ),
        ("macros/Cargo.toml", "[package]\nname = \"macros\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\nproc-macro = true\n"),
    ];
    let macros = "use proc_macro::TokenStream;
macro_rules! quote {
    ($($code:tt)*) => { stringify!($($code)*) };
}
struct QueryParts(&'static str);
impl QueryParts {
    fn code(&self) -> String {
        let code = quote! {
            impl #path::Read for #name {
                fn read(from: &mut <Self as #path::Query>::«Fetch»<'_>) {}
            }
        };
        code.replace('#', self.0)
    }
}
#[proc_macro_derive(Read)]
pub fn read(_: TokenStream) -> TokenStream {
    let _ = QueryParts(\"\").code();
    TokenStream::new()
}
";
    let lib = "pub trait Query {
    type «Fetch»<'w>;
    fn fetch<'w>(&'w self) -> Self::«Fetch»<'w>;
}
pub trait Read: Query {
    fn read(from: &mut <Self as Query>::«Fetch»<'_>);
}
#[derive(macros::Read)]
pub struct Row(u8);
impl Query for Row {
    type «Fetch»<'w> = &'w u8;
    fn fetch<'w>(&'w self) -> Self::«Fetch»<'w> {
        &self.0
    }
}
";
    let Some((mut e, files)) = project_with("ridx_quoted_type", &manifests, &[("src/lib.rs", lib), ("macros/src/lib.rs", macros)]) else { return };
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("macros/src/lib.rs"), ["Fetch"].into_iter());
}
