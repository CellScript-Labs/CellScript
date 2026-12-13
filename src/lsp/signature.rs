use super::positions::{is_ident_char, offset_to_position, position_to_offset, word_at_offset};
use super::{
    action_outputs_to_string, param_to_string, type_to_string, LspServer, ParameterInformation, ParameterLabel, Position, Range,
    SignatureHelp, SignatureInformation,
};
use crate::ast::{visit_calls_in_stmts, Expr, Item};
use std::collections::HashMap;

impl LspServer {
    pub(super) fn argument_label_completion(&self, uri: &str, position: Position) -> Option<String> {
        let source = self.documents.get(uri)?;
        let offset = position_to_offset(source, position)?;
        let start = source[..offset]
            .char_indices()
            .rev()
            .find(|(_, char)| !is_ident_char(*char))
            .map_or(0, |(index, char)| index + char.len_utf8());
        if !source[..start].trim_end().ends_with(['(', ',']) || source.len() > crate::MAX_SOURCE_BYTES {
            return None;
        }
        let prefix = &source[start..offset];
        // Ask the ordinary parser where a label would bind. This preserves its
        // delimiter, generic-call and all-or-none rules while a label is typed.
        let probe = format!("{}__label: __argument{}", &source[..start], &source[offset..]);
        let module = crate::frontend::parse_diagnostics(&probe, self.document_edition(uri)).ok()?;
        let mut completion = None;
        for item in &module.items {
            let body = match item {
                Item::Function(function) => &function.body,
                Item::Action(action) => &action.body,
                Item::Lock(lock) => &lock.body,
                _ => continue,
            };
            visit_calls_in_stmts(body, &mut |call| {
                let Expr::Identifier(name) = call.func.as_ref() else { return };
                let Some(position) = call.arg_labels.iter().position(|(_, span)| span.start == start) else { return };
                let local = match name.rsplit_once("::") {
                    Some((owner, local)) if owner == module.name => local,
                    Some(_) => return,
                    None => name.as_str(),
                };
                if !module.allows_argument_labels(local) {
                    return;
                }
                let Some(function) = module.items.iter().find_map(|item| match item {
                    Item::Function(function) if function.name == local => Some(function),
                    _ => None,
                }) else {
                    return;
                };
                if let Some(parameter) = function.params.get(position)
                    && parameter.name.starts_with(prefix)
                    && call.arg_labels.iter().take(position).zip(&function.params).all(|((label, _), param)| *label == param.name)
                {
                    completion = Some(parameter.name.clone());
                }
            });
        }
        completion
    }

    pub fn parameter_inlay_hints(&self, uri: &str, range: Range) -> Vec<(Position, String)> {
        let Some(source) = self.documents.get(uri) else { return Vec::new() };
        let Some(ast) = self.ast_cache.get(uri) else { return Vec::new() };
        let (Some(start), Some(end)) = (position_to_offset(source, range.start), position_to_offset(source, range.end)) else {
            return Vec::new();
        };
        let local = ast
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(function) => Some((function.name.as_str(), function.params.as_slice())),
                Item::Action(action) => Some((action.name.as_str(), action.params.as_slice())),
                Item::Lock(lock) => Some((lock.name.as_str(), lock.params.as_slice())),
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let mut index = None;
        let mut hints = Vec::new();
        for item in &ast.items {
            let body = match item {
                Item::Function(function) => &function.body,
                Item::Action(action) => &action.body,
                Item::Lock(lock) => &lock.body,
                _ => continue,
            };
            visit_calls_in_stmts(body, &mut |call| {
                let Expr::Identifier(name) = call.func.as_ref() else { return };
                if !call.arg_labels.is_empty() || !call.arg_spans.iter().any(|span| (start..end).contains(&span.start)) {
                    return;
                }
                let imported;
                let params = if let Some(params) = local.get(name.as_str()) {
                    *params
                } else {
                    imported =
                        index.get_or_insert_with(|| self.view_index(uri)).as_ref().and_then(|index| index.resolve_function(name));
                    match &imported {
                        Some(crate::resolve::FunctionDef::Function(function)) => &function.params,
                        Some(crate::resolve::FunctionDef::Action(action)) => &action.params,
                        Some(crate::resolve::FunctionDef::Lock(lock)) => &lock.params,
                        None => return,
                    }
                };
                if call.args.len() != params.len() {
                    return;
                }
                for ((arg, span), param) in call.args.iter().zip(&call.arg_spans).zip(params) {
                    if (start..end).contains(&span.start) && !matches!(arg, Expr::Identifier(name) if name == &param.name) {
                        hints.push((span.start, format!("{}:", param.name)));
                    }
                }
            });
        }
        hints.sort_by_key(|(offset, _)| *offset);
        hints.into_iter().map(|(offset, label)| (offset_to_position(source, offset), label)).collect()
    }

