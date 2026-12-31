/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Show the check of each group of targets behind required features, including its progress in the LSP log.

use std::io::{self, BufReader, IsTerminal, Read, Write};
use std::process::{Command, Output, Stdio};

pub(crate) const EXTRA_START: &str = "  Extra targets  : ";
pub(crate) const EXTRA_MARK: &str = "  Extra check    : ";

/// One invocation checks all targets of a package that need the same features.
pub(super) fn label(args: &[String], number: usize, count: usize) -> String {
    let package = args.windows(2).find(|w| w[0] == "-p").map_or("", |w| w[1].as_str());
    let targets = args.windows(2).filter(|w| matches!(w[0].as_str(), "--example" | "--test" | "--bench" | "--bin"));
    let names: Vec<_> = targets.map(|w| format!("{} {}", &w[0][2..], w[1])).collect();
    format!("{number}/{count} {package} {}", names.join(", "))
}

/// Cargo writes the JSON we need on stdout. Drain stderr concurrently so neither pipe can fill up.
pub(super) fn cargo_output(cmd: &mut Command, label: &str) -> io::Result<Output> {
    // Cargo sees a pipe. A terminal needs the bar, and the LSP already requests it for its log.
    let terminal = io::stderr().is_terminal();
    if terminal && std::env::var_os("CARGO_TERM_PROGRESS_WHEN").is_none() {
        cmd.env("CARGO_TERM_PROGRESS_WHEN", "always").env("CARGO_TERM_PROGRESS_WIDTH", "100");
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let pipe = child.stderr.take().expect("piped stderr");
    let label = label.to_owned();
    let reader = std::thread::spawn(move || {
        let mut err = io::stderr();
        let label = (!terminal).then_some(label.as_str());
        relay(pipe, &mut err, label)
    });
    let output = child.wait_with_output();
    let stderr = reader.join().map_err(|_| io::Error::other("reading the extra check's progress"))??;
    Ok(Output { stderr, ..output? })
}

/// Keep Cargo's bytes for failure reporting. In a log, repeat the name on progress lines so
/// the server still sees it when the start of a long check is outside the tail it reads.
fn relay(input: impl Read, out: &mut impl Write, label: Option<&str>) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut start = 0;
    for byte in BufReader::new(input).bytes() {
        let byte = byte?;
        bytes.push(byte);
        if matches!(byte, b'\r' | b'\n') {
            let line = &bytes[start..];
            // Cargo can put colour escapes before and after the word Building.
            let progress = || std::str::from_utf8(line).is_ok_and(|s| s.contains("Building") && s.contains("] "));
            if let Some(label) = label.filter(|_| byte == b'\r' && progress()) {
                let _ = write!(out, "{EXTRA_MARK}{label} | ");
            }
            // Even when the client stopped reading, drain both pipes and collect the result.
            let _ = out.write_all(line);
            start = bytes.len();
        }
    }
    let _ = out.write_all(&bytes[start..]);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_check_names_all_its_targets() {
        let args: Vec<_> = "check --keep-going -p pkg --example demo --test it --features f".split(' ').map(String::from).collect();
        assert_eq!(label(&args, 2, 3), "2/3 pkg example demo, test it");
    }

    #[test]
    fn progress_reaches_the_log_and_keeps_the_original_diagnostics() {
        let input = b"    Building [=>] 1/2: a\rwarning: Building here\r\nerror: could not compile `app` (lib)\n\xff";
        let mut log = Vec::new();
        assert_eq!(relay(&input[..], &mut log, Some("1/1 pkg test it")).unwrap(), input);
        let label = format!("{EXTRA_MARK}1/1 pkg test it | ");
        assert_eq!(log, [label.as_bytes(), input].concat());
        let mut terminal = Vec::new();
        assert_eq!(relay(&input[..], &mut terminal, None).unwrap(), input);
        assert_eq!(terminal, input);
    }

    #[test]
    fn a_coloured_cargo_progress_line_keeps_its_target() {
        let input = b"\x1b[1m\x1b[36m    Building\x1b[0m [=>   ] 3/9: serde\r";
        let mut log = Vec::new();
        assert_eq!(relay(&input[..], &mut log, Some("2/3 pkg example demo")).unwrap(), input);
        assert!(log.starts_with(format!("{EXTRA_MARK}2/3 pkg example demo | ").as_bytes()));
    }

    #[test]
    fn an_interrupted_read_still_drains_the_pipe() {
        struct Interrupted(bool);
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                if !self.0 {
                    self.0 = true;
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(0)
            }
        }
        let input = b"part ".as_slice().chain(Interrupted(false)).chain(b"two\n".as_slice());
        let mut log = Vec::new();
        assert_eq!(relay(input, &mut log, None).unwrap(), b"part two\n");
        assert_eq!(log, b"part two\n");
    }
}
