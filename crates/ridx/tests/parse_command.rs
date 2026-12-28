/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `ridx parse` as a script runs it: source on stdin, the tree on stdout.

use std::io::Write;
use std::process::{Command, Output, Stdio};

/// Runs `ridx parse` in a new folder with `source` on stdin, and closes its stdout first if `reader_is_gone`.
fn parse(source: &[u8], reader_is_gone: bool) -> Output {
    let dir = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_ridx"))
        .arg("parse")
        .current_dir(dir.path())
        // No other program is found, so none can be needed.
        .env("PATH", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if reader_is_gone {
        drop(child.stdout.take());
    }
    // `parse` reads all of its input before it prints, so this cannot block on a full stdout.
    child.stdin.take().unwrap().write_all(source).unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0, "it writes no file");
    out
}

#[test]
fn test_the_tree_of_stdin_is_printed() {
    let out = parse(b"fn f( { // a\n", false);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    let tree = String::from_utf8(out.stdout).unwrap();
    assert!(tree.starts_with("SourceFile@0..13\n  Fn@0..7\n    Fn@0..2 \"fn\"\n"), "{tree}");
    assert!(tree.contains(" LineComment@8..12 \"// a\"\n"), "{tree}");
}

#[test]
fn test_input_that_is_not_utf8_is_an_error() {
    let out = parse(b"fn f() {} // \xff\n", false);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(String::from_utf8(out.stderr).unwrap().contains("UTF-8"));
}

#[test]
fn test_a_reader_that_closes_the_pipe_is_no_error() {
    let out = parse("fn f() {}\n".repeat(10_000).as_bytes(), true);
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
}
