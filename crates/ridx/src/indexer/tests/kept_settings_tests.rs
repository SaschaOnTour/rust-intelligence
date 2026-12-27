/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What was worked out for code that a `#[cfg(…)]` leaves out is kept for the next question. A server that was asked while files were edited, saved,
//! made and deleted has to answer like one that starts now. `elsewhere` and `other` are flags that no build here has.

use super::failed_build_tests::{index_opts, write};
use super::lsp_server::{place, Server};
use super::*;
use crate::indexer::driver::find_driver_binary;
use crate::indexer::orchestrate::try_run_indexing;
use crate::lsp::protocol::{path_to_uri, uri_to_path};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PACKAGE: &str = "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\n";
/// `extra` needs what is behind `net`, and in the second one it does not turn that on.
const MANIFESTS: [&str; 2] = ["net = []\nextra = [\"net\"]\n", "net = []\nextra = []\n"];

/// Each file with the texts that it can have. The first one is indexed, when it is there. A file with an empty first text is none at first.
const FILES: [(&str, &[&str]); 10] = [
    (
        "src/lib.rs",
        &[
            "macro_rules! cfg_net { ($($item:item)*) => { $(#[cfg(feature = \"net\")] $item)* } }\nmod group;\nmod shapes;\n#[cfg(elsewhere)]\nmod there;\ncfg_net! { pub mod net; }\n#[cfg(feature = \"extra\")]\npub mod extra;\n\
             pub struct Config { pub size: u8 }\nimpl Config {\n    pub fn grow(&self) -> u8 { self.size + limit() }\n}\npub fn limit() -> u8 { shapes::area() }\n\
             #[cfg(elsewhere)]\npub fn far(config: &Config) -> u8 { config.grow() + there::helper(config) + limit() + group::inner::of(config).grow() }\n#[cfg(feature = \"net\")]\npub fn near(config: &Config) -> u8 { net::sent(config) + limit() }\n",
            "mod group;\nmod shapes;\n#[cfg(any(elsewhere, other))]\nmod there;\n#[cfg(feature = \"net\")]\npub mod net;\n#[cfg(feature = \"extra\")]\npub mod extra;\nuse shapes::*;\n\
             #[derive(Clone)]\npub struct Config { pub size: u8, pub more: u8 }\nimpl Config {\n    pub fn grow(&self) -> u8 { self.clone().size + limit() }\n}\n#[cfg(not(elsewhere))]\npub fn limit() -> u8 { area() }\n\
             #[cfg(elsewhere)]\npub use there::helper as limit;\n#[cfg(other)]\npub fn far(config: &Config) -> u8 { config.grow() + limit() + group::of(config).grow() }\n",
            "mod group;\nmod shapes;\nmod there;\npub mod late;\npub struct Config { pub size: u8 }\nimpl Config {\n    pub fn grow(&self) -> u8 { self.size }\n}\npub fn limit() -> u8 { 1 }\n\
             #[cfg(elsewhere)]\npub fn far(config: &Config) -> u8 { late::made(config) + limit() }\n",
        ],
    ),
    (
        "src/shapes.rs",
        &[
            "use crate::Config;\npub fn area() -> u8 { 2 }\n#[cfg(elsewhere)]\npub fn wide(config: &Config) -> u8 { config.grow() + crate::limit() + area() }\n",
            "pub fn area() -> u8 { 2 }\n#[cfg(elsewhere)]\npub fn limit() -> u8 { area() }\n#[cfg(other)]\npub fn wide(config: &crate::Config) -> u8 { config.grow() + crate::limit() + limit() }\n",
        ],
    ),
    (
        "src/there.rs",
        &[
            "use crate::{limit, Config};\nmod deep;\npub fn helper(config: &Config) -> u8 { config.grow() + limit() + deep::area(config) }\n",
            "use crate::*;\npub fn limit() -> u8 { 5 }\npub fn helper(config: &Config) -> u8 { config.grow() + limit() }\n",
            "pub fn helper(config: &crate::Config) -> u8 { config.size + crate::limit() }\n#[cfg(other)]\npub fn again(config: &crate::Config) -> u8 { config.grow() + crate::shapes::area() }\n",
        ],
    ),
    (
        "src/there/deep.rs",
        &[
            "",
            "use super::*;\npub fn area(config: &Config) -> u8 { config.grow() + limit() }\n",
            "use crate::shapes::area as limit;\npub fn area(config: &crate::Config) -> u8 { config.size + limit() }\n",
        ],
    ),
    (
        "src/net.rs",
        &[
            "use crate::Config;\npub struct Sent(pub Config);\npub fn sent(config: &Config) -> u8 { config.grow() + crate::limit() }\npub fn made() -> Sent { Sent(Config { size: crate::limit() }) }\n",
            "use crate::{limit, Config};\npub fn sent(config: &Config) -> u8 { config.size + limit() }\npub fn made() -> Config { Config { size: 1 } }\n",
        ],
    ),
    ("src/extra.rs", &["use crate::net::made;\npub fn all() -> u8 { made().0.grow() + made().0.size + crate::limit() }\n", "pub fn all() -> u8 { crate::net::made().grow() + crate::shapes::area() }\n"]),
    // One that declares nothing here.
    ("src/group.rs", &["#[cfg(any(elsewhere, other))]\npub mod inner;\n#[cfg(other)]\npub use inner::of;\n", "#[cfg(elsewhere)]\npub mod inner {\n    pub fn of(config: &crate::Config) -> &crate::Config { config }\n}\n"]),
    ("src/group/inner.rs", &["pub fn of(config: &crate::Config) -> &crate::Config {\n    config.grow();\n    config\n}\n", "use crate::*;\npub fn of(config: &Config) -> &Config {\n    limit();\n    config\n}\n"]),
    ("src/late.rs", &["", "use crate::{limit, Config};\npub fn made(config: &Config) -> u8 { config.grow() + limit() }\n", "pub fn made(config: &crate::Config) -> u8 { config.size }\n"]),
    // Another unit once it is indexed, which gives the others other numbers.
    ("tests/api.rs", &["", "#[cfg(elsewhere)]\nfn far(config: &app::Config) -> u8 { config.grow() + app::limit() }\n#[test]\nfn api() { app::limit(); }\n"]),
];
/// Names in code that is left out, in some of the texts.
const USES: [(&str, &str); 10] = [
    ("src/lib.rs", "there::|helper(config)"),
    ("src/shapes.rs", "crate::|limit()"),
    ("src/there.rs", "config.|grow()"),
    ("src/there.rs", "+ |limit()"),
    ("src/there/deep.rs", "+ |limit()"),
    ("src/net.rs", "crate::|limit()"),
    ("src/extra.rs", "made().0.|grow()"),
    ("src/late.rs", "+ |limit()"),
    ("src/group/inner.rs", "    config.|grow()"),
    ("src/group/inner.rs", "    |limit()"),
];
/// What is asked about: in the text that has the declaration.
const NAMES: [(&str, &str); 5] =
    [("src/lib.rs", "pub fn |limit"), ("src/lib.rs", "pub struct |Config"), ("src/lib.rs", "pub |size"), ("src/lib.rs", "pub fn |grow"), ("src/shapes.rs", "pub fn |area")];

