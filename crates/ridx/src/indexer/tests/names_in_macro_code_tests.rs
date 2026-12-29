/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that a macro has in its own code: a rename of what they stand for is refused, but for the code of a macro that is edited.

use super::edited_questions_tests::Edited;
use super::lock_indexer_test;
use super::macro_sources::MAKE;
use super::names_of_others_tests::WITH_MACROS;
use super::uses_left_out_tests::{assert_renamed_in, project_with};
use serde_json::json;
use std::path::Path;

#[test]
fn inherited_types_in_a_derive_split_between_files() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Base {
    type State;
}
pub trait Middle: Base {}
pub trait Child: Middle {
    fn read(state: Self::State);
}
pub trait Other {
    type State;
    fn own(state: Self::State);
}
#[derive(macros::Make)]
pub struct Row;
";
    let macros = "use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
mod child;
mod other;
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    let mut tokens: TokenStream = quote! {
        impl crate::Base for Row {
            type State = u8;
        }
        impl crate::Middle for Row {}
    }.parse().unwrap();
    tokens.extend(child::code());
    tokens.extend(other::code());
    tokens
}
";
    let child = "pub fn code() -> proc_macro::TokenStream {
    quote! {
        impl crate::Child for Row {
            fn read(_: Self::State) {}
        }
    }.parse().unwrap()
}
";
    let other = "pub fn code() -> proc_macro::TokenStream {
    quote! {
        impl crate::Other for Row {
            type State = u16;
            fn own(_: Self::State) {}
        }
    }.parse().unwrap()
}
";
    let files = [("src/lib.rs", lib), ("macros/src/lib.rs", macros), ("macros/src/child.rs", child), ("macros/src/other.rs", other)];
    let Some((mut e, paths)) = project_with("ridx_split_derive", &WITH_MACROS, &files) else { return };
    let renamed = e.renamed(&paths[0].0, "type |State;", "Data");
    assert_eq!(renamed[&paths[1].0], macros.replace("type State", "type Data"));
    assert_eq!(renamed[&paths[3].0], other);
    assert_eq!(renamed[&paths[2].0], child.replacen("Self::State", "Self::Data", 1));
}

#[test]
fn a_derive_that_only_implements_the_subtrait() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Base { type State; }
pub trait Child: Base { fn read(_: Self::State); }
#[derive(macros::Make)]
pub struct Row;
impl Base for Row { type State = u8; }
";
    let macros = "use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    quote!(impl crate::Child for Row { fn read(_: Self::State) {} }).parse().unwrap()
}
";
    let files = [("src/lib.rs", lib), ("macros/src/lib.rs", macros)];
    let Some((mut e, paths)) = project_with("ridx_subtrait_derive", &WITH_MACROS, &files) else { return };
    let renamed = e.renamed(&paths[0].0, "type |State;", "Data");
    assert_eq!(renamed[&paths[1].0], macros.replace("Self::State", "Self::Data"));
}

#[test]
fn a_derive_with_an_unattributed_projection_refuses_rename() {
    let _lock = lock_indexer_test();
    let lib = "pub trait Base {
    type State;
    fn use_it(x: Self::State);
}
#[derive(macros::Make)]
pub struct Row;
";
    let macros = "use proc_macro::TokenStream;
macro_rules! quote { ($($t:tt)*) => { stringify!($($t)*) }; }
mod fragment;
#[proc_macro_derive(Make)]
pub fn make(_: TokenStream) -> TokenStream {
    let code = quote! {
        impl crate::Base for Row {
            type State = u8;
            fn use_it(_: NAME) {}
        }
    };
    code.replace(\"NAME\", fragment::argument()).parse().unwrap()
}
";
    let fragment = "pub fn argument() -> &'static str { quote! { Self::State } }";
    let files = [("src/lib.rs", lib), ("macros/src/lib.rs", macros), ("macros/src/fragment.rs", fragment)];
    let Some((mut e, paths)) = project_with("ridx_unknown_projection", &WITH_MACROS, &files) else { return };
    let answer = e.ask("textDocument/rename", &paths[0].0, "type |State", json!({"newName":"Data"}));
    assert_eq!(answer["error"]["code"], -32803, "{answer}");
    assert!(answer["error"]["message"].as_str().unwrap().contains("writes the name"), "{answer}");
}

