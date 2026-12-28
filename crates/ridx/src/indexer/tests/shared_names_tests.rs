/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names in a file that several crates compile. Each crate can have something else for one of them, and all of these get a new name together. What only looks alike
//! in two crates is left alone.

use super::lock_indexer_test;
use super::uses_left_out_tests::{assert_renamed, assert_renamed_in, project_with};

const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n");

/// `Backend`, `Fixture` and `setup` are other items for each program.
const COMMON: &str = "pub use super::«Backend» as «Current»;
pub struct Made;
impl crate::«Fixture» for Made {
    type «Out» = u32;
    fn «run»(&self) -> u32 {
        1
    }
}
pub fn open() -> «Current» {
    let _: crate::«Backend» = super::«Backend»;
    «Current»
}
macro_rules! declare {
    ($name:ident) => {
        pub fn $name() -> u32 {
            crate::«setup»()
        }
    };
}
declare!(«lonely»);
";
const A: &str = "mod common;
pub use app::Sqlite as «Backend»;
pub trait «Fixture» {
    type «Out»;
    fn «run»(&self) -> Self::«Out»;
}
fn «setup»() -> u32 {
    1
}
#[test]
fn it() {
    let _: common::«Current» = common::open();
    let _ = common::Made.«run»() + common::«lonely»() + «setup»();
}
";
const B: &str = "mod common;
fn «setup»() -> u32 {
    2
}
pub use app::Postgres as «Backend»;
#[test]
fn it() {
    let _: common::«Current» = common::open();
    let _ = common::«lonely»() + <common::Made as «Fixture»>::«run»(&common::Made);
}
pub trait «Fixture» {
    type «Out»;
    fn «run»(&self) -> Self::«Out»;
}
";

#[test]
fn what_each_program_has_for_a_name_is_renamed_in_all() {
    let _lock = lock_indexer_test();
    let files = [("src/lib.rs", "pub struct Sqlite;\npub struct Postgres;\n"), ("tests/common/mod.rs", COMMON), ("tests/a.rs", A), ("tests/b.rs", B)];
    let Some((mut e, files)) = project_with("ridx_shared_names", &[MANIFEST], &files) else { return };
    assert_renamed(&mut e, &files, ["Backend", "Current", "Fixture", "Out", "run", "setup", "lonely"].into_iter());
}

/// `tests/it.rs` of the package and of a member: two crates of one name, with nearly one text.
const IT: &str = "pub trait «Fixture» {
    type «Out»;
    fn «amount»(&self) -> u32;
    fn «both»(&self) -> u32 {
        self.«amount»() * 2
    }
}
struct «Mine» {
    «held»: u32,
}
macro_rules! implement {
    ($t:ty) => {
        impl «Fixture» for $t {
            type «Out» = u32;
            fn «amount»(&self) -> u32 {
                self.«held» + «setup»()
            }
        }
    };
}
implement!(«Mine»);
macro_rules! ask {
    ($of:expr) => {
        $of.«amount»() + $of.«both»()
    };
}
fn «setup»() -> u32 {
    1
}
#[test]
fn it() {
    let mine = «Mine» { «held»: 1 };
    assert_eq!(ask!(mine), 6);
}
";

