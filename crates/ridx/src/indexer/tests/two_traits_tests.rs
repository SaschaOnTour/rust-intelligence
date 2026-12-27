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
use super::uses_left_out_tests::{assert_renamed, project};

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