    pub fn signature_help(&self, uri: &str, position: Position) -> Option<SignatureHelp> {
        let content = self.documents.get(uri)?;
        let offset = position_to_offset(content, position)?;

        let (call_name, active_param) = self.find_call_at_offset(content, offset)?;

        let signature_info = self.find_signature(uri, &call_name)?;

        Some(SignatureHelp { signatures: vec![signature_info], active_signature: Some(0), active_parameter: Some(active_param) })
    }

    fn find_call_at_offset(&self, content: &str, offset: usize) -> Option<(String, u32)> {
        let before = &content[..offset];
        let paren_pos = before.rfind('(')?;

        let _before_paren = &content[..paren_pos];
        let func_name = word_at_offset(content, paren_pos)?.to_string();

        let args_part = &content[paren_pos + 1..offset];
        let active_param = args_part.chars().filter(|c| *c == ',').count() as u32;

        Some((func_name, active_param))
    }

    fn find_signature(&self, uri: &str, name: &str) -> Option<SignatureInformation> {
        if let Some(ast) = self.ast_cache.get(uri)
            && let Some(info) = self.find_signature_in_items(&ast.items, name)
        {
            return Some(info);
        }

        for module in self.workspace_modules(uri).iter() {
            if let Some(info) = self.find_signature_in_items(&module.ast.items, name) {
                return Some(info);
            }
        }

        None
    }

    fn find_signature_in_items(&self, items: &[Item], name: &str) -> Option<SignatureInformation> {
        for item in items {
            match item {
                Item::Action(a) if a.name == name => {
                    let params: Vec<ParameterInformation> = a
                        .params
                        .iter()
                        .map(|p| ParameterInformation { label: ParameterLabel::Simple(param_to_string(p)), documentation: None })
                        .collect();
                    let return_type = if !a.outputs.is_empty() {
                        action_outputs_to_string(&a.outputs)
                    } else {
                        a.return_type.as_ref().map(type_to_string).unwrap_or_default()
                    };
                    let label = format!(
                        "action {}({}) -> {}",
                        a.name,
                        params
                            .iter()
                            .map(|p| match &p.label {
                                ParameterLabel::Simple(s) => s.clone(),
                                ParameterLabel::Labelled { left, right } => format!("{}:{}", left, right),
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        return_type
                    );
                    return Some(SignatureInformation { label, documentation: a.doc_comment.clone(), parameters: params });
                }
                Item::Function(f) if f.name == name => {
                    let params: Vec<ParameterInformation> = f
                        .params
                        .iter()
                        .map(|p| ParameterInformation { label: ParameterLabel::Simple(param_to_string(p)), documentation: None })
                        .collect();
                    let return_type = f.return_type.as_ref().map(type_to_string).unwrap_or_default();
                    let label = format!(
                        "fn {}({}) -> {}",
                        f.name,
                        params
                            .iter()
                            .map(|p| match &p.label {
                                ParameterLabel::Simple(s) => s.clone(),
                                ParameterLabel::Labelled { left, right } => format!("{}:{}", left, right),
                            })
                            .collect::<Vec<_>>()
                            .join(", "),
                        return_type
                    );
                    return Some(SignatureInformation { label, documentation: f.doc_comment.clone(), parameters: params });
                }
                Item::Lock(l) if l.name == name => {
                    let params: Vec<ParameterInformation> = l
                        .params
                        .iter()
                        .map(|p| ParameterInformation { label: ParameterLabel::Simple(param_to_string(p)), documentation: None })
                        .collect();
                    let label = format!(
                        "lock {}({})",
                        l.name,
                        params
                            .iter()
                            .map(|p| match &p.label {
                                ParameterLabel::Simple(s) => s.clone(),
                                ParameterLabel::Labelled { left, right } => format!("{}:{}", left, right),
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    );
                    return Some(SignatureInformation { label, documentation: None, parameters: params });
                }
                _ => {}
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parameter_hints_follow_nested_generic_arguments_and_utf16_positions() {
        let source = r#"module hints;
pub fn identity<T: fixed_value>(value: T) -> T { value }
pub fn sum(left: u64, right: u64) -> u64 { left + right }
pub action run(witness right: u64) -> u64 {
    return sum(/* 🦀 */ identity::<u64>(7), right);
}
"#;
        let uri = "file:///parameter-hints.cell";
        let mut server = LspServer::new();
        server.open_document(uri.to_string(), source.to_string());
        let call = source.find("identity::<u64>(7)").unwrap();
        let literal = call + "identity::<u64>(".len();
        let hints = server.parameter_inlay_hints(
            uri,
            Range { start: offset_to_position(source, call), end: offset_to_position(source, source.len()) },
        );
        assert_eq!(
            hints,
            vec![(offset_to_position(source, call), "left:".to_string()), (offset_to_position(source, literal), "value:".to_string()),]
        );
        assert_eq!(hints[0].0.character, 24);
        assert!(server
            .parameter_inlay_hints(uri, Range { start: offset_to_position(source, 0), end: offset_to_position(source, call) })
            .is_empty());
    }
}
