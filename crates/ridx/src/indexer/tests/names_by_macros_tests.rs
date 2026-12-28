/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that macros make of others: `ChannelBuilder` of `Channel`, `is_red` of `Red`. A rename changes their uses with the name that they are made of.

use super::lock_indexer_test;
use super::macro_sources::MAKE;
use super::names_of_others_tests::WITH_MACROS;
use super::uses_left_out_tests::project_with;
use serde_json::json;
use std::path::PathBuf;

/// `code` with `new` for each `«name»`. In a name that a macro makes the part of it is marked, as `«Plan»Builder`, with the form that it has there: `«dark_red:DarkRed»`
/// becomes `very_new` for `VeryNew`.
fn with_made(code: &str, name: &str, new: &str) -> String {
    let (mut text, mut rest) = (String::new(), code);
    while let Some((before, (marked, after))) = rest.split_once('«').and_then(|(before, rest)| Some((before, rest.split_once('»')?))) {
        let (written, of) = marked.split_once(':').unwrap_or((marked, marked));
        let is_form = written != of;
        let changed = if !is_form {
            new.to_string()
        } else if written.contains(char::is_uppercase) {
            "VeryNew".to_string()
        } else {
            "very_new".to_string()
        };
        text += before;
        text += if of == name { &changed } else { written };
        rest = after;
    }
    text + rest
}

/// The bytes of the places in `code` without marks where `name` is all of a name.
fn whole(code: &str, name: &str) -> Vec<usize> {
    let mark = format!("«{name}»");
    let in_name = |c: char| c.is_alphanumeric() || c == '_';
    let is_whole = |at: &usize| !code[..*at].ends_with(in_name) && !code[at + mark.len()..].starts_with(in_name);
    code.match_indices(&mark).map(|(at, _)| at).filter(is_whole).map(|at| with_made(&code[..at], "", "").len()).collect()
}

