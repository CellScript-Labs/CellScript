// SPDX-License-Identifier: MIT
//! Offline reader. Compile against a8f085f596d1e89c4434d5e16d873b8326a66ea2.
use cellscript::{ast::Item, frontend::parse_document, lexer::token::TokenKind as K, syntax::SyntaxKind, CURRENT_EDITION};
use std::{
    env, fs,
    io::{self, BufRead},
    path::{Component, Path},
};

fn migrate(path: &str, source: &str) -> Result<String, String> {
    let doc = parse_document(source, CURRENT_EDITION).map_err(|e| e.to_string())?;
    let nodes =
        doc.syntax.nodes.iter().filter(|node| node.kind == SyntaxKind::Item).skip(doc.ast.failure_abi.len()).collect::<Vec<_>>();
    if nodes.len() != doc.ast.items.len() {
        return Err("ambiguous declaration ranges".into());
    }
    let mut edits = Vec::new();
    for (node, item) in nodes.into_iter().zip(&doc.ast.items) {
        let Item::Resource(resource) = item else { continue };
        if !resource.shared_contention {
            continue;
        }
        let tokens = doc
            .syntax
            .tokens
            .iter()
            .filter(|t| t.span.start >= node.span.start && t.span.start < node.span.end && t.kind != K::Newline)
            .take_while(|t| t.kind != K::LBrace)
            .collect::<Vec<_>>();
        let mut matches = tokens
            .windows(4)
            .filter(|w| w[0].text == "contention" && w[1].kind == K::LParen && w[2].text == "shared" && w[3].kind == K::RParen);
        let marker = matches.next().ok_or("missing contention clause")?;
        if matches.next().is_some() {
            return Err("ambiguous contention clause".into());
        }
        // Token edits preserve interleaved comments and every field or identifier.
        for t in marker {
            let start = t.span.start;
            edits.push((start - usize::from(source[..start].ends_with(' ')), t.span.end));
        }
        println!("{path}\t{}\t{}\tremove-contention", doc.ast.name, resource.name);
    }
    let mut output = source.to_owned();
    for (start, end) in edits.into_iter().rev() {
        output.replace_range(start..end, "");
    }
    Ok(output)
}

include!("reader.rs");