/// A package that changes under a server.
pub(super) struct Sample {
    pub(super) server: Server,
    pub(super) root: PathBuf,
    driver: PathBuf,
    /// The texts of the open files.
    open: BTreeMap<&'static str, String>,
    dir: TestDir,
}

impl Sample {
    fn new() -> Option<Self> {
        let manifest = format!("{PACKAGE}{}", MANIFESTS[0]);
        let files = FILES.iter().map(|(file, texts)| (*file, texts[0])).filter(|(_, text)| !text.is_empty());
        Self::of("ridx_kept_settings", &[("Cargo.toml", manifest.as_str())].into_iter().chain(files).collect::<Vec<_>>())
    }

    /// One with these files, indexed.
    pub(super) fn of(name: &str, files: &[(&str, &str)]) -> Option<Self> {
        let driver = find_driver_binary()?;
        let dir = new_test_dir(name);
        // As the answers have it: on Windows a canonical path starts with `\\?\`.
        let root = PathBuf::from(uri_to_path(&path_to_uri(dir.0.canonicalize().unwrap().to_str().unwrap()))).join("ws");
        files.iter().for_each(|(file, text)| write(&root, file, text));
        try_run_indexing(index_opts(&root, &dir.0.join("cas"), &driver)).expect("index");
        Some(Self { server: Server::start(&root), root, driver, open: BTreeMap::new(), dir })
    }

