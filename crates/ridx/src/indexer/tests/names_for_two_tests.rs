/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that stand for more than one thing: for a field and a variable in a pattern, for a type and a function that one `use` brings, and what an
//! `extern crate … as` calls a crate.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::uses_left_out_tests::{assert_renamed, project_with};
use serde_json::json;
use std::path::{Path, PathBuf};

const MANIFEST: (&str, &str) = ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n");
const WITH_DEP: (&str, &str) =
    ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"dep\"]\n\n[dependencies]\ndep = { path = \"dep\" }\n");
const DEP: (&str, &str) = ("dep/Cargo.toml", "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");

/// The same with the texts as they are, and with new lines on top of each file, which is open then.
fn assert_renamed_twice(e: &mut Edited, files: &[(PathBuf, String)], names: &[&str]) {
    assert_renamed(e, files, names.iter().copied());
    let files: Vec<(PathBuf, String)> = files.iter().map(|(file, code)| (file.clone(), format!("// One more line.\n{code}"))).collect();
    for (file, code) in &files {
        e.edit(file, &super::new_item_tests::with_name(code, "", ""));
    }
    assert_renamed(e, &files, names.iter().copied());
}

/// Each declares variables with the names of fields, which stay.
const PATTERNS: &str = "pub enum Shape {
    Rect { wide: u32, high: u32 },
    Dot,
}
pub struct Size {
    pub wide: u32,
    pub high: u32,
}
pub fn if_let(of: &Shape) -> u32 {
    if let Shape::Rect { «=a.wide», .. } = of {
        return *«a.wide»;
    }
    if let Some(Shape::Rect { «=b.wide», high: 0 } | Shape::Rect { «=b.wide», .. }) = Some(of) { return *«b.wide» + 1; }
    0
}
pub fn while_let(mut of: Option<Size>) -> u32 {
    while let Some(Size { «=c.wide», .. }) = of.take() { if «c.wide» > 1 { return «c.wide»; } }
    let Some(Size { «=d.wide», high: «d.high» }) = of else { return 0 };
    «d.wide» + «d.high»
}
pub fn for_each(all: Vec<Size>) -> u32 {
    let mut sum = 0;
    for Size { «=e.wide», «=e.high» } in all { sum += «e.wide» * «e.high»; }
    sum
}
pub fn of_macro(of: &Shape) -> bool {
    matches!(of, Shape::Rect { «=f.wide», .. } if *«f.wide» > 1)
}
pub fn of_closure(all: &[Size]) -> u32 {
    all.iter().map(|Size { «=g.wide», .. }| *«g.wide»).sum()
}
";

#[test]
fn a_variable_that_a_pattern_declares_by_the_name_of_a_field() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project_with("ridx_in_patterns", &[MANIFEST], &[("src/lib.rs", PATTERNS), ("src/more.rs", "")]) else { return };
    assert_renamed_twice(&mut e, &files, &["a.wide", "b.wide", "c.wide", "d.wide", "d.high", "e.wide", "e.high", "f.wide", "g.wide"]);
}

/// A pattern that names a constant looks like one that declares a variable.
#[test]
fn a_constant_that_a_pattern_names() {
    let _lock = lock_indexer_test();
    let lib = "#![allow(non_upper_case_globals)]\npub const «zero»: u8 = 0;\npub struct Size {\n    pub wide: u8,\n}\npub fn uses(of: Size) -> u8 {\n    if let Size { wide: «zero» } = of { return «zero» + 1; }\n    match of { Size { wide: «zero» } => «zero», Size { wide: «other» } => «other» }\n}\n";
    let Some((mut e, files)) = project_with("ridx_constant_in_pattern", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "")]) else { return };
    assert_renamed_twice(&mut e, &files, &["zero", "other"]);
}

