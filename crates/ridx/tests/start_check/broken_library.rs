/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What is told of the text of a target whose library does not compile.

use super::Server;
use ridx::indexer::{find_driver_binary, try_run_indexing, IndexBuilder, IndexOptions};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// A library with an error leaves its tests without an index. A request for the diagnostics of one waited out its time, and with it one for each
/// open file of the library (prod-code, m=29068).
#[test]
fn test_the_diagnostics_of_a_test_do_not_wait_for_a_library_that_does_not_compile() {
    if find_driver_binary().is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let (root, cache) = (dir.join("shop"), dir.join("cache"));
    ["src", "tests"].iter().for_each(|folder| std::fs::create_dir_all(root.join(folder)).unwrap());
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    let (price, broken, test) =
        ("pub fn price() -> u32 {\n    1\n}\n", "pub fn old() -> u32 {\n    \"no\"\n}\n", "#[test]\nfn it() {\n    assert_eq!(shop::price::price(), 1);\n}\n");
    for (file, text) in [("src/lib.rs", "pub mod broken;\npub mod price;\n"), ("src/price.rs", price), ("src/broken.rs", broken), ("tests/it.rs", test)] {
        std::fs::write(root.join(file), text).unwrap();
    }
    try_run_indexing(IndexOptions { path: root.clone(), builder: Some(IndexBuilder::Cargo), cache_dir: Some(cache.clone()), ..Default::default() }).expect("index");

    let mut server = Server::start(&root, &cache);
    server.settled();
    let uri = |file: &str| ridx::lsp::protocol::path_to_uri(root.join(file).to_str().unwrap());
    let open = |server: &mut Server, file: &str, text: &str| {
        let document = json!({ "uri": uri(file), "languageId": "rust", "version": 1, "text": text });
        server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    };
    let params = |file: &str| json!({ "textDocument": { "uri": uri(file) }, "minVersion": 1, "minVersionTimeoutMs": 120_000 });
    let pull = |server: &mut Server, file: &str| server.answer("textDocument/diagnostic", params(file));
    let codes = |answer: &Value| answer["result"]["items"].as_array().map(|items| items.iter().map(|one| one["code"].to_string()).collect::<String>());
    open(&mut server, "src/price.rs", &format!("{price}// typed\n"));
    open(&mut server, "tests/it.rs", &test.replace("1)", "true)"));
    let asked = Instant::now();
    let answer = pull(&mut server, "tests/it.rs");
    let data = &answer["error"]["data"];
    assert_eq!((&data["reason"], &data["detail"]), (&json!("diagnosticsUnavailable"), &json!("notIndexed")), "{answer}");
    assert_eq!((&data["targets"][0]["target"], &data["targets"][0]["needs"]), (&json!("it"), &json!(["shop"])), "{answer}");
    let answer = pull(&mut server, "src/price.rs");
    assert_eq!(codes(&answer).as_deref(), Some(""), "{answer}");
    assert!(asked.elapsed() < Duration::from_secs(60), "nobody waited: {:?}", asked.elapsed());

    // The test is compiled against the library as it is typed.
    open(&mut server, "src/broken.rs", &broken.replace("\"no\"", "2"));
    let answer = pull(&mut server, "tests/it.rs");
    assert_eq!(codes(&answer).as_deref(), Some("\"E0308\""), "{answer}");
}