    /// The text that the file has now, in the editor or on disk.
    pub(super) fn text_of(&self, file: &str) -> String {
        self.open.get(file).cloned().unwrap_or_else(|| fs::read_to_string(self.root.join(file)).unwrap())
    }

    /// Makes the index anew, of what is on disk. The server loads it with the next question. Of a crate that does not compile the last one stays.
    pub(super) fn index(&self) {
        _ = try_run_indexing(index_opts(&self.root, &self.dir.0.join("cas"), &self.driver));
    }

    /// The file has `text` now, in the editor.
    pub(super) fn edit(&mut self, file: &'static str, text: String) {
        self.server.open_with(&self.root.join(file), &text);
        self.open.insert(file, text);
    }

    fn close(&mut self, file: &'static str) {
        if self.open.remove(file).is_some() {
            let uri = path_to_uri(self.root.join(file).to_str().unwrap());
            self.server.notify(json!({ "method": "textDocument/didClose", "params": { "textDocument": { "uri": uri } } }));
        }
    }

    /// The file has `text` now, on disk, or is none.
    pub(super) fn save(&mut self, file: &str, text: Option<&str>, is_told: bool) {
        let path = self.root.join(file);
        let kind = if text.is_none() { 3 } else { 1 + u8::from(path.is_file()) };
        match text {
            Some(text) => write(&self.root, file, text),
            None => _ = fs::remove_file(&path),
        }
        if is_told {
            let changed = json!([{ "uri": path_to_uri(path.to_str().unwrap()), "type": kind }]);
            self.server.notify(json!({ "method": "workspace/didChangeWatchedFiles", "params": { "changes": changed } }));
        }
    }

    /// Asks the server and one that starts now. Both have to know the same. `done`: what was done before.
    fn check(&mut self, done: &[String]) {
        for (file, _) in NAMES {
            if !self.open.contains_key(file) {
                self.edit(file, fs::read_to_string(self.root.join(file)).unwrap());
            }
        }
        let mut new = Server::start(&self.root);
        for (file, text) in &self.open {
            new.open_with(&self.root.join(file), text);
        }
        let is_there = |(file, mark): &&(&'static str, &'static str)| self.open.get(file).is_some_and(|text| text.contains(&mark.replace('|', "")));
        let questions: Vec<(&str, &str)> = USES.iter().chain(&NAMES).filter(is_there).copied().collect();
        // The new server is asked in another order: the answer to one question must not hang on those before it.
        let mut expected: Vec<Vec<String>> = questions.iter().rev().map(|&(file, mark)| answers(&mut new, &self.root.join(file), (&self.open[file], mark))).collect();
        for (file, mark) in questions {
            let found = answers(&mut self.server, &self.root.join(file), (&self.open[file], mark));
            assert_eq!(found, expected.pop().unwrap(), "{mark} of {file} after {done:#?}");
        }
    }
}