/// The constant is gone, and the function has a parameter of its name now. The line that uses it is the one that was indexed.
#[test]
fn a_parameter_in_place_of_a_constant() {
    let _lock = lock_indexer_test();
    let lib = "pub const LIMIT: u8 = 0;\npub fn uses() -> u8 {\n    LIMIT\n}\n";
    let Some((mut e, files)) = project_with("ridx_parameter_for_constant", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "")]) else { return };
    let now = "#![allow(non_snake_case)]\npub fn uses(«LIMIT»: u8) -> u8 {\n    «LIMIT»\n}\n".to_string();
    e.edit(&files[0].0, &super::new_item_tests::with_name(&now, "", ""));
    assert_renamed(&mut e, &[(files[0].0.clone(), now)], ["LIMIT"].into_iter());
}

/// The same, and only the line that brought the constant is gone.
#[test]
fn a_parameter_in_place_of_a_constant_of_another_module() {
    let _lock = lock_indexer_test();
    let lib = "pub mod more;\nuse more::LIMIT;\npub fn uses() -> u8 {\n    LIMIT\n}\n";
    let Some((mut e, files)) = project_with("ridx_parameter_for_other_constant", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "pub const LIMIT: u8 = 0;\n")]) else {
        return;
    };
    let now = "#![allow(non_snake_case)]\npub mod more;\npub fn uses(«LIMIT»: u8) -> u8 {\n    «LIMIT»\n}\n".to_string();
    e.edit(&files[0].0, &super::new_item_tests::with_name(&now, "", ""));
    assert_renamed(&mut e, &[(files[0].0.clone(), now)], ["LIMIT"].into_iter());
}

/// The line of the pattern got a comment, and nothing else changed.
#[test]
fn a_constant_in_a_pattern_of_a_new_line() {
    let _lock = lock_indexer_test();
    let lib = "#![allow(non_upper_case_globals)]\npub const «zero»: u8 = 0;\npub fn uses(of: u8) -> u8 {\n    match of {\n        «zero» => {\n            «zero» + 1\n        }\n        _ => 42,\n    }\n}\n";
    let Some((mut e, files)) = project_with("ridx_constant_in_new_line", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "")]) else { return };
    let now = lib.replace("«zero» => {", "«zero» => { // the first");
    e.edit(&files[0].0, &super::new_item_tests::with_name(&now, "", ""));
    assert_renamed(&mut e, &[(files[0].0.clone(), now)], ["zero"].into_iter());
}

