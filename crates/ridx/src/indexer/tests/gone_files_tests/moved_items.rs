/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Navigation and rename while the index still points to a previous file.

use super::*;

/// Where an item went is known from the texts of now, before an index has it.
#[test]
fn an_item_did_not_move_to_a_file_that_is_gone() {
    let _lock = lock_indexer_test();
    let (lib, item) = ("pub mod a;\npub mod b;\npub fn f() { let _ = crate::a::Item; }\n", "pub struct Item;\n");
    let Some(project) = Project::with("ridx_gone_item", &[("src/lib.rs", lib), ("src/a.rs", item), ("src/b.rs", "")]) else { return };
    write(&project.root, "src/a.rs", "");
    write(&project.root, "src/b.rs", item);
    let mut server = Server::start(&project.root);
    ["src/a.rs", "src/b.rs"].iter().for_each(|file| _ = server.open(&project.root.join(file)));
    server.open_with(&project.root.join("src/lib.rs"), &lib.replace("a::Item", "b::Item"));
    let files = |server: &mut Server, file: &str, at: (u32, u32)| -> Vec<String> {
        let found = project.ask(server, "references", file, at);
        found.as_array().into_iter().flatten().map(|found| project.place(&found["uri"], &found["range"])).collect()
    };
    let (in_lib, at_b) = ((2, 32), "src/b.rs:0".to_string());
    assert!(files(&mut server, "src/lib.rs", in_lib).contains(&at_b));
    std::fs::remove_file(project.root.join("src/b.rs")).unwrap();
    assert!(!files(&mut server, "src/lib.rs", in_lib).contains(&at_b));
    // The client has the document. An answer about it leaves nothing for the next one.
    assert!(files(&mut server, "src/b.rs", (0, 12)).contains(&at_b));
    assert!(!files(&mut server, "src/lib.rs", in_lib).contains(&at_b));
    write(&project.root, "src/b.rs", item);
    assert!(files(&mut server, "src/lib.rs", in_lib).contains(&at_b));

    // One that is asked for the first time while the file is away knows it the same once it is back.
    let mut late = Server::start(&project.root);
    ["src/a.rs", "src/b.rs"].iter().for_each(|file| _ = late.open(&project.root.join(file)));
    late.open_with(&project.root.join("src/lib.rs"), &lib.replace("a::Item", "b::Item"));
    std::fs::remove_file(project.root.join("src/b.rs")).unwrap();
    assert!(!files(&mut late, "src/lib.rs", in_lib).contains(&at_b));
    write(&project.root, "src/b.rs", item);
    for server in [&mut server, &mut late] {
        let answer = project.answer(server, "rename", "src/lib.rs", in_lib);
        assert_eq!(answer["error"]["code"], -32801, "{answer}");
    }
}

#[test]
fn a_definition_is_found_in_the_file_that_a_module_has_now() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\n\npub fn target() -> u8 {\n    caller::call()\n}\n";
    let Some(project) = Project::with("ridx_gone_definition", &[("src/lib.rs", lib), ("src/caller.rs", CALLER)]) else { return };
    let mut open = Server::start(&project.root);
    ["src/lib.rs", "src/caller.rs"].iter().for_each(|file| _ = open.open(&project.root.join(file)));
    let mut closed = Server::start(&project.root);
    let mut edited = Server::start(&project.root);
    edited.open_with(&project.root.join("src/lib.rs"), &lib.replace("\n\npub", "\n// Mine.\npub"));
    let mut found = |method: &str, at: (u32, u32)| {
        [&mut open, &mut closed, &mut edited].map(|server| {
            let found = project.ask(server, method, "src/lib.rs", at);
            if found.is_null() {
                "nothing".to_string()
            } else {
                project.place(&found["uri"], &found["range"])
            }
        })
    };
    let (the_mod, the_call) = ((0, 10), (3, 14));
    assert_eq!(found("definition", the_call), ["src/caller.rs:0"; 3]);
    project.move_caller();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    for method in ["definition", "declaration"] {
        assert_eq!(found(method, the_call), ["src/caller/mod.rs:0"; 3], "{method}");
    }
    assert_eq!(found("definition", the_mod), ["src/caller/mod.rs:0"; 3]);

    // There is no file of the module: it is where it is declared.
    std::fs::remove_dir_all(project.root.join("src/caller")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    assert_eq!(found("definition", the_mod), ["src/lib.rs:0"; 3]);
    assert_eq!(found("definition", the_call), ["nothing"; 3]);
}

