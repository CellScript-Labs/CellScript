//! Module-local business failures. Codes are CKB signed exit bytes, never a
//! source of authority. Resolve identities before cloning or specializing bodies.
use super::Parser;
use crate::ast::{FailureDeclaration, ProtocolFailure};
use crate::error::{CompileError, Result};
use crate::lexer::token::TokenKind;
use crate::syntax::SyntaxKind;
use std::collections::BTreeMap;

impl Parser<'_> {
    pub(super) fn parse_failure_abi(&mut self, module: &str) -> Result<Vec<FailureDeclaration>> {
        let mut declarations = Vec::new();
        let mut codes = BTreeMap::new();
        while self.ident_like_name().as_deref() == Some("error") {
            let span = self.current().span;
            self.advance();
            let name = self.parse_name()?;
            if self.failure_abi.contains_key(&name) {
                return Err(CompileError::new(format!("duplicate error declaration '{name}'"), span));
            }
            self.expect(TokenKind::LBrace)?;
            self.skip_newlines();
            let mut variants = Vec::new();
            let mut members = BTreeMap::new();
            while !self.check(&TokenKind::RBrace) {
                let site = self.current().span;
                let variant = self.parse_name()?;
                self.record_syntax_node(SyntaxKind::FailureVariant, self.previous_non_newline().span);
                self.expect(TokenKind::Eq)?;
                self.skip_newlines();
                let negative = self.check(&TokenKind::Minus);
                if negative {
                    self.advance();
                    self.skip_newlines();
                }
                let token = self.current();
                let TokenKind::Integer(magnitude) = token.kind else {
                    return Err(CompileError::new("expected a nonzero signed byte literal for a failure exit", token.span));
                };
                if magnitude == 0 || magnitude > if negative { 128 } else { 127 } {
                    return Err(CompileError::new("failure exit must be in -128..=-1 or 1..=127", token.span));
                }
                let value = magnitude as i16;
                let exit = if negative { -value } else { value } as i8;
                self.advance();
                let failure = ProtocolFailure { module: module.into(), name: name.clone(), variant: variant.clone(), exit };
                if members.insert(variant.clone(), failure.clone()).is_some() {
                    return Err(CompileError::new(format!("duplicate failure '{name}::{variant}'"), site));
                }
                if let Some(first) = codes.insert(exit, failure.qualified_name()) {
                    return Err(CompileError::new(format!("failure exit {exit} already belongs to '{first}'"), site));
                }
                variants.push(failure);
                self.expect_list_separator(TokenKind::RBrace)?;
            }
            self.expect(TokenKind::RBrace)?;
            if variants.is_empty() {
                return Err(CompileError::new("an error declaration requires at least one variant", span));
            }
            self.failure_abi.insert(name.clone(), members);
            declarations.push(FailureDeclaration { name, variants });
            self.record_syntax_node(SyntaxKind::Item, span);
            self.skip_newlines();
        }
        Ok(declarations)
    }

    pub(super) fn parse_failure_reference(&mut self) -> Result<ProtocolFailure> {
        let span = self.current().span;
        let name = self.parse_name()?;
        self.expect(TokenKind::ColonColon)?;
        let variant = self.parse_name()?;
        self.failure_abi
            .get(&name)
            .and_then(|members| members.get(&variant))
            .cloned()
            .ok_or_else(|| CompileError::new(format!("unknown failure '{name}::{variant}', declare it after the module header"), span))
    }
}