/// A module and a function have one name. The function can be renamed while no code needs the module by the lines that bring both.
#[test]
fn a_module_that_a_use_brings_with_a_function() {
    let _lock = lock_indexer_test();
    let lib = "pub mod again;\npub mod user;\npub mod both {\n    pub mod area {\n        pub fn size() -> u32 {\n            1\n        }\n    }\n    pub fn area() -> u32 {\n        self::area::size()\n    }\n    pub mod inner {\n        pub fn deep() -> u32 {\n            super::area::size() + super::area()\n        }\n    }\n}\npub fn one_line() -> u32 { use crate::both::area; area::size() + area() }\n";
    let again = "pub use crate::both::{area, inner};\n";
    let user = "pub fn uses() -> u32 {\n    crate::again::area::size() + crate::both::area::size()\n}\n";
    let Some((mut e, files)) = project_with("ridx_module_and_function", &[MANIFEST], &[("src/lib.rs", lib), ("src/again.rs", again), ("src/user.rs", user)]) else { return };
    let (lib_file, again_file, user_file) = (files[0].0.clone(), files[1].0.clone(), files[2].0.clone());
    let refusal = |line: u32, file: &Path| format!("Cannot rename 'area': the name in line {line} of {} stands for the module app::both::area too", file.display());
    let expected = [refusal(18, &lib_file), refusal(1, &again_file)];
    let answer = e.ask("textDocument/rename", &lib_file, "pub fn ar|ea", json!({ "newName": "sum" }));
    assert!(expected.iter().any(|expected| answer["error"]["message"] == **expected), "{answer}");
    // No longer in one line, then not in the other file, and then not in this one.
    let lib = lib.replace("use crate::both::area; area::size() + area()", "use crate::both::area; area()");
    let write = |e: &mut Edited, file: &Path, text: &str| {
        std::fs::write(file, text).unwrap();
        e.texts.insert(file.to_path_buf(), text.to_string());
        e.index_again();
    };
    write(&mut e, &lib_file, &lib);
    assert_refused(&mut e, &lib_file, "pub fn ar|ea", &expected[1]);
    write(&mut e, &user_file, &user.replace("crate::again::area::size() + ", ""));
    let more = "mod facade {\n    pub use crate::both::area;\n    pub mod area_of {\n        pub fn size() -> u32 {\n            super::area::size()\n        }\n    }\n}\n";
    write(&mut e, &lib_file, &format!("{lib}{more}"));
    assert_refused(&mut e, &lib_file, "pub fn ar|ea", &refusal(20, &lib_file));
    // By a `*`, which has no name.
    write(&mut e, &lib_file, &format!("{lib}mod facade {{\n    pub use crate::again::*;\n}}\npub fn far() -> u32 {{\n    facade::area::size()\n}}\n"));
    let answer = e.ask("textDocument/rename", &lib_file, "pub fn ar|ea", json!({ "newName": "sum" }));
    assert!(answer["error"]["message"].as_str().is_some_and(|text| text.ends_with("stands for the module app::both::area too")), "{answer}");
    write(&mut e, &lib_file, &lib);
    // The module that declares both can stand behind the use, in one line with it.
    let in_line = "use both::area;\npub fn run() -> u32 { area::size() + area() } pub mod both { pub mod area { pub fn size() -> u32 { 1 } } pub fn area() -> u32 { 0 } }\n";
    write(&mut e, &lib_file, in_line);
    assert_refused(&mut e, &lib_file, "pub fn ar|ea", &refusal(1, &lib_file));
    // In the module that declares both no line has to bring them.
    let lib = lib.replace("self::area::size()", "area::size()");
    write(&mut e, &lib_file, &lib);
    let renamed = e.renamed(&lib_file, "pub fn ar|ea", "sum");
    assert_eq!(renamed[&lib_file], lib.replace("pub fn area", "pub fn sum").replace("super::area()", "super::sum()").replace("both::area; area()", "both::sum; sum()"));
    assert_eq!(renamed[&again_file], again.replace("{area", "{sum"));
}

/// The file that declares the items uses them by the path of another module, and is not open.
#[test]
fn a_name_that_its_own_file_has_from_another_module() {
    let _lock = lock_indexer_test();
    let lib = "pub mod other;\npub mod a {\n    pub struct «Life»(pub u8);\n    pub enum «Kind» {\n        Life,\n        Other,\n    }\n    pub trait «Walk» {\n        fn walk(&self) {}\n    }\n}\npub mod b {\n    pub use crate::a::{«Kind», «Life», «Walk»};\n}\npub fn uses(of: b::«Life») -> b::«Kind» {\n    <b::«Life» as b::«Walk»>::walk(&of);\n    if of.0!=b::«Life»(1).0 { b::«Kind»::Life } else { b::«Kind»::Other }\n}\nimpl b::«Walk» for b::«Life» {}\n";
    let other = "pub fn uses(of: crate::b::«Life») -> crate::b::«Kind» {\n    <crate::b::«Life» as crate::b::«Walk»>::walk(&of);\n    crate::uses(of)\n}\n";
    let Some((mut e, files)) = project_with("ridx_from_other_module", &[MANIFEST], &[("src/lib.rs", lib), ("src/other.rs", other)]) else { return };
    assert_renamed_twice(&mut e, &files, &["Life", "Kind", "Walk"]);
}

/// The compiler takes it for no call of a macro.
#[test]
fn a_name_right_before_an_operator() {
    let _lock = lock_indexer_test();
    let lib = "pub mod other;\npub const «LIMIT»: u8 = 1;\npub struct Size {\n    pub «wide»: u8,\n}\npub fn uses(of: Size) -> bool {\n    of.«wide»!=1 || «LIMIT»!=of.«wide»\n}\n";
    let other = "pub fn uses(of: crate::Size) -> bool {\n    of.«wide»==crate::«LIMIT»\n}\n";
    let Some((mut e, files)) = project_with("ridx_before_operator", &[MANIFEST], &[("src/lib.rs", lib), ("src/other.rs", other)]) else { return };
    assert_renamed_twice(&mut e, &files, &["LIMIT", "wide"]);
}