/// The declaration is in the old file for the index, and in the new one for the client: neither has all places of the name.
#[test]
fn a_rename_that_would_miss_the_declaration_or_the_uses_is_refused() {
    let _lock = lock_indexer_test();
    let of_impl = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 {\n        2\n    }\n}\n";
    let of_field = "// Its size.\npub struct Thing {\n    pub call: u8,\n}\n";
    let cases = [("ridx_gone_method", of_impl, "caller::Thing.call()", 11), ("ridx_gone_field", of_field, "caller::Thing { call: 2 }.call", 8)];
    for (name, caller, used, at) in cases {
        let lib = format!("pub mod caller;\npub fn inv() -> u8 {{\n    {used}\n}}\n");
        let Some(project) = Project::with(name, &[("src/lib.rs", &lib), ("src/caller.rs", caller)]) else { return };
        let mut server = Server::start(&project.root);
        ["src/lib.rs", "src/caller.rs"].iter().for_each(|file| _ = server.open(&project.root.join(file)));
        let in_lib = (2, lib.lines().nth(2).unwrap().rfind("call").unwrap() as u32);
        assert!(project.ask(&mut server, "rename", "src/lib.rs", in_lib)["changes"].is_object(), "{name}");
        project.move_caller();
        for (file, place) in [("src/lib.rs", in_lib), ("src/caller/mod.rs", (2, at))] {
            let answer = project.answer(&mut server, "rename", file, place);
            assert_eq!(answer["error"]["code"], -32801, "{name}, {file}: {answer}");
        }
        project.index();
        for (file, place) in [("src/lib.rs", in_lib), ("src/caller/mod.rs", (2, at))] {
            let edit = project.ask(&mut server, "rename", file, place);
            let files: Vec<&String> = edit["changes"].as_object().unwrap().keys().collect();
            assert_eq!(files.len(), 2, "{name}, {file}: {files:?}");
        }
    }
}

/// The old path can have another file by then. The index still has the uses of what was declared there.
#[test]
fn a_rename_where_the_item_is_now_is_refused_when_it_would_miss_uses() {
    let _lock = lock_indexer_test();
    let of_impl = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 {\n        2\n    }\n}\n";
    let of_module = "// Its parts.\n\npub mod call {\n    pub fn deep() -> u8 {\n        2\n    }\n}\n";
    let of_function = "// It.\n\npub fn call() -> u8 {\n    2\n}\n";
    let other = "pub struct Other;\nimpl Other {\n    pub fn call(self) {}\n}\n";
    let cases = [
        ("ridx_gone_in_module", of_module, "caller::call::deep()", None, true),
        ("ridx_gone_replaced", of_impl, "caller::Thing.call()", Some("// Moved.\n"), true),
        ("ridx_gone_other_type", of_impl, "caller::Thing.call()", Some(other), true),
        ("ridx_gone_replaced_mod", of_module, "caller::call::deep()", Some("// Moved.\n"), true),
        ("ridx_gone_replaced_fn", of_function, "caller::call()", Some("// Moved.\n"), true),
        ("ridx_gone_fn_for_mod", of_module, "caller::call::deep()", Some("// A.\n\npub fn call() {}\n"), true),
        ("ridx_gone_method_for_fn", of_function, "caller::call()", Some(other), true),
        // The path leads there.
        ("ridx_gone_found_fn", of_function, "caller::call()", None, false),
    ];
    for (name, caller, used, instead, is_refused) in cases {
        let lib = format!("pub mod caller;\npub fn inv() -> u8 {{\n    {used}\n}}\n");
        let Some(project) = Project::with(name, &[("src/lib.rs", &lib), ("src/caller.rs", caller)]) else { return };
        project.move_caller();
        if let Some(text) = instead {
            write(&project.root, "src/caller.rs", text);
            write(&project.root, "src/lib.rs", &format!("#[path = \"caller/mod.rs\"]\n{lib}"));
        }
        for opened in [vec![], vec!["src/lib.rs", "src/caller/mod.rs"]] {
            let mut server = Server::start(&project.root);
            opened.iter().for_each(|file| _ = server.open(&project.root.join(file)));
            let at = (2, caller.lines().nth(2).unwrap().find("call").unwrap() as u32);
            let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", at);
            if is_refused {
                assert_eq!(answer["error"]["code"], -32801, "{name}, {opened:?}: {answer}");
            } else {
                assert_eq!(answer["result"]["changes"].as_object().map(|changes| changes.len()), Some(2), "{name}, {opened:?}: {answer}");
            }
        }
    }
}

