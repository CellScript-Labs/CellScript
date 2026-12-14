//! Packed member hints use the parsed access path and the active document's
//! local wire schemas. An unrelated variable with the same spelling must
//! never acquire a witness offset.
use super::positions::is_ident_char;
use super::{position_to_offset, type_to_string, CompletionItem, CompletionItemKind, LspServer, Position};
use crate::ast::{Expr, FieldAccessExpr, Type};
use crate::error::Span;
use crate::lexer::token::{Token, TokenKind};
use crate::wire;

pub(super) struct Access {
    pub(super) span: Span,
    operation: &'static str,
    root: Type,
    parents: Vec<String>,
}

impl Access {
    pub(super) fn at(expr: &Expr, field: &FieldAccessExpr, tokens: &[Token]) -> Option<Self> {
        let (operation, call, mut parents) = wire::access_path(expr)?;
        let [root @ Type::Named(_)] = call.type_args.as_slice() else { return None };
        if call.args.len() != 2 || !call.arg_labels.is_empty() {
            return None;
        }
        parents.pop()?;
        // The postfix parser records the next token after each member.
        // Bind the hint to the actual name, even across line breaks.
        let after = tokens.partition_point(|token| token.span.start < field.span.start);
        let member = tokens[..after].iter().rev().find(|token| token.kind != TokenKind::Newline)?;
        if member.text != field.field {
            return None;
        }
        Some(Self { span: member.span, operation, root: root.clone(), parents })
    }
}

pub(super) struct Members {
    pub(super) span: Span,
    pub(super) declaration: Option<Span>,
    pub(super) items: Vec<CompletionItem>,
}

impl LspServer {
    pub(super) fn wire_members(&self, uri: &str, position: Position) -> Option<Members> {
        let source = self.documents.get(uri)?;
        let offset = position_to_offset(source, position)?;
        let start = source[..offset].trim_end_matches(is_ident_char).len();
        // Avoid acquiring a workspace snapshot for unrelated completions.
        if !source[..start].trim_end().ends_with('.') {
            return None;
        }
        let index = self.view_index(uri)?;
        let access = index.wire_sites.get(&start)?;
        // An invalid wire receiver cannot fall through to ordinary member
        // lookup, which may find a same-named type from another module.
        let members =
            wire::members(index.local_records(), access.operation, &access.root, &access.parents, access.span).unwrap_or_default();
        let spelling = source.get(access.span.start..access.span.end)?;
        let declaration = members.iter().find(|member| member.field.name == spelling).map(|member| member.field.span);
        let mut owner = type_to_string(&access.root);
        for field in &access.parents {
            owner.push('.');
            owner.push_str(field);
        }
        let items = members
            .into_iter()
            .map(|member| {
                let end = member.offset + member.width;
                let name = &member.field.name;
                let ty = type_to_string(&member.field.ty);
                let result = if access.operation == wire::FITS { "bool" } else { ty.as_str() };
                let behavior = match access.operation {
                    wire::FITS => format!("Selecting this field checks that {end} bytes fit from the base. The guard reads no bytes."),
                    wire::DECODE => {
                        format!("The decoder reads all {} bytes in declaration order before selecting a field.", member.record_width)
                    }
                    _ => "Selecting this field reads only its encoded bytes. A nested projection selects its own extent.".to_owned(),
                };
                CompletionItem {
                    label: name.clone(),
                    kind: CompletionItemKind::Field,
                    detail: Some(format!("{owner}.{name} → {result}")),
                    documentation: Some(format!(
                        "Packed `{ty}` at offset {} from the record base, width {} bytes. {behavior}",
                        member.offset, member.width
                    )),
                    insert_text: Some(name.clone()),
                }
            })
            .collect();
        Some(Members { span: access.span, declaration, items })
    }
}