/// Each of two tests has a type and a function that a line of the module they share brings together, and uses the function through that.
#[test]
fn a_function_that_a_shared_file_brings_with_a_type() {
    let _lock = lock_indexer_test();
    let test = "mod common;\npub mod of {\n    pub struct «Life» {\n        pub at: u8,\n    }\n    #[allow(non_snake_case)]\n    pub fn «Life»() -> u8 {\n        1\n    }\n}\n#[test]\nfn it() {\n    assert_eq!(common::at(of::«Life» { at: 1 }), common::«Life»());\n}\n";
    let common = "pub use crate::of::«Life»;\npub fn at(of: «Life») -> u8 {\n    of.at\n}\n";
    let files = [("src/lib.rs", ""), ("tests/common/mod.rs", common), ("tests/a.rs", test), ("tests/b.rs", test)];
    let Some((mut e, files)) = project_with("ridx_brought_in_shared", &[MANIFEST], &files) else { return };
    assert_renamed_twice(&mut e, &files, &["Life"]);
}

/// The line behind the call has a function too, and the name.
#[test]
fn a_function_that_a_macro_declares_above_a_line_with_its_name() {
    let _lock = lock_indexer_test();
    let lib =
        "macro_rules! made {\n    ($name:ident) => {\n        pub fn $name() -> u32 {\n            1\n        }\n    };\n}\nmade!(«first»);\npub fn uses() -> u32 { «first»() }\n";
    let Some((mut e, files)) = project_with("ridx_made_above", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "")]) else { return };
    assert_renamed_twice(&mut e, &files, &["first"]);
}

#[test]
fn a_crate_that_a_line_gives_a_name() {
    let _lock = lock_indexer_test();
    let lib = "extern crate dep as «other»;\npub mod sub;\npub mod more {\n    pub fn go() -> u32 {\n        «other»::go()\n    }\n    #[cfg(any())]\n    pub fn left_out() -> u32 {\n        «other»::go()\n    }\n}\n";
    let sub = "pub fn go() -> u32 {\n    «other»::go() + crate::«other»::inner::deep()\n}\npub fn own() -> u32 {\n    use dep as «own.other»;\n    «own.other»::go()\n}\n";
    let test = "extern crate dep as «NAME.other»;\n#[test]\nfn it() {\n    assert!(«NAME.other»::go() > 0);\n}\n";
    let of = |name: &str| -> &'static str { test.replace("NAME", name).leak() };
    let files = [
        ("src/lib.rs", lib),
        ("src/sub.rs", sub),
        ("tests/a.rs", of("a")),
        ("tests/b.rs", of("b")),
        ("dep/src/lib.rs", "pub mod inner {\n    pub fn deep() -> u32 {\n        2\n    }\n}\npub fn go() -> u32 {\n    1\n}\n"),
    ];
    let Some((mut e, files)) = project_with("ridx_crate_as", &[WITH_DEP, DEP], &files) else { return };
    assert_renamed_twice(&mut e, &files, &["other", "own.other", "a.other", "b.other"]);
}