#[test]
fn programs_of_one_name_in_two_packages_are_two_crates() {
    let _lock = lock_indexer_test();
    let of = |package: &str| -> &'static str { IT.replace('«', &format!("«{package}.")).leak() };
    let manifests = [
        ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"member\"]\n"),
        ("member/Cargo.toml", "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ];
    let files = [("src/lib.rs", ""), ("tests/it.rs", of("app")), ("member/src/lib.rs", ""), ("member/tests/it.rs", of("member"))];
    let Some((mut e, files)) = project_with("ridx_shared_it", &manifests, &files) else { return };
    let names: Vec<String> =
        ["app", "member"].iter().flat_map(|package| ["Fixture", "Out", "amount", "both", "Mine", "held", "setup"].map(|name| format!("{package}.{name}"))).collect();
    assert_renamed(&mut e, &files, names.iter().map(String::as_str));
}

#[test]
fn a_program_called_like_the_module_that_it_takes_in() {
    let _lock = lock_indexer_test();
    let tokens =
        "#[derive(Clone)]\npub struct «Fold» {\n    «at»: usize,\n}\npub enum «Kind» {\n    One,\n}\npub fn «lex»(at: usize) -> usize {\n    «Fold» { «at»: at }.clone().«at»\n}\n";
    let files = [
        ("src/lib.rs", "mod tokens;\npub fn run() -> tokens::«Kind» {\n    tokens::«lex»(1);\n    tokens::«Kind»::One\n}\n"),
        ("src/tokens.rs", tokens),
        ("tests/tokens.rs", "#[path = \"../src/tokens.rs\"]\nmod tokens;\n#[test]\nfn it() {\n    tokens::«lex»(1);\n    let _ = tokens::«Kind»::One;\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_shared_tokens", &[MANIFEST], &files) else { return };
    assert_renamed(&mut e, &files, ["Fold", "at", "Kind", "lex"].into_iter());
}

/// `self` in the file is as wide as the name of the module in the program.
#[test]
fn a_module_that_other_crates_call_otherwise() {
    let _lock = lock_indexer_test();
    let files = [
        ("src/lib.rs", "#[path = \"util.rs\"]\npub mod «helpers»;\npub fn run() -> u32 {\n    «helpers»::text()\n}\n"),
        ("src/util.rs", "pub fn text() -> u32 {\n    self::«word»()\n}\nfn «word»() -> u32 {\n    1\n}\n"),
        ("tests/it.rs", "#[path = \"../src/util.rs\"]\nmod «util»;\n#[test]\nfn it() {\n    «util»::text();\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_shared_self", &[MANIFEST], &files) else { return };
    assert_renamed(&mut e, &files, ["helpers", "util", "word"].into_iter());
}

#[test]
fn a_type_with_a_derive_in_a_file_that_is_two_modules() {
    let _lock = lock_indexer_test();
    let files = [
        (
            "src/lib.rs",
            "#[path = \"part.rs\"]\npub mod one;\n#[path = \"part.rs\"]\npub mod two;\npub fn run() -> two::«Item» {\n    let _ = one::«Item».clone();\n    two::«Item»\n}\n",
        ),
        ("src/part.rs", "#[derive(Clone)]\npub struct «Item»;\n"),
        ("tests/it.rs", "#[path = \"../src/part.rs\"]\nmod part;\n#[test]\nfn it() {\n    let _ = part::«Item»;\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_shared_derive", &[MANIFEST], &files) else { return };
    assert_renamed(&mut e, &files, ["Item"].into_iter());
}

/// `tests/linux.rs` on another system: the index has nothing of it.
#[test]
fn a_program_that_a_condition_leaves_out() {
    let _lock = lock_indexer_test();
    let common = "pub struct «Helper» {\n    pub «size»: u32,\n}\npub fn «helper»() -> «Helper» {\n    «Helper» { «size»: 1 }\n}\n";
    let program = "mod common;\nuse common::«Helper»;\n#[test]\nfn it() {\n    let one = common::«helper»();\n    let _ = (one.size, «Helper» { «size»: 2 });\n}\n";
    let (here, there) = (program.replace("one.size", "one.«size»").leak(), format!("#![cfg(elsewhere)]\n{program}").leak());
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", here), ("tests/b.rs", there)];
    let Some((mut e, files)) = project_with("ridx_shared_elsewhere_program", &[MANIFEST], &files) else { return };
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("b.rs"), ["Helper", "helper", "size"].into_iter());
    // The type of a variable in that code is not known.
    let told = "Some places were not renamed. A `cfg` leaves that code out here, and `size` may be the same there: tests/b.rs:7.";
    assert!(!e.server.shown.is_empty() && e.server.shown.iter().all(|shown| shown == told), "{:?}", e.server.shown);
}

/// The second program has the folder of the first one by a link.
#[cfg(unix)]
#[test]
fn an_item_in_a_function_of_a_file_behind_a_link() {
    let _lock = lock_indexer_test();
    let program = "mod common;\n#[test]\nfn it() {\n    common::«outer»();\n}\n";
    let common = "pub fn «outer»() -> u32 {\n    struct «Guard»;\n    impl «Guard» {\n        fn «held»(&self) -> u32 {\n            «inside»()\n        }\n    }\n    fn «inside»() -> u32 {\n        1\n    }\n    «inside»() + «Guard».«held»()\n}\n";
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", program), ("tests/b/main.rs", program), ("tests/b/common/mod.rs", common)];
    let Some((mut e, mut files)) = project_with("ridx_shared_folder", &[MANIFEST], &files) else { return };
    let folder = files.pop().unwrap().0.parent().unwrap().to_path_buf();
    std::fs::remove_dir_all(&folder).unwrap();
    std::os::unix::fs::symlink("../common", &folder).unwrap();
    e.index_again();
    // Asked in the second program the edits are for the file by its other name.
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("main.rs"), ["outer", "Guard", "held", "inside"].into_iter());
}