/// The index has uses of the first one, whose file was moved. They lead to it, and are none of the second.
#[test]
fn a_new_item_is_renamed_whatever_is_named_like_it_in_a_moved_file() {
    let _lock = lock_indexer_test();
    let cases = [
        ("ridx_gone_two_fns", "pub fn call() -> u8 {\n    2\n}\n", "NEXT::call()", (0, 7)),
        ("ridx_gone_two_mods", "pub mod call {\n    pub fn deep() -> u8 {\n        2\n    }\n}\n", "NEXT::call::deep()", (0, 8)),
        ("ridx_gone_two_variants", "pub enum Kind {\n    Call = 2,\n}\n", "NEXT::Kind::Call as u8", (1, 4)),
        ("ridx_gone_two_fields", "pub struct Kind {\n    pub call: u8,\n}\npub const KIND: Kind = Kind { call: 2 };\n", "NEXT::KIND.call", (1, 8)),
        ("ridx_gone_two_methods", "pub struct Kind;\nimpl Kind {\n    pub fn call(&self) -> u8 {\n        2\n    }\n}\n", "NEXT::Kind.call()", (2, 11)),
        ("ridx_gone_two_traits", "pub trait Has {\n    fn call(&self) -> u8 {\n        2\n    }\n}\nimpl Has for u8 {}\n", "<u8 as NEXT::Has>::call(&1)", (1, 7)),
        ("ridx_gone_two_macros", "macro_rules! call {\n    () => {\n        2\n    };\n}\npub(crate) use call;\n", "NEXT::call!()", (0, 13)),
    ];
    for (name, text, used, at) in cases {
        let lib = format!("pub mod caller;\npub fn inv() -> u8 {{\n    {}\n}}\n", used.replace("NEXT", "caller"));
        let Some(project) = Project::with(name, &[("src/lib.rs", &lib), ("src/caller.rs", text)]) else { return };
        project.move_caller();
        write(&project.root, "src/next.rs", text);
        write(&project.root, "src/lib.rs", &format!("{lib}pub mod next;\npub fn two() -> u8 {{\n    {}\n}}\n", used.replace("NEXT", "next")));
        for opened in [vec![], vec!["src/lib.rs", "src/next.rs"], vec!["src/lib.rs", "src/next.rs", "src/caller/mod.rs"]] {
            let mut server = Server::start(&project.root);
            opened.iter().for_each(|file| _ = server.open(&project.root.join(file)));
            let answer = project.answer(&mut server, "rename", "src/next.rs", at);
            let mut places = Vec::new();
            for (uri, edits) in answer["result"]["changes"].as_object().into_iter().flatten() {
                places.extend(edits.as_array().unwrap().iter().map(|edit| project.place(&json!(uri), &edit["range"])));
            }
            places.sort();
            let own = text.lines().enumerate().filter(|(_, line)| line.to_lowercase().contains("call")).map(|(line, _)| format!("src/next.rs:{line}"));
            let expected: Vec<String> = std::iter::once("src/lib.rs:6".to_string()).chain(own).collect();
            assert_eq!(places, expected, "{name}, {opened:?}: {answer}");
        }
    }
}

/// The uses are right still, by a `pub use` in the place of the module. What the root of the crate has by then is another item with that name.
#[test]
fn a_rename_in_a_file_with_another_module_path_is_refused_when_it_would_miss_uses() {
    let _lock = lock_indexer_test();
    let cases = [
        ("ridx_gone_other_path_fn", "pub fn call() -> u8 {\n    2\n}\n", "crate::caller::call()", (0, 7)),
        ("ridx_gone_other_path_method", "pub struct Kind;\nimpl Kind {\n    pub fn call(&self) -> u8 {\n        2\n    }\n}\n", "crate::caller::Kind.call()", (2, 11)),
    ];
    for (name, text, used, at) in cases {
        let user = format!("pub fn inv() -> u8 {{\n    {used}\n}}\n");
        let files = [("src/lib.rs", "pub mod caller;\npub mod user;\n"), ("src/caller.rs", text), ("src/user.rs", &user)];
        let Some(project) = Project::with(name, &files) else { return };
        std::fs::rename(project.root.join("src/caller.rs"), project.root.join("src/fresh.rs")).unwrap();
        write(&project.root, "src/lib.rs", &format!("mod fresh;\npub mod caller {{\n    pub use crate::fresh::*;\n}}\npub mod user;\n{text}"));
        for opened in [vec![], vec!["src/lib.rs", "src/fresh.rs"]] {
            let mut server = Server::start(&project.root);
            opened.iter().for_each(|file| _ = server.open(&project.root.join(file)));
            let answer = project.answer(&mut server, "rename", "src/fresh.rs", at);
            assert_eq!(answer["error"]["code"], -32801, "{name}, {opened:?}: {answer}");
        }
    }
}