/// The library had an index, and stopped to compile after that. Its tests and its program were compiled against the metadata of the last
/// time that it did: a call with the arguments that the function takes now was an error (prod-code, m=29211).
#[test]
fn test_what_uses_a_library_that_does_not_compile_any_more() {
    if find_driver_binary().is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let (root, cache) = (dir.join("shop"), dir.join("cache"));
    ["src", "tests"].iter().for_each(|folder| std::fs::create_dir_all(root.join(folder)).unwrap());
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"my-shop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    let (one, two) = ("pub fn take(_: u8) {}\n", "pub fn take(_: u8, _: u8) {}\n");
    let (test, program) = ("#[test]\nfn it() {\n    my_shop::a::take(1);\n}\n", "use my_shop::a;\nmod both;\nfn main() {\n    a::take(both::ONE);\n    both::both();\n}\n");
    // In the library it calls the `take` beside it, and in the program that of the library.
    let both = "pub const ONE: u8 = 1;\npub fn both() {\n    crate::a::take(ONE);\n}\n";
    for (file, text) in [("lib.rs", "pub mod a;\npub mod b;\npub mod both;\n"), ("a.rs", one), ("b.rs", "pub fn b() {}\n"), ("both.rs", both), ("main.rs", program)] {
        std::fs::write(root.join("src").join(file), text).unwrap();
    }
    std::fs::write(root.join("tests/of-shop.rs"), test).unwrap();
    try_run_indexing(IndexOptions { path: root.clone(), builder: Some(IndexBuilder::Cargo), cache_dir: Some(cache.clone()), ..Default::default() }).expect("index");

    let mut server = Server::start(&root, &cache);
    server.settled();
    let uri = |file: &str| ridx::lsp::protocol::path_to_uri(root.join(file).to_str().unwrap());
    let open = |server: &mut Server, file: &str, text: &str| {
        let document = json!({ "uri": uri(file), "languageId": "rust", "version": 1, "text": text });
        server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    };
    let pull = |server: &mut Server, file: &str| {
        let answer = server.answer("textDocument/diagnostic", json!({ "textDocument": { "uri": uri(file) }, "minVersion": 1, "minVersionTimeoutMs": 120_000 }));
        let codes = answer["result"]["items"].as_array().map(|items| items.iter().map(|one| one["code"].as_str().unwrap_or("none").to_string()).collect::<Vec<_>>());
        codes.ok_or_else(|| {
            let data = &answer["error"]["data"];
            let of = &data["targets"][0];
            assert_eq!((&data["detail"], &of["reason"], &of["needs"]), (&json!("notIndexed"), &json!("dependency"), &json!(["my-shop"])), "{answer}");
            format!("{} {}", of["kind"].as_str().unwrap(), of["target"].as_str().unwrap())
        })
    };
    let calls_two = |text: &str| text.replace("take(1", "take(1, 0").replace("ONE)", "ONE, 0)");

    // The error is on disk, and the text with the other arguments in the editor.
    server.write(&root.join("src/b.rs"), "pub fn b() {\n    missing()\n}\n");
    server.settled();
    open(&mut server, "src/a.rs", two);
    open(&mut server, "tests/of-shop.rs", &calls_two(test));
    open(&mut server, "src/main.rs", &calls_two(program));
    open(&mut server, "src/both.rs", &calls_two(both));
    assert_eq!(pull(&mut server, "tests/of-shop.rs"), Err("test of-shop".to_string()));
    assert_eq!(pull(&mut server, "src/main.rs"), Err("bin my-shop".to_string()));
    assert_eq!(pull(&mut server, "src/a.rs"), Ok(Vec::new()), "the library itself is compiled");
    assert_eq!(pull(&mut server, "src/both.rs"), Ok(Vec::new()), "and says what is wrong in a file that the program has, too");

    // All of the library is on disk.
    let close = |server: &mut Server, file: &str| server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didClose", "params": { "textDocument": { "uri": uri(file) } } }));
    server.write(&root.join("src/a.rs"), two);
    server.write(&root.join("src/both.rs"), &calls_two(both));
    ["src/a.rs", "src/both.rs", "src/main.rs", "tests/of-shop.rs"].iter().for_each(|file| close(&mut server, file));
    server.settled();
    open(&mut server, "tests/of-shop.rs", &calls_two(test));
    assert_eq!(pull(&mut server, "tests/of-shop.rs"), Err("test of-shop".to_string()));

    // Mended in the editor, and the test is compiled against that.
    open(&mut server, "src/b.rs", "pub fn b() {}\n// mended\n");
    open(&mut server, "src/main.rs", &format!("{program}// typed\n"));
    assert_eq!(pull(&mut server, "tests/of-shop.rs"), Ok(Vec::new()));
    assert_eq!(pull(&mut server, "src/main.rs"), Ok(vec!["E0061".to_string()]));
}

/// A crate that calls a macro is not compiled against the libraries of the macro.
#[test]
fn test_an_error_in_a_library_of_a_macro() {
    if find_driver_binary().is_none() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let (root, cache) = (dir.join("w"), dir.join("cache"));
    let app = "pub fn app() -> u8 {\n    made::one!()\n}\n";
    for (name, more, text) in [
        ("base", "", "pub fn one() -> &'static str {\n    \"1u8\"\n}\n"),
        (
            "made",
            "[lib]\nproc-macro = true\n[dependencies]\nbase = { path = \"../base\" }\n",
            "#[proc_macro]\npub fn one(_: proc_macro::TokenStream) -> proc_macro::TokenStream {\n    base::one().parse().unwrap()\n}\n",
        ),
        ("app", "[dependencies]\nmade = { path = \"../made\" }\n", app),
    ] {
        std::fs::create_dir_all(root.join(name).join("src")).unwrap();
        std::fs::write(root.join(name).join("Cargo.toml"), format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{more}")).unwrap();
        std::fs::write(root.join(name).join("src/lib.rs"), text).unwrap();
    }
    std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = [\"base\", \"made\", \"app\"]\nresolver = \"2\"\n").unwrap();
    try_run_indexing(IndexOptions { path: root.clone(), builder: Some(IndexBuilder::Cargo), cache_dir: Some(cache.clone()), ..Default::default() }).expect("index");

    let mut server = Server::start(&root, &cache);
    server.settled();
    server.write(&root.join("base/src/lib.rs"), "pub fn one() -> &'static str {\n    missing()\n}\n");
    server.settled();
    let uri = ridx::lsp::protocol::path_to_uri(root.join("app/src/lib.rs").to_str().unwrap());
    let document = json!({ "uri": uri, "languageId": "rust", "version": 1, "text": app.replace("-> u8", "-> bool") });
    server.send(json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": { "textDocument": document } }));
    let answer = server.answer("textDocument/diagnostic", json!({ "textDocument": { "uri": uri }, "minVersion": 1, "minVersionTimeoutMs": 120_000 }));
    assert_eq!(answer["result"]["items"][0]["code"], "E0308", "{answer}");
}