/// Of a use where the name at `|` in `mark` leads and what hover shows, and of a declaration the references, what a rename changes and says, and the callers.
fn answers(server: &mut Server, file: &Path, (text, mark): (&str, &str)) -> Vec<String> {
    let (line, character) = place(text, mark);
    if !NAMES.iter().any(|(_, name)| *name == mark) {
        return ["definition", "hover"].map(|method| server.ask(method, file, text, mark).to_string()).to_vec();
    }
    let at = json!({ "textDocument": { "uri": path_to_uri(file.to_str().unwrap()) }, "position": { "line": line, "character": character } });
    let mut ask = |method: &str, more: Value| {
        let mut params = at.clone();
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        server.shown.clear();
        let answer = server.send(json!({ "method": format!("textDocument/{method}"), "params": params }));
        (answer, server.shown.join(" "))
    };
    let of = |one: &Value| format!("{} {}", one["uri"].as_str().unwrap_or_default().rsplit("/ws/").next().unwrap_or_default(), one["range"]["start"]);
    let (used, _) = ask("references", json!({ "context": { "includeDeclaration": true } }));
    let mut known: Vec<String> = used["result"].as_array().into_iter().flatten().map(|one| format!("used {}", of(one))).collect();
    let (renamed, shown) = ask("rename", json!({ "newName": "changed" }));
    let edits = renamed["result"]["changes"].as_object().into_iter().flatten();
    known.extend(edits.flat_map(|(file, edits)| edits.as_array().into_iter().flatten().map(move |one| format!("renamed {}", of(&json!({ "uri": file, "range": one["range"] }))))));
    known.push(format!("said {shown}{}", renamed["error"]["message"]));
    let item = ask("prepareCallHierarchy", json!({})).0["result"][0].clone();
    let calls = server.send(json!({ "method": "callHierarchy/incomingCalls", "params": { "item": item } }));
    let calls = calls["result"].as_array().into_iter().flatten();
    known.extend(calls.map(|call| format!("called by {} {} {}", call["from"]["name"], of(&call["from"]), call["fromRanges"])));
    known.sort();
    known
}

#[test]
fn a_server_that_was_asked_before_answers_as_a_new_one() {
    let _lock = lock_indexer_test();
    let seeds = std::env::var("RIDX_SEEDS").ok().and_then(|seeds| seeds.parse().ok()).unwrap_or(4);
    for seed in 0..seeds {
        let Some(mut sample) = Sample::new() else { return };
        let mut state = 0x9e37_79b9_7f4a_7c15_u64.wrapping_mul(seed + 1);
        let mut random = |below: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 11) as usize % below
        };
        let mut done = vec![format!("seed {seed}")];
        sample.check(&done);
        for _ in 0..10 {
            let (file, texts) = FILES[random(FILES.len())];
            let text = random(texts.len());
            match random(9) {
                0..=2 if !texts[text].is_empty() => {
                    done.push(format!("{file} has text {text} in the editor"));
                    let lines = random(3);
                    done.push(format!("{lines} lines above it"));
                    // What is below a new line is elsewhere, and a file with the same names has other places for them.
                    sample.edit(file, "// one more\n".repeat(lines) + texts[text]);
                }
                3 => {
                    done.push(format!("{file} is closed"));
                    sample.close(file);
                }
                8 => {
                    done.push("another index".to_string());
                    sample.index();
                }
                4 => {
                    let manifest = random(MANIFESTS.len());
                    done.push(format!("manifest {manifest}"));
                    sample.save("Cargo.toml", Some(&format!("{PACKAGE}{}", MANIFESTS[manifest])), true);
                }
                _ => {
                    done.push(format!("{file} has text {text} on disk"));
                    let lines = random(3);
                    done.push(format!("{lines} lines above it"));
                    let text = Some(texts[text]).filter(|text| !text.is_empty()).map(|text| "// one more\n".repeat(lines) + text);
                    sample.save(file, text.as_deref(), true);
                }
            }
            sample.check(&done);
        }
    }
}

#[test]
fn a_change_that_nobody_tells_of_is_found() {
    let _lock = lock_indexer_test();
    let Some(mut sample) = Sample::new() else { return };
    let mut done = Vec::new();
    sample.check(&done);
    // A file that the index does not have, one that it has, a new one and one that is gone.
    for (file, text) in [("src/there.rs", 2), ("src/there.rs", 0), ("src/shapes.rs", 1), ("src/there/deep.rs", 1), ("src/there/deep.rs", 0)] {
        let texts = FILES.iter().find(|(known, _)| *known == file).unwrap().1;
        done.push(format!("{file} has text {text}"));
        sample.close(file);
        sample.save(file, Some(texts[text]).filter(|text| !text.is_empty()), false);
        std::thread::sleep(Duration::from_millis(1100));
        sample.check(&done);
    }
}