/// Renames each of `names` at all places where it stands alone, and once more with a new line on top of the files, which are open then.
fn assert_made(name: &str, files: &[(&str, &'static str)], names: &[(&str, &str)]) {
    let plain: Vec<(&str, &'static str)> = files.iter().map(|(file, code)| (*file, &*with_made(code, "", "").leak())).chain([("macros/src/lib.rs", MAKE)]).collect();
    let Some((mut e, all)) = project_with(name, &WITH_MACROS, &plain) else { return };
    let mut files: Vec<(PathBuf, String)> = all.iter().zip(files).map(|((file, _), (_, code))| (file.clone(), code.to_string())).collect();
    for _ in 0..2 {
        for (name, new) in names {
            for (file, at) in files.iter().flat_map(|(file, code)| whole(code, name).into_iter().map(move |at| (file, at))) {
                let answer = e.ask_at("textDocument/rename", file, at, json!({ "newName": new }));
                let renamed = e.after(&answer).unwrap_or_else(|| panic!("{name} at {at} of {file:?}: {answer}"));
                for (file, code) in &files {
                    let now = renamed.get(file).cloned().unwrap_or_else(|| with_made(code, "", ""));
                    assert_eq!(now, with_made(code, name, new), "{name}: {file:?}");
                }
            }
        }
        for (file, code) in &mut files {
            *code = format!("// One more line.\n{code}");
            e.edit(file, &with_made(code, "", ""));
        }
    }
}

#[test]
fn a_rename_changes_the_names_that_macros_make() {
    let _lock = lock_indexer_test();
    let lib = "pub mod user;
#[derive(macros::Make)]
pub struct «Plan» {
    pub «wide»: u32,
    pub wide_plan: u32,
}
#[derive(macros::Make)]
pub enum «Color» {
    «Red»,
    «DarkRed»,
}
#[macros::args]
pub fn «greet»(«name»: u32, loud: u32) -> u32 {
    «name» + loud
}
pub struct PlanOther;
pub fn uses(color: &«Color», plan: &«Plan») -> u32 {
    let made = «Plan»Builder::default();
    let _ = (PlanOther, color.is_«red:Red»(), color.is_«dark_red:DarkRed»());
    plan.«wide» + made.with_«wide»() + made.«wide»() + made.with_wide_plan()
}
";
    let user = "use crate::{«Color»Iter, «greet», «Greet:greet»Args, «Plan»Builder};
pub fn uses(_: «Color»Iter, plan: &«Plan»Builder) -> u32 {
    let args = «Greet:greet»Args::default();
    plan.«wide»() + args.«name»() + args.loud() + «greet»(1, 2)
}
#[cfg(any())]
pub fn left_out(plan: &«Plan»Builder) -> u32 {
    plan.with_«wide»()
}
";
    let files = [("src/lib.rs", lib), ("src/user.rs", user)];
    let names = [("Plan", "VeryNew"), ("wide", "very_new"), ("Color", "VeryNew"), ("Red", "VeryNew"), ("DarkRed", "VeryNew"), ("greet", "very_new"), ("name", "very_new")];
    assert_made("ridx_made_names", &files, &names);
}

/// A string names the builder and some of its methods: these are declared there. The last word of a name can be another one in what is made of it.
#[test]
fn a_rename_of_what_a_string_of_an_attribute_names() {
    let _lock = lock_indexer_test();
    let lib = "pub mod user;
#[derive(macros::Make)]
#[made(name = \"«Maker»\")]
pub struct Trip {
    #[made(each = \"«stop»\")]
    pub stops: u32,
    #[made(prefix = \"set\")]
    pub «far»: u32,
    pub near: u32,
}
pub fn uses(trip: &Trip) -> u32 {
    let made = «Maker»::default();
    made.set_«far»() + made.with_«far»() + made.«far»() + trip.«far» + made.with_near()
}
pub fn fails() -> u32 {
    #[derive(macros::Make)]
    pub struct «OpenError» {
        pub code: u32,
    }
    let _ = «OpenError» { code: 1 }.code;
    «Open:OpenError»Snafu::default().with_code()
}
";
    let user = "use crate::«Maker»;
pub fn uses(made: &«Maker») -> u32 {
    made.«stop»() + made.«stop»_all() + made.stops()
}
";
    let files = [("src/lib.rs", lib), ("src/user.rs", user)];
    assert_made("ridx_named_in_strings", &files, &[("Maker", "VeryNew"), ("stop", "very_new"), ("far", "very_new"), ("OpenError", "VeryNewError")]);
}

/// The lines of the names have other code since the index was made, and one with a use of a made name is gone.
#[test]
fn a_made_name_in_lines_that_were_edited() {
    let _lock = lock_indexer_test();
    let lib = "#[derive(macros::Make)]
pub struct Plan {
    pub wide: u32,
}
pub fn first() -> u32 {
    PlanBuilder::default().with_wide()
}
pub fn second() -> u32 {
    let made = PlanBuilder::default();
    made.with_wide()
}
#[macros::args]
pub fn greet(name: u32) -> u32 {
    name + GreetArgs::default().name()
}
";
    let Some((mut e, files)) = project_with("ridx_made_in_edited", &WITH_MACROS, &[("src/lib.rs", lib), ("macros/src/lib.rs", MAKE)]) else { return };
    let file = files[0].0.clone();
    let now = "#[derive(macros::Make)]
pub struct Plan { /* one */
    /* two */ pub wide: u32,
}
pub fn first() -> u32 {
    1
}
pub fn second() -> u32 {
    let one = 1; let made = PlanBuilder::default();
    one + made.with_wide()
}
#[macros::args]
pub fn greet(/* three */ name: u32) -> u32 {
    1 + name + GreetArgs::default().name()
}
";
    e.edit(&file, now);
    assert_eq!(e.renamed(&file, "struct Pl|an", "Other")[&file], now.replace("Plan", "Other"));
    assert_eq!(e.renamed(&file, "pub wi|de", "high")[&file], now.replace("wide", "high"));
    assert_eq!(e.renamed(&file, "na|me: u32", "word")[&file], now.replace("name", "word"));
    assert_eq!(e.renamed(&file, "fn gr|eet", "meet")[&file], now.replace("greet", "meet").replace("Greet", "Meet"));
    // With another thing of the name in the text it is not known which one a line names that is new.
    let more = format!("{now}pub struct Other;\nimpl Other {{\n    pub fn with_wide(&self) -> u32 {{\n        unknown().with_wide()\n    }}\n}}\n");
    e.edit(&file, &more);
    let answer = e.ask("textDocument/rename", &file, "pub wi|de", json!({ "newName": "high" }));
    assert!(answer["error"]["message"].as_str().is_some_and(|text| text.contains("Cannot tell whether `with_wide`")), "{answer}");
}