/// Two modules have one name for two crates, and `Cargo.toml` calls one of these otherwise than it calls itself.
#[test]
fn two_crates_by_one_name() {
    let _lock = lock_indexer_test();
    let manifests = [
        ("Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"dep\", \"more\"]\n\n[dependencies]\ndep = { path = \"dep\" }\nother = { path = \"more\", package = \"more\" }\n"),
        DEP,
        ("more/Cargo.toml", "[package]\nname = \"more\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    ];
    let lib = "pub mod first {\n    extern crate dep as «a.short»;\n    pub fn go() {\n        «a.short»::go()\n    }\n}\npub mod second {\n    extern crate other as «b.short»;\n    pub fn go() {\n        self::«b.short»::go()\n    }\n}\n";
    let files = [("src/lib.rs", lib), ("dep/src/lib.rs", "pub fn go() {}\n"), ("more/src/lib.rs", "pub fn go() {}\n")];
    let Some((mut e, files)) = project_with("ridx_two_crates", &manifests, &files) else { return };
    assert_renamed_twice(&mut e, &files, &["a.short", "b.short"]);
}

/// The body of a macro alone has the name.
#[test]
fn a_crate_that_only_a_macro_names() {
    let _lock = lock_indexer_test();
    let lib = "pub extern crate dep as «other»;\n#[macro_use]\nmod macros;\npub fn uses() {\n    go!()\n}\n";
    let macros = "#[macro_export]\nmacro_rules! go {\n    () => {\n        $crate::«other»::go()\n    };\n}\n";
    let Some((mut e, files)) = project_with("ridx_crate_in_macro", &[WITH_DEP, DEP], &[("src/lib.rs", lib), ("src/macros.rs", macros), ("dep/src/lib.rs", "pub fn go() {}\n")])
    else {
        return;
    };
    assert_renamed_twice(&mut e, &files, &["other"]);
}

#[test]
fn a_crate_by_its_own_name_stays() {
    let _lock = lock_indexer_test();
    let lib = "extern crate dep;\npub fn go() -> u32 {\n    dep::go()\n}\n";
    let Some((mut e, files)) = project_with("ridx_crate_itself", &[WITH_DEP, DEP], &[("src/lib.rs", lib), ("dep/src/lib.rs", "pub fn go() -> u32 {\n    1\n}\n")]) else { return };
    for mark in ["crate d|ep", "    d|ep::go"] {
        assert_refused(&mut e, &files[0].0, mark, "Cannot rename crate 'dep': its name comes from Cargo.toml");
    }
}

fn assert_refused(e: &mut Edited, file: &Path, mark: &str, expected: &str) {
    for method in ["rename", "prepareRename"] {
        let answer = e.ask(&format!("textDocument/{method}"), file, mark, json!({ "newName": "other" }));
        assert_eq!(answer["error"]["message"], expected, "{method} at {mark}: {answer}");
    }
}

/// `Life` is one name for a struct and a function, as in the crate `syn`, and `Pair` for those of two modules.
const BROUGHT: &str = "mod life {
    pub struct «Life» {
        pub of: u32,
    }
    #[allow(non_snake_case)]
    pub fn «Life»(_: u8) -> u32 {
        1
    }
}
pub use life::«Life»;
pub fn lives() -> «Life» {
    «Life» { of: «Life»(1) }
}
mod one {
    pub struct «Pair» {
        pub of: u32,
    }
}
mod two {
    #[allow(non_snake_case)]
    pub fn «Pair»(of: u32) -> crate::one::«Pair» {
        crate::one::«Pair» { of }
    }
}
mod both {
    pub use crate::one::«Pair»;
    pub use crate::two::«Pair»;
}
pub fn pairs() -> both::«Pair» {
    use both::«Pair»;
    «Pair»(1)
}
mod three {
    pub struct «Pair» {
        pub more: u32,
    }
}
mod again {
    pub use crate::three::«Pair»;
    pub use crate::two::«Pair»;
}
pub fn more() -> u32 {
    use again::«Pair»;
    «Pair» { more: «Pair»(1).of }.more
}
";

#[test]
fn all_that_one_use_brings_is_renamed_together() {
    let _lock = lock_indexer_test();
    let Some((mut e, files)) = project_with("ridx_brought", &[MANIFEST], &[("src/lib.rs", BROUGHT), ("src/more.rs", "")]) else { return };
    assert_renamed_twice(&mut e, &files, &["Life", "Pair"]);
}

#[test]
fn a_module_that_a_use_brings_with_a_function_stays() {
    let _lock = lock_indexer_test();
    let lib = "mod outer {\n    pub mod area {\n        pub fn size() -> u32 {\n            1\n        }\n    }\n    pub fn area() -> u32 {\n        2\n    }\n}\nuse outer::area;\npub fn uses() -> u32 {\n    area::size() + area()\n}\n";
    let Some((mut e, files)) = project_with("ridx_module_and_fn", &[MANIFEST], &[("src/lib.rs", lib), ("src/more.rs", "")]) else { return };
    let file = files[0].0.clone();
    for (mark, other) in [("pub mod ar|ea", "function"), ("pub fn ar|ea", "module"), ("+ ar|ea()", "module")] {
        assert_refused(&mut e, &file, mark, &format!("Cannot rename 'area': the name in line 11 of {} stands for the {other} app::outer::area too", file.display()));
    }
    // Without the `use` each has its own places.
    let lib = lib.replace("use outer::area;\n", "").replace("    area::size() + area()", "    outer::area::size() + outer::area()");
    std::fs::write(&file, &lib).unwrap();
    e.texts.insert(file.clone(), lib.clone());
    e.index_again();
    assert_eq!(e.renamed(&file, "pub fn ar|ea", "sum")[&file], lib.replace("fn area", "fn sum").replace("outer::area()", "outer::sum()"));
}

/// The macro is one of a dependency, and it is used by the name that the `use` gives.
#[test]
fn a_function_that_a_use_brings_with_what_is_not_ours_stays() {
    let _lock = lock_indexer_test();
    let lib = "mod both {\n    pub use dep::info;\n    pub fn info() -> u32 {\n        1\n    }\n}\npub fn uses() -> u32 {\n    both::info()\n}\npub mod again {\n    use crate::both::info;\n    pub fn uses() -> u32 {\n        info() + info!()\n    }\n    pub fn more() -> u32 {\n        dep::\n            info!()\n    }\n}\n";
    let dep = "#[macro_export]\nmacro_rules! info {\n    () => {\n        1\n    };\n}\n";
    let manifests = [
        (
            "Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n\n[dependencies]\ndep = { path = \"../.cargo/registry/src/index/dep\" }\n",
        ),
        ("../.cargo/registry/src/index/dep/Cargo.toml", DEP.1),
    ];
    let Some((mut e, files)) = project_with("ridx_brought_with_dep", &manifests, &[("src/lib.rs", lib), ("../.cargo/registry/src/index/dep/src/lib.rs", dep)]) else { return };
    let file = files[0].0.clone();
    for mark in ["pub fn in|fo", "both::in|fo()"] {
        assert_refused(&mut e, &file, mark, &format!("Cannot rename 'info': the name in line 11 of {} stands for the macro dep::info too", file.display()));
    }
    // Nothing needs the macro there any more.
    let lib = lib.replace(" + info!()", "");
    std::fs::write(&file, &lib).unwrap();
    e.texts.insert(file.clone(), lib.clone());
    e.index_again();
    assert_eq!(e.renamed(&file, "pub fn in|fo", "note")[&file], lib.replace("fn info", "fn note").replace("both::info", "both::note").replace("  info()", "  note()"));
}

/// The module has the path that the exported macro has too, and the body of the macro has the name that a `use` gives.
#[test]
fn a_macro_and_its_module_have_one_name() {
    let _lock = lock_indexer_test();
    let lib = "mod inner {\n    pub mod more {\n        pub fn deep() -> u32 {\n            2\n        }\n    }\n}\n#[macro_use]\nmod quoted;\npub mod export {\n    pub use crate::inner::more as «folder»;\n    pub use crate::quoted::parse as «given.quoted»;\n}\npub fn uses() -> u32 {\n    «quoted»!(1) + export::«given.quoted»(2)\n}\n";
    let macros = "#[macro_export]\nmacro_rules! «quoted» {\n    ($e:expr) => {\n        $crate::export::«given.quoted»($e) + $crate::export::«folder»::deep()\n    };\n}\npub fn parse(of: u32) -> u32 {\n    of\n}\n";
    let files = [("src/lib.rs", lib), ("src/quoted.rs", macros), ("tests/a.rs", "#[test]\nfn it() {\n    assert_eq!(app::«quoted»!(1), 3);\n}\n")];
    let Some((mut e, files)) = project_with("ridx_macro_and_module", &[MANIFEST], &files) else { return };
    assert_renamed_twice(&mut e, &files, &["quoted", "given.quoted", "folder"]);
}
