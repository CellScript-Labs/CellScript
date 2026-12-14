//! Resolve the error namespace only after a mapped guard. Variants are
//! module-local and can share names with ordinary bindings and enum cases.
use super::positions::is_ident_char;
use super::{position_to_offset, CompletionItem, CompletionItemKind, LspServer, Members, Position};
use crate::ast::ProtocolFailure;
use crate::lexer::token::{Token, TokenKind};
use crate::runtime_errors::CellScriptRuntimeError;

fn variant_item(failure: &ProtocolFailure) -> CompletionItem {
    let mut documentation = "Maps the failed guard. An earlier read or helper failure retains its own identity.".to_owned();
    if let Ok(code) = u64::try_from(failure.exit)
        && let Some(runtime) = CellScriptRuntimeError::from_code(code)
    {
        documentation.push_str(&format!(
            " The runtime also assigns this byte to `{}`. The exit alone cannot identify which site ran.",
            runtime.name()
        ));
    }
    CompletionItem {
        label: failure.variant.clone(),
        kind: CompletionItemKind::EnumMember,
        detail: Some(format!("{} → Script exit {}", failure.qualified_name(), failure.exit)),
        documentation: Some(documentation),
        insert_text: Some(failure.variant.clone()),
    }
}

fn mapped_owner(tokens: &[Token], start: usize) -> Option<&str> {
    let boundary = tokens.partition_point(|token| token.span.start < start);
    let mut previous = tokens[..boundary].iter().rev().filter(|token| token.kind != TokenKind::Newline);
    if previous.next()?.kind != TokenKind::ColonColon {
        return None;
    }
    let owner = previous.next()?;
    (previous.next()?.kind == TokenKind::Else).then_some(owner.text.as_str())
}

impl LspServer {
    pub(super) fn failure_members(&self, uri: &str, position: Position) -> Option<Members> {
        let source = self.documents.get(uri).filter(|s| s.len() <= crate::MAX_SOURCE_BYTES)?;
        let offset = position_to_offset(source, position)?;
        let start = source[..offset].trim_end_matches(is_ident_char).len();
        let Some(module) = self.ast_cache.get(uri) else {
            // A draft such as `require ... else Amount::` has no complete
            // AST. Parse only the header and error declarations for hints.
            if !source[..start].trim_end().ends_with("::") {
                return None;
            }
            let tokens = crate::lexer::lex(source).ok()?;
            let name = mapped_owner(&tokens, start)?;
            let (_, _, declarations) = crate::parser::Parser::new(&tokens).parse_module_prelude().ok()?;
            let owner = declarations.iter().find(|decl| decl.name == name)?;
            let span = tokens.get(tokens.partition_point(|token| token.span.start < start))?.span;
            if start != offset && span.start != start {
                return None;
            }
            return Some(Members { span, declaration: None, items: owner.variants.iter().map(variant_item).collect() });
        };
        let spelling = source.get(start..offset)?;
        if module.failure_abi.is_empty()
            || !module.failure_abi.iter().flat_map(|decl| &decl.variants).any(|v| v.variant.starts_with(spelling))
        {
            return None;
        }
        let index = self.view_index(uri)?;
        let token = index.tokens.get(index.tokens.partition_point(|token| token.span.start < start))?;
        if token.span.start != start {
            return None;
        }
        let mut sites = module.failure_abi.iter().flat_map(|decl| &decl.variants).zip(&index.failure_variants);
        let (variant, location) = if let Some(owner) = mapped_owner(&index.tokens, start) {
            sites.find(|(variant, _)| variant.name == owner && variant.variant == token.text)?
        } else {
            sites.find(|(_, site)| site.start == start)?
        };
        let owner = module.failure_abi.iter().find(|decl| decl.name == variant.name)?;
        Some(Members { span: token.span, declaration: Some(*location), items: owner.variants.iter().map(variant_item).collect() })
    }
}
