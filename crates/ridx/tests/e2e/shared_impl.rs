/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A reference-only header compiled separately by two crates.

use super::{to_uri, TestDispatcher, SUB_P11_COUNTER};
use ridx_format::{DefKind, IndexWriter, RawDefinition, RawReference};
use serde_json::json;
use std::fs;
use std::sync::atomic::Ordering;

#[test]
fn test_reference_only_shared_impl() {
    let id = SUB_P11_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("ridx_shared_impl_{}_{id}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let shared = dir.join("shared.rs");
    fs::write(&shared, "use super::{Read, Config};\nimpl Read for Config {}\n").unwrap();
    for krate in ["first", "second"] {
        let file = dir.join(format!("{krate}.rs"));
        fs::write(&file, "trait Read {}\nstruct Config;\nmod shared;\n").unwrap();
        let path = file.to_str().unwrap();
        let mut w = IndexWriter::new(krate, "0.1.0");
        w.set_unit_key(krate);
        for (kind, name, line, col, start) in [(DefKind::Trait, "Read", 1, 7, 6), (DefKind::Struct, "Config", 2, 8, 15)] {
            let len = name.len() as u32;
            let target = format!("{krate}::{name}");
            w.add_definition(RawDefinition {
                def_id: line,
                kind,
                visibility: 1,
                is_macro_expansion: false,
                name: name.into(),
                path: target.clone(),
                signature: None,
                file: path.into(),
                start_line: line,
                start_col: col,
                end_line: line,
                end_col: col + len,
            });
            w.add_reference(RawReference {
                file: shared.to_str().unwrap().into(),
                start_line: 2,
                start_col: start,
                end_line: 2,
                end_col: start + len,
                target_def_id: Some(line),
                target_path: target,
                target_unit: Some(krate.into()),
                target_file: Some(path.into()),
                target_line: line,
                target_col: col,
                kind,
                is_write: false,
                is_macro_expansion: false,
            });
        }
        w.write_to(&mut fs::File::create(dir.join(format!("{krate}.ridx"))).unwrap()).unwrap();
    }
    let mut dsp = TestDispatcher::new(dir.clone());
    for krate in ["first", "second"] {
        let uri = to_uri(&dir.join(format!("{krate}.rs")));
        let span = json!({"start":{"line":0,"character":6},"end":{"line":0,"character":10}});
        let item = json!({"uri":uri,"name":"Read","kind":11,"range":span,"selectionRange":span});
        assert!(dsp.dispatch(&json!({"jsonrpc":"2.0","id":81,"method":"typeHierarchy/subtypes","params":{"item":item}})));
        let response = dsp.parse_response();
        assert_eq!(response["result"].as_array().unwrap().len(), 1, "{krate}: {response}");
        assert_eq!(response["result"][0]["uri"], uri);
        assert_eq!(response["result"][0]["name"], "Config");
    }
}