/// The macro is one of the workspace, and has the items of the trait in code: a rename changes them there too.
#[test]
fn a_name_in_the_code_of_a_derive_of_the_workspace() {
    let _lock = lock_indexer_test();
    let lib =
        "pub trait Draw {\n    type Unit;\n    fn draw(&self) -> usize;\n}\n#[derive(macros::Draw)]\npub struct Square;\npub fn uses(of: &Square) -> usize {\n    of.draw()\n}\n";
    let macros = "use proc_macro::TokenStream;\nmacro_rules! quote {\n    ($($code:tt)*) => { stringify!($($code)*) };\n}\n#[proc_macro_derive(Draw)]\npub fn draw(_: TokenStream) -> TokenStream {\n    let code = quote! {\n        impl crate::Draw for Square {\n            type Unit = u8;\n            fn draw(&self) -> usize {\n                1\n            }\n        }\n    };\n    code.parse().unwrap()\n}\n";
    // The derive can have another name than the trait.
    for (name, derive) in [("ridx_in_derive_of_workspace", "Draw"), ("ridx_in_other_derive", "Shape")] {
        let lib: &'static str = lib.replace("macros::Draw", &format!("macros::{derive}")).leak();
        let macros: &'static str = macros.replace("derive(Draw)", &format!("derive({derive})")).leak();
        let Some((mut e, files)) = project_with(name, &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", macros)]) else { return };
        let (file, of_macros) = (files[0].0.clone(), files[1].0.clone());
        let renamed = e.renamed(&file, "fn dr|aw", "paint");
        assert_eq!(renamed[&file], lib.replace("fn draw", "fn paint").replace("of.draw", "of.paint"));
        assert_eq!(renamed[&of_macros], macros.replace("fn draw(&self)", "fn paint(&self)"));
        let renamed = e.renamed(&file, "type Un|it", "Of");
        assert_eq!((&renamed[&file], &renamed[&of_macros]), (&lib.replace("Unit", "Of"), &macros.replace("Unit", "Of")));
    }
}

/// The macro of a crate can call one whose body is edited, and `Self` in what a macro makes is no name.
#[test]
fn a_name_in_the_body_of_a_macro_that_another_one_calls() {
    let _lock = lock_indexer_test();
    let lib = "pub trait «Paint» {
    fn «paint»(&self) -> usize;
}
pub const fn «helper»() -> usize {
    1
}
macro_rules! made {
    ($of:ident) => {
        pub struct $of;
        impl «Paint» for $of {
            fn «paint»(&self) -> usize {
                Self::all() + «helper»()
            }
        }
        impl $of {
            pub fn all() -> usize {
                let _ = Self;
                2
            }
        }
    };
}
macros::each!(made, One, Two);
pub fn uses(one: &One, two: &Two) -> usize {
    one.«paint»() + two.«paint»()
}
// `#[test]` makes a call of the function.
#[cfg(test)]
macro_rules! tested {
    ($name:ident, $count:expr) => {
        #[test]
        fn $name() {
            assert_eq!(«helper»() + 1, $count);
        }
    };
}
#[cfg(test)]
mod tests {
    use super::*;
    tested!(«first», 2);
    tested!(second, 2);
}
";
    let Some((mut e, files)) = project_with("ridx_called_by_macro", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", MAKE)]) else { return };
    assert_renamed_in(&mut e, &files, |file| !file.ends_with("macros/src/lib.rs"), ["Paint", "paint", "helper", "first"].into_iter());
}

/// One derive has the items of the trait in code that a rename changes, and that of another crate writes them from a string.
#[test]
fn a_name_that_one_of_two_derives_writes_itself() {
    let _lock = lock_indexer_test();
    let manifest = WITH_MACROS[0].1.replace("[\"macros\"]", "[\"macros\", \"others\"]") + "others = { path = \"others\" }\n";
    let of_others = WITH_MACROS[1].1.replace("macros", "others");
    let manifests = [("Cargo.toml", &*manifest), WITH_MACROS[1], ("others/Cargo.toml", &*of_others)];
    let lib = "pub trait Draw {\n    fn draw(&self) -> usize;\n}\n#[derive(macros::Draw)]\npub struct Square;\npub fn uses(of: &Square) -> usize {\n    of.draw()\n}\n";
    let made = |name: &str, code: &str| {
        let quote = "macro_rules! quote {\n    ($($code:tt)*) => { stringify!($($code)*) };\n}\n";
        format!(
            "use proc_macro::TokenStream;\n{quote}#[proc_macro_derive({name})]\npub fn of_{}(_: TokenStream) -> TokenStream {{\n    {code}.parse().unwrap()\n}}\n",
            name.to_lowercase()
        )
    };
    let in_code = made("Draw", "quote!(impl crate::Draw for Square {\n        fn draw(&self) -> usize { 1 }\n    })");
    let in_text = made("Paint", "\"impl crate::Draw for Round { fn draw(&self) -> usize { 1 } }\"");
    let both = format!("{in_code}{}", &in_text[in_text.find("#[proc_macro_derive").unwrap()..]);
    let paint = |of: &str| format!("#[derive({of}::Paint)]\npub struct Round;\n");
    // The other derive can be in the crate of the first one.
    for (name, more, in_code) in [("ridx_one_derive", String::new(), &in_code), ("ridx_two_derives", paint("others"), &in_code), ("ridx_two_in_crate", paint("macros"), &both)] {
        let lib: &'static str = format!("{lib}{more}").leak();
        let files = [("src/lib.rs", lib), ("macros/src/lib.rs", &*in_code.clone().leak()), ("others/src/lib.rs", &*in_text.clone().leak())];
        let Some((mut e, files)) = project_with(name, &manifests, &files) else { return };
        let answer = e.ask("textDocument/rename", &files[0].0, "fn dr|aw", json!({ "newName": "paint" }));
        if more.is_empty() {
            let renamed = e.after(&answer).unwrap_or_else(|| panic!("{answer}"));
            assert_eq!(renamed[&files[0].0], lib.replace("fn draw", "fn paint").replace("of.draw", "of.paint"));
            assert_eq!(renamed[&files[1].0], in_code.replace("fn draw", "fn paint"));
        } else {
            // In one crate it is not told which of the two has the string.
            let line = if name == "ridx_two_in_crate" { 4 } else { 9 };
            let expected = format!("Cannot rename 'draw': a macro that is called in line {line} of {} writes the name", files[0].0.display());
            assert_eq!(answer["error"]["message"], *expected, "{answer}");
        }
    }
}

/// Each `$name` of the macro is a field, and a method and a constant are made of it by hand.
#[test]
fn a_name_that_a_macro_writes_itself_stays() {
    let _lock = lock_indexer_test();
    let lib = "pub mod shapes {
    pub trait Draw {
        const WIDTH: usize;
        fn draw(&self) -> usize;
        fn plain(&self) -> usize {
            1
        }
    }
    pub const fn helper() -> usize {
        2
    }
    pub const fn other() -> usize {
        3
    }
    pub struct Tool {
        pub size: usize,
    }
    impl Tool {
        pub const fn mark(&self) -> usize {
            self.size
        }
        pub fn turn(&self) -> usize {
            self.size
        }
    }
    pub const fn marked() -> usize {
        4
    }
    pub trait Turn {
        fn turned(&self);
    }
    pub trait Spin {
        fn spin(&self) -> usize;
    }
    impl Spin for Tool {
        fn spin(&self) -> usize {
            self.size
        }
    }
}
#[derive(macros::Draw)]
pub struct Square;
impl shapes::Draw for u8 {
    const WIDTH: usize = shapes::other();
    fn draw(&self) -> usize {
        shapes::helper()
    }
}
#[derive(macros::Make)]
pub struct Plan {
    pub wide: u32,
}
pub fn uses(plan: &PlanBuilder) -> u32 {
    plan.with_wide() + plan.wide()
}
";
    let Some((mut e, files)) = project_with("ridx_written_by_macro", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", MAKE)]) else { return };
    let file = files[0].0.clone();
    let refused = |e: &mut Edited, mark: &str, name: &str, line: u32| {
        let answer = e.ask("textDocument/rename", &file, mark, json!({ "newName": "other_name" }));
        let expected = format!("Cannot rename '{name}': a macro that is called in line {line} of {} writes the name", file.display());
        assert_eq!(answer["error"]["message"], *expected, "{mark}: {answer}");
    };
    for (mark, name) in [("trait Dr|aw", "Draw"), ("const WI|DTH: usize;", "WIDTH"), ("fn dr|aw(&self) -> usize;", "draw"), ("fn hel|per", "helper"), ("mod sha|pes", "shapes")] {
        refused(&mut e, mark, name, 41);
    }
    // Asked where another type implements it, and what the code of the macro uses of a type.
    for (mark, name) in [
        ("fn dr|aw(&self) -> usize {", "draw"),
        ("const WI|DTH: usize = ", "WIDTH"),
        ("struct To|ol", "Tool"),
        ("pub si|ze", "size"),
        ("fn tu|rn", "turn"),
        ("fn turn|ed(&self);", "turned"),
        ("fn sp|in(&self) -> usize;", "spin"),
        ("fn sp|in(&self) -> usize {", "spin"),
    ] {
        refused(&mut e, mark, name, 41);
    }
    // The code at the name of the struct is no use of either there.
    for (mark, name) in [("fn mar|ked", "marked"), ("fn ma|rk(", "mark")] {
        refused(&mut e, mark, name, 42);
        let found = e.ask("textDocument/references", &file, mark, json!({ "context": { "includeDeclaration": false } }));
        assert_eq!(found["result"], json!([]), "{mark}: {found}");
    }
    refused(&mut e, "&Plan|Builder", "PlanBuilder", 50);
    refused(&mut e, "plan.with_|wide", "with_wide", 49);
    // A `use … as` gives this name.
    let given = format!("use shapes::Draw as Drawn;\n{lib}pub fn all(of: &dyn Drawn<>) {{}}\n");
    e.edit(&file, &given.replace("<>", ""));
    assert_eq!(e.renamed(&file, "as Dra|wn", "Shown")[&file], given.replace("<>", "").replace("Drawn", "Shown"));
    e.edit(&file, lib);
    for (mark, old) in [("fn pla|in", "plain"), ("fn oth|er", "other")] {
        assert_eq!(e.renamed(&file, mark, "kept")[&file], lib.replace(&format!("fn {old}"), "fn kept").replace(&format!("shapes::{old}"), "shapes::kept"), "{mark}");
    }
    assert!(!Path::new(&file).with_file_name("shapes.rs").exists());
    // The line is told as it is now, and a derive that is not there any more writes nothing.
    e.edit(&file, &format!("// One more line.\n{lib}").replace("#[derive(macros::Draw)]", "#[derive(Default, macros::Draw)]"));
    refused(&mut e, "fn dr|aw(&self) -> usize;", "draw", 42);
    let without = lib.replace("#[derive(macros::Draw)]\n", "");
    e.edit(&file, &without);
    assert_eq!(e.renamed(&file, "fn dr|aw(&self) -> usize;", "paint")[&file], without.replace("fn draw", "fn paint"));
}