/// Nothing uses what the file had that is gone.
#[test]
fn a_new_method_is_renamed_whatever_a_file_that_is_gone_had() {
    let _lock = lock_indexer_test();
    let new = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 {\n        2\n    }\n}\npub fn here() -> u8 {\n    Thing.call()\n}\n";
    let olds = [("ridx_gone_word", "// call\npub fn other() {}\n"), ("ridx_gone_variable", "pub fn other() -> u8 {\n    let call = 2;\n    call\n}\n"), ("ridx_gone_same", new)];
    for (name, old) in olds {
        let Some(project) = Project::with(name, &[("src/lib.rs", "pub mod caller;\n"), ("src/caller.rs", old)]) else { return };
        std::fs::remove_file(project.root.join("src/caller.rs")).unwrap();
        write(&project.root, "src/lib.rs", "pub mod next;\n");
        write(&project.root, "src/next.rs", new);
        // The texts that were indexed can be missing.
        for has_texts in [true, false] {
            if !has_texts {
                std::fs::remove_dir_all(project.root.join("target/ridx/sources")).unwrap();
            }
            let mut server = Server::start(&project.root);
            let answer = project.answer(&mut server, "rename", "src/next.rs", (2, 12));
            let edits = answer["result"]["changes"][project.uri("src/next.rs")].as_array().map(Vec::len);
            assert_eq!(edits, Some(2), "{name}, {has_texts}: {answer}");
        }
    }
}

#[test]
fn a_new_function_is_renamed_whatever_a_file_that_is_gone_had() {
    let _lock = lock_indexer_test();
    let Some(project) = Project::new("ridx_gone_other") else { return };
    std::fs::remove_file(project.root.join("src/caller.rs")).unwrap();
    write(&project.root, "src/lib.rs", &LIB.replace("caller", "other"));
    write(&project.root, "src/other.rs", "pub fn call() {}\npub fn again() {\n    call()\n}\n");
    let mut server = Server::start(&project.root);
    let edit = project.ask(&mut server, "rename", "src/other.rs", (0, 8));
    assert_eq!(edit["changes"][project.uri("src/other.rs")].as_array().map(Vec::len), Some(2), "{edit}");
}

/// A change to the line of a call does not mean the call went away.
#[test]
fn a_move_and_an_edit_on_the_call_line() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\npub fn inv() -> u8 {\n    caller::Thing.call()\n}\n";
    let caller = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 { 2 }\n}\n";
    for (case, line, open) in [
        ("comment", "caller::Thing.call() // still here", false),
        ("shifted", "return caller::Thing.call();", false),
        ("buffer", "return caller::Thing.call();", true),
        ("wrapped", "caller::Thing\n        .call()", true),
        ("moved_down", "let _ = 0;\n    return caller::Thing.call();", false),
    ] {
        let Some(project) = Project::with(case, &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
        project.move_caller();
        let now = lib.replace("caller::Thing.call()", line);
        let mut server = Server::start(&project.root);
        if open {
            server.open_with(&project.root.join("src/lib.rs"), &now);
        } else {
            write(&project.root, "src/lib.rs", &now);
        }
        let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (2, 11));
        assert_eq!(answer["error"]["code"], -32801, "{case}: {answer}");
        if !open {
            project.index();
            let edit = project.ask(&mut server, "rename", "src/caller/mod.rs", (2, 11));
            for path in ["src/lib.rs", "src/caller/mod.rs"] {
                assert_eq!(edit["changes"][project.uri(path)].as_array().map(Vec::len), Some(1), "{case}: {edit}");
            }
        }
    }
}

#[test]
fn a_path_attribute_redirects_the_module_even_if_the_old_file_still_declares_the_name() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\npub fn inv() -> u8 {\n    caller::call()\n}\n";
    let caller = "pub fn call() -> u8 { 2 }\n";
    let Some(project) = Project::with("ridx_reused_path", &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
    project.move_caller();
    write(&project.root, "src/lib.rs", &format!("#[path = \"caller/mod.rs\"]\n{lib}"));
    for replacement in [caller, "pub fn call() -> u8 { 3 }\n"] {
        write(&project.root, "src/caller.rs", replacement);
        for opened in [false, true] {
            let mut server = Server::start(&project.root);
            if opened {
                server.open(&project.root.join("src/lib.rs"));
                server.open(&project.root.join("src/caller/mod.rs"));
            }
            let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (0, 7));
            assert_eq!(answer["error"]["code"], -32801, "{replacement:?} {opened}: {answer}");
        }
    }
}

