/*
 * rust-intelligence — Ultra-fast, zero-memory code intelligence for Rust
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/rust-intelligence
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `ridx parse` command.

use crate::indexer::direct::interface::is_doc_comment;
use colored::*;
use ridx_syntax::tree::Node;
use ridx_syntax::{parse, SyntaxTree};
use std::io::{self, BufWriter, ErrorKind, Write};

fn fail(message: String) -> ! {
    eprintln!("{}: {message}", "Error".red().bold());
    std::process::exit(1);
}

/// Reads Rust source from stdin and writes its syntax tree to stdout.
pub fn cmd_parse() {
    let src = io::read_to_string(io::stdin()).unwrap_or_else(|e| fail(format!("cannot read the source from stdin: {e}")));
    let mut out = BufWriter::new(io::stdout().lock());
    match write_tree(&parse(&src), &mut out).and_then(|()| out.flush()) {
        // A reader that closes the pipe early, as `head` does, has what it wanted.
        Err(e) if e.kind() != ErrorKind::BrokenPipe => fail(format!("cannot write the tree: {e}")),
        _ => {}
    }
}

/// Writes a line for each node and each token of `tree`, below the node it is in. Without recursion, as the depth is up
/// to the source.
pub(crate) fn write_tree(tree: &SyntaxTree<'_>, out: &mut impl Write) -> io::Result<()> {
    let mut open: Vec<&Node> = Vec::new();
    let mut next = 0;
    for (id, node) in tree.nodes.iter().enumerate() {
        while let Some(done) = open.pop_if(|n| n.subtree_end as usize <= id) {
            write_tokens(tree, &mut next, done.end, open.len() + 1, out)?;
        }
        write_tokens(tree, &mut next, node.first, open.len(), out)?;
        // A node without tokens is at the next one. `SyntaxTree::range` can have it before the node it is in.
        let start = tree.tokens.get(next).map_or(tree.src.len(), |t| t.start as usize);
        let end = if node.first < node.end { tree.tokens[node.end as usize - 1].end as usize } else { start };
        indent(open.len(), out)?;
        writeln!(out, "{:?}@{start}..{end}", node.kind)?;
        open.push(node);
    }
    while let Some(done) = open.pop() {
        write_tokens(tree, &mut next, done.end, open.len() + 1, out)?;
    }
    Ok(())
}

/// Writes the tokens from `next` up to `end`.
fn write_tokens(tree: &SyntaxTree<'_>, next: &mut usize, end: u32, depth: usize, out: &mut impl Write) -> io::Result<()> {
    while *next < end as usize {
        let token = tree.tokens[*next];
        let text = token.text(tree.src);
        indent(depth, out)?;
        match text.as_bytes() {
            [_, _, b'!', ..] if is_doc_comment(text) => write!(out, "InnerDocComment")?,
            _ if is_doc_comment(text) => write!(out, "OuterDocComment")?,
            _ => write!(out, "{:?}", token.kind)?,
        }
        // `Debug` escapes every line break, so a token is one line.
        writeln!(out, "@{}..{} {text:?}", token.start, token.end)?;
        *next += 1;
    }
    Ok(())
}

fn indent(depth: usize, out: &mut impl Write) -> io::Result<()> {
    (0..depth).try_for_each(|_| out.write_all(b"  "))
}
