// SPDX-License-Identifier: MIT
//! Compile separately against 281689b635185c3b939cc960f8def00fcff739cb.
//! The live compiler never parses a retired declaration. Only the pinned
//! compiler knows which unmodified names were exported.
use cellscript::{
    ast::{Item, Visibility},
    frontend::parse_document,
    lexer::token::TokenKind as K,
    syntax::SyntaxKind,
    CURRENT_EDITION,
};
use std::{
    env, fs,
    io::{self, BufRead},
    path::{Component, Path},
};

fn migrate(path: &str, source: &str) -> Result<String, String> {
    let doc = parse_document(source, CURRENT_EDITION).map_err(|e| e.to_string())?;
    let nodes = doc.syntax.nodes.iter().filter(|n| n.kind == SyntaxKind::Item).skip(doc.ast.failure_abi.len()).collect::<Vec<_>>();
    if nodes.len() != doc.ast.items.len() {
        return Err("ambiguous declaration ranges".into());
    }
    let mut edits = Vec::new();
    let mut names = std::collections::BTreeSet::new();
    for (node, item) in nodes.into_iter().zip(&doc.ast.items) {
        let Some(name) = item.name() else { continue };
        if !names.insert(name) {
            return Err(format!("duplicate declaration {name}"));
        }
        let tokens = doc
            .syntax
            .tokens
            .iter()
            .filter(|t| t.span.start >= node.span.start && t.span.start < node.span.end && !matches!(t.kind, K::Newline))
            .collect::<Vec<_>>();
        let mut i = 0;
        while tokens.get(i).is_some_and(|t| t.kind == K::Pound) {
            i += 1;
            if tokens.get(i).is_none_or(|t| t.kind != K::LBracket) {
                return Err("unresolved attribute".into());
            }
            let mut level = 1;
            i += 1;
            while level != 0 {
                match tokens.get(i).ok_or("unclosed attribute")?.kind {
                    K::LBracket => level += 1,
                    K::RBracket => level -= 1,
                    _ => {}
                }
                i += 1;
            }
        }
        let first = *tokens.get(i).ok_or("empty declaration")?;
        let visibility = doc.ast.visibility_of(name);
        let mut prefix = "";
        match (visibility, &first.kind) {
            (Visibility::ImplicitPublic, _) => prefix = "pub ",
            (Visibility::Public | Visibility::Package, K::Public) => {
                edits.push((first.span.start, first.span.end, "pub".to_owned()));
                i += if visibility == Visibility::Package { 4 } else { 1 };
            }
            (Visibility::Private, K::Private) => {
                let end = first.span.end + usize::from(source[first.span.end..].starts_with(' '));
                edits.push((first.span.start, end, String::new()));
                i += 1;
            }
            (Visibility::Private, _) => {}
            _ => return Err(format!("visibility mismatch on {name}")),
        }
        let keyword = *tokens.get(i).ok_or("missing declaration keyword")?;
        let mut claim = String::new();
        let mut policy = String::new();
        match item {
            Item::Shared(_) => policy = " contention(shared)".into(),
            Item::Receipt(r) if r.claim_output.is_some() => {
                let arrow = *tokens.get(i + 2).filter(|t| t.kind == K::Arrow).ok_or("missing claim result")?;
                let end = tokens
                    .iter()
                    .skip(i + 3)
                    .find(|t| {
                        matches!(t.kind, K::Has | K::LBrace)
                            || matches!(t.text.as_str(), "identity" | "with_default_hash_type" | "with_capacity_floor")
                    })
                    .ok_or("ambiguous claim header")?;
                let ty = r.claim_output.as_ref().unwrap();
                if !matches!(ty, cellscript::ast::Type::Named(_)) {
                    return Err(format!("review non-Cell claim result on {name}"));
                }
                claim = ty.source_text();
                let raw = source[arrow.span.end..end.span.start].trim_start();
                // Preserve a final line break after a line comment.
                let result = if raw.contains("//") { raw } else { raw.trim_end() };
                policy = format!(" claim_to({result})");
                edits.push((arrow.span.start, end.span.start, String::new()));
            }
            _ => {}
        }
        let kind = &keyword.text;
        println!("{path}\t{}\t{name}\t{kind}\t{}\t{claim}", doc.ast.name, visibility.as_str());
        if matches!(item, Item::Shared(_) | Item::Receipt(_)) {
            edits.push((keyword.span.start, keyword.span.end, format!("{prefix}resource")));
            if !policy.is_empty() {
                let stop = tokens
                    .iter()
                    .skip(i + 2)
                    .find(|t| {
                        t.kind == K::LBrace || matches!(t.text.as_str(), "identity" | "with_default_hash_type" | "with_capacity_floor")
                    })
                    .ok_or("unclosed resource header")?;
                let at =
                    if !claim.is_empty() && !tokens.iter().take_while(|t| t.span.start < stop.span.start).any(|t| t.kind == K::Has) {
                        tokens[i + 1].span.end
                    } else {
                        tokens.iter().rev().find(|t| t.span.end <= stop.span.start).ok_or("incomplete policy")?.span.end
                    };
                edits.push((at, at, policy));
            }
        } else if !prefix.is_empty() {
            edits.push((keyword.span.start, keyword.span.start, prefix.into()));
        }
    }
    // Preserve the evaluation order of already materialized transcript
    // columns. More complex arguments require manual review of first failure.
    let tokens = doc.syntax.tokens.iter().filter(|t| t.kind != K::Newline).collect::<Vec<_>>();
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(token.text.as_str(), "transaction_blake2b_personalized" | "transaction_blake2b_gather")
            || i < 2
            || tokens[i - 2].text != "ckb"
            || tokens[i - 1].kind != K::ColonColon
            || tokens.get(i + 1).is_none_or(|t| t.kind != K::LParen)
        {
            continue;
        }
        let args = tokens.get(i + 2..i + 6).ok_or("incomplete transcript call")?;
        if !matches!(args[0].kind, K::Identifier(_))
            || args[1].kind != K::Comma
            || !matches!(args[2].kind, K::Identifier(_))
            || args[3].kind != K::Comma
            || i >= 3 && tokens[i - 3].kind == K::ColonColon
        {
            return Err(format!("review transcript span expressions at line {}", token.span.line));
        }
        edits.push((args[0].span.start, args[0].span.start, "(".into()));
        edits.push((args[2].span.end, args[2].span.end, ")".into()));
    }
    edits.sort();
    let mut output = source.to_string();
    let mut last = source.len();
    for (start, end, text) in edits.into_iter().rev() {
        if end > last || source.get(start..end).is_none() {
            return Err("invalid or overlapping UTF-8 spans".into());
        }
        output.replace_range(start..end, &text);
        last = start;
    }
    Ok(output)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dest = env::args().nth(1).ok_or("pass a new output directory and pipe in project-relative paths")?;
    let mut failed = false;
    for line in io::stdin().lock().lines() {
        let file = line?;
        let path = Path::new(&file);
        if !path.components().all(|c| matches!(c, Component::Normal(_)))
            || path.extension().is_none_or(|x| x != "cell")
            || file.contains('\t')
        {
            return Err(format!("unsupported source path {file}").into());
        }
        let source = fs::read_to_string(path)?;
        match migrate(&file, &source) {
            Ok(output) => {
                let target = Path::new(&dest).join(path);
                fs::create_dir_all(target.parent().unwrap())?;
                if target.exists() {
                    if fs::read_to_string(&target)? != output {
                        return Err(format!("refusing to overwrite {}", target.display()).into());
                    }
                } else {
                    fs::write(target, output)?;
                }
            }
            Err(error) => {
                eprintln!("{file}\t{error}");
                failed = true;
            }
        }
    }
    if failed {
        return Err("unresolved inputs, output is incomplete".into());
    }
    Ok(())
}
