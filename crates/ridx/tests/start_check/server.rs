/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `ridx lsp` as a process of its own, and a client that waits for each answer.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Server {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    id: u64,
    pub progress: Vec<String>,
}

impl Server {
    pub fn start(root: &Path, cache: &Path) -> Self {
        Self::launch(root, cache, json!({}))
    }

    pub fn with_progress(root: &Path, cache: &Path) -> Self {
        Self::launch(root, cache, json!({"window": {"workDoneProgress": true}}))
    }

    fn launch(root: &Path, cache: &Path, capabilities: Value) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ridx"))
            .arg("lsp")
            .current_dir(root)
            .env("RIDX_CACHE_DIR", cache)
            // A save is not kept for the next ones.
            .env("RIDX_REINDEX_ON_SAVE", "1")
            // What a terminal of the user can have.
            .env("CARGO_TERM_COLOR", "always")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let (to, from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut server = Server { child, to, from, id: 0, progress: Vec::new() };
        let uri = ridx::lsp::protocol::path_to_uri(root.to_str().unwrap());
        server.ask("initialize", json!({ "capabilities": capabilities, "workspaceFolders": [{ "uri": uri, "name": "w" }] }));
        server.send(json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }));
        server
    }

    pub fn send(&mut self, msg: Value) {
        let body = msg.to_string();
        write!(self.to, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
        self.to.flush().unwrap();
    }

    pub fn ask(&mut self, method: &str, params: Value) -> Value {
        self.answer(method, params)["result"].clone()
    }

    /// The whole answer, with the error in it when there is one.
    pub fn answer(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        loop {
            let mut length = 0;
            loop {
                let mut line = String::new();
                assert!(self.from.read_line(&mut line).unwrap() > 0, "the server ended");
                if line.trim().is_empty() {
                    break;
                }
                if let Some(n) = line.strip_prefix("Content-Length:") {
                    length = n.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            self.from.read_exact(&mut body).unwrap();
            let msg: Value = serde_json::from_slice(&body).unwrap();
            if msg["method"] == "window/workDoneProgress/create" {
                self.send(json!({"jsonrpc": "2.0", "id": msg["id"], "result": null}));
            }
            if msg["method"] == "$/progress" {
                if let Some(message) = msg["params"]["value"]["message"].as_str() {
                    self.progress.push(message.to_string());
                }
            }
            if msg["id"] == id && msg.get("method").is_none() {
                return msg;
            }
        }
    }

    pub fn root_status(&mut self) -> Value {
        self.ask("ridx/status", json!({}))["roots"][0].clone()
    }

    /// The status once nothing is pending.
    pub fn settled(&mut self) -> Value {
        self.status_when(|status| status["pendingChanges"] == false && status["building"] == false)
    }

    pub fn status_when(&mut self, is_it: impl Fn(&Value) -> bool) -> Value {
        let started = Instant::now();
        loop {
            let status = self.root_status();
            if is_it(&status) {
                return status;
            }
            assert!(started.elapsed() < Duration::from_secs(120), "{status}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Writes `file` and reports it, as an editor does that watches the files.
    pub fn write(&mut self, file: &Path, text: &str) {
        std::fs::write(file, text).unwrap();
        let uri = ridx::lsp::protocol::path_to_uri(file.to_str().unwrap());
        self.send(json!({ "jsonrpc": "2.0", "method": "workspace/didChangeWatchedFiles", "params": { "changes": [{ "uri": uri, "type": 2 }] } }));
    }

    /// The status once an index of `text` is loaded, the one that `file` gets. A run can begin and end between two looks at the status.
    pub fn save(&mut self, file: &Path, text: &str) -> Value {
        let before = self.root_status()["generation"].clone();
        self.write(file, text);
        self.status_when(|status| status["generation"] != before && status["pendingChanges"] == false && status["building"] == false)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