#[test]
fn a_deleted_call_does_not_prevent_renaming_a_moved_method() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\nmod other { pub fn call() -> u8 { 1 } }\npub fn inv() -> u8 {\n    caller::Thing.call()\n}\n";
    let caller = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 { 2 }\n}\n";
    let Some(project) = Project::with("ridx_removed_call", &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
    project.move_caller();
    for replacement in ["1 // no call here", "let call = 1; call", "other::call()"] {
        write(&project.root, "src/lib.rs", &lib.replace("caller::Thing.call()", replacement));
        let mut server = Server::start(&project.root);
        let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (2, 11));
        assert_eq!(answer["result"]["changes"][project.uri("src/caller/mod.rs")].as_array().map(Vec::len), Some(1), "{replacement}: {answer}");
    }
}

#[test]
fn a_different_item_in_the_old_file_can_keep_its_name() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\npub fn inv() -> u8 {\n    caller::call()\n}\n";
    let old = "pub fn call() -> u8 { 1 }\npub struct Other;\nimpl Other { pub fn call(self) -> u8 { 2 } }\n";
    let Some(project) = Project::with("ridx_old_namesake", &[("src/lib.rs", lib), ("src/caller.rs", old)]) else { return };
    project.move_caller();
    write(&project.root, "src/caller.rs", old);
    write(
        &project.root,
        "src/lib.rs",
        &format!("#[path = \"caller/mod.rs\"]\n#[allow(dead_code)]\n{}#[path = \"caller.rs\"]\nmod other;\n", lib.replace("caller::call()", "other::Other.call()")),
    );
    let mut server = Server::start(&project.root);
    let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (0, 7));
    assert_eq!(answer["result"]["changes"][project.uri("src/caller/mod.rs")].as_array().map(Vec::len), Some(1), "{answer}");
}

#[test]
fn two_methods_in_the_same_moved_file_do_not_share_their_uses() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\npub fn inv() -> u8 { caller::First.call() }\n";
    let caller = "pub struct First;\nimpl First { pub fn call(self) -> u8 { 1 } }\npub struct Second;\nimpl Second { pub fn call(self) -> u8 { 2 } }\n";
    let Some(project) = Project::with("ridx_moved_pair", &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
    project.move_caller();
    let mut server = Server::start(&project.root);
    let col = caller.lines().nth(3).unwrap().find("call").unwrap() as u32;
    let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (3, col));
    let uri = project.uri("src/caller/mod.rs");
    let edit = json!({"newText":"goal","range":{"start":{"line":3,"character":col},"end":{"line":3,"character":col+4}}});
    assert_eq!(answer["result"]["changes"], json!({uri: [edit]}), "{answer}");
}

#[test]
fn a_call_to_a_different_function_does_not_block_a_trait_method_rename() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\nmod other { pub fn call() -> u8 { 1 } }\npub fn inv() -> u8 {\n    caller::Has::call(&1u8)\n}\n";
    let caller = "pub trait Has {\n    fn call(&self) -> u8 { 2 }\n}\nimpl Has for u8 {}\n";
    let Some(project) = Project::with("ridx_trait_replaced", &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
    project.move_caller();
    write(&project.root, "src/lib.rs", &lib.replace("caller::Has::call(&1u8)", "other::call()"));
    let mut server = Server::start(&project.root);
    let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (1, 7));
    let uri = project.uri("src/caller/mod.rs");
    let edit = json!({"newText":"goal","range":{"start":{"line":1,"character":7},"end":{"line":1,"character":11}}});
    assert_eq!(answer["result"]["changes"], json!({uri:[edit]}), "{answer}");
}

#[test]
fn the_old_unsaved_tab_cannot_authorize_a_partial_rename_from_the_new_file() {
    let _lock = lock_indexer_test();
    let lib = "pub mod caller;\npub fn inv() -> u8 {\n    caller::Thing.call()\n}\n";
    let caller = "pub struct Thing;\nimpl Thing {\n    pub fn call(self) -> u8 { 2 }\n}\n";
    let Some(project) = Project::with("ridx_moved_dirty", &[("src/lib.rs", lib), ("src/caller.rs", caller)]) else { return };
    let mut server = Server::start(&project.root);
    server.open_with(&project.root.join("src/caller.rs"), &format!("// unsaved\n{caller}"));
    project.move_caller();
    let answer = project.answer(&mut server, "rename", "src/caller/mod.rs", (2, 11));
    assert_eq!(answer["error"]["code"], -32801, "{answer}");
}
