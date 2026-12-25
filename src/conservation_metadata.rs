mod control_flow;
mod exact_arithmetic;
mod explicit_pools;
mod guarded_updates;

use exact_arithmetic::Key;

use super::pool_metadata::{
    create_field_matches_param, create_pattern_field_is_alias, create_pattern_field_is_type_hash_of, ir_operands_same_verifier_source,
    launch_distribution_amount_count, launch_distribution_sum_coupling_is_checked, output_pool_pattern,
    pool_checked_invariant_guard_names, pool_launch_token_lp_supply_invariant_is_checked, pool_output_param_admission_is_checked,
    pool_output_param_constant_product_pricing_is_checked, pool_output_param_fee_accounting_is_checked,
    pool_swap_a_for_b_admission_is_checked, pool_swap_a_for_b_constant_product_pricing_is_checked,
    pool_swap_a_for_b_fee_accounting_is_checked,
};
use super::pool_transaction_requirements::body_assert_invariant_count;
use super::runtime_availability::{
    metadata_can_verify_create_output_fields, metadata_can_verify_output_lock, metadata_layout_fixed_scalar_width,
    MetadataPreludeAvailability,
};
use super::schema_metadata::named_type_name;
use super::verifier_obligations::{MetadataFieldAlias, MetadataU64Source, TransactionResourceObligation};
use super::{ast, ir, MetadataTypeLayouts};
use std::collections::{BTreeSet, HashMap};

pub(super) fn body_resource_conservation_obligations(
    name: &str,
    body: &ir::IrBody,
    source_dispositions: &[ir::IrSourceDisposition],
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    params: &[ir::IrParam],
    resource_policies: &crate::metadata_layout::ResourcePolicies,
    flow_states: &HashMap<String, Vec<String>>,
    flow_state_fields: &HashMap<String, String>,
) -> Vec<TransactionResourceObligation> {
    let resource_param_types = params
        .iter()
        .filter_map(|param| {
            let type_name = named_type_name(&param.ty)?;
            (resource_policies.get(type_name) == Some(&crate::metadata_layout::ResourcePolicy::default()))
                .then_some((param.binding.id, type_name.to_string()))
        })
        .collect::<HashMap<_, _>>();
    if resource_param_types.is_empty() {
        return Vec::new();
    }

    let mut consumed_params: HashMap<String, Vec<ir::IrVar>> = HashMap::new();
    let mut created_outputs: HashMap<String, Vec<ir::CreatePattern>> = HashMap::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            match instruction {
                ir::IrInstruction::Consume { operand: ir::IrOperand::Var(var) } => {
                    let type_name = resource_param_types.get(&var.id).cloned().or_else(|| {
                        named_type_name(&var.ty)
                            .filter(|type_name| {
                                resource_policies.get(*type_name) == Some(&crate::metadata_layout::ResourcePolicy::default())
                            })
                            .map(str::to_string)
                    });
                    if let Some(type_name) = type_name {
                        consumed_params.entry(type_name).or_default().push(var.clone());
                    }
                }
                ir::IrInstruction::Create { pattern, .. }
                    if matches!(pattern.operation.as_str(), "create" | "output")
                        && resource_policies.get(&pattern.ty) == Some(&crate::metadata_layout::ResourcePolicy::default()) =>
                {
                    created_outputs.entry(pattern.ty.clone()).or_default().push(pattern.clone());
                }
                _ => {}
            }
        }
    }
    for pattern in &body.consume_set {
        if pattern.operation != "consume" {
            continue;
        }
        let Some(param) = params.iter().find(|param| param.name == pattern.binding) else {
            continue;
        };
        let Some(type_name) = named_type_name(&param.ty) else {
            continue;
        };
        if resource_policies.get(type_name) != Some(&crate::metadata_layout::ResourcePolicy::default()) {
            continue;
        }
        let entry = consumed_params.entry(type_name.to_string()).or_default();
        if !entry.iter().any(|var| var.id == param.binding.id || var.name == param.binding.name) {
            entry.push(param.binding.clone());
        }
    }
    for pattern in &body.create_set {
        if !matches!(pattern.operation.as_str(), "create" | "output")
            || resource_policies.get(&pattern.ty) != Some(&crate::metadata_layout::ResourcePolicy::default())
        {
            continue;
        }
        let entry = created_outputs.entry(pattern.ty.clone()).or_default();
        if !entry.iter().any(|candidate| candidate.binding == pattern.binding) {
            entry.push(pattern.clone());
        }
    }

    let type_names = consumed_params.keys().chain(created_outputs.keys()).cloned().collect::<BTreeSet<_>>();
    type_names
        .iter()
        .filter_map(|type_name| {
            let consumed = consumed_params.get(type_name).cloned().unwrap_or_default();
            let created = created_outputs.get(type_name).cloned().unwrap_or_default();
            if consumed.is_empty() || created.is_empty() {
                return None;
            }
            let fields = type_layouts
                .get(type_name)
                .map(|layouts| layouts.keys().cloned().collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>().join(", "))
                .unwrap_or_else(|| "<unknown>".to_string());
            let checked_detail = explicit_pools::checked_detail(body, source_dispositions, type_name, &consumed, &created)
                .filter(|_| {
                    created.iter().all(|pattern| {
                        metadata_can_verify_create_output_fields(pattern, type_layouts, availability)
                            && metadata_can_verify_output_lock(pattern, availability)
                    })
                })
                .or_else(|| {
                    resource_conservation_checked_detail(
                        name,
                        body,
                        type_layouts,
                        availability,
                        params,
                        type_name,
                        &consumed,
                        &created,
                        &fields,
                        flow_states,
                        flow_state_fields,
                    )
                });
            Some(TransactionResourceObligation {
                category: "transaction-invariant",
                feature: format!("resource-conservation:{}", type_name),
                status: if checked_detail.is_some() { "checked-runtime" } else { "runtime-required" },
                detail: checked_detail.unwrap_or_else(|| {
                    format!(
                        "Prove '{}' conservation (inputs {}, outputs {}), resource-conservation=runtime-required",
                        type_name,
                        consumed.len(),
                        created.len()
                    )
                }),
            })
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn resource_conservation_checked_detail(
    name: &str,
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    params: &[ir::IrParam],
    type_name: &str,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
    fields: &str,
    flow_states: &HashMap<String, Vec<String>>,
    flow_state_fields: &HashMap<String, String>,
) -> Option<String> {
    if consumed.len() == 1
        && created.len() == 1
        && resource_conservation_pair_is_checked(body, type_layouts, availability, &consumed[0], &created[0])
    {
        return Some(format!(
            "Compiler-emitted runtime verifier checks one consumed '{}' Input is preserved into one created Output; resource-conservation=checked-runtime; fields: {}",
            type_name, fields
        ));
    }

    if resource_conservation_updated_successor_is_checked(
        body,
        type_layouts,
        availability,
        params,
        consumed,
        created,
        flow_states,
        flow_state_fields,
    ) {
        return Some(format!(
            "Compiler-emitted runtime verifier checks one consumed '{}' Input is preserved into one created Output with verifier-checked field updates derived from the consumed Input; resource-conservation=checked-runtime; fields: {}",
            type_name, fields
        ));
    }

    if resource_conservation_pairs_are_checked(body, type_layouts, availability, consumed, created) {
        return Some(format!(
            "Compiler-emitted runtime verifier checks {} consumed '{}' Inputs are preserved into {} paired Outputs; resource-conservation=checked-runtime; fields: {}",
            consumed.len(),
            type_name,
            created.len(),
            fields
        ));
    }

    if resource_conservation_amount_merge_is_checked(body, type_layouts, availability, consumed, created) {
        return Some(format!(
            "Compiler-emitted runtime verifier checks {} consumed '{}' Inputs are merged into one created Output by a verifier-recomputed u64 amount sum; resource-conservation=checked-runtime; fields: amount",
            consumed.len(),
            type_name
        ));
    }

    if resource_conservation_amount_split_is_checked(body, type_layouts, availability, consumed, created) {
        return Some(format!(
            "Compiler-emitted runtime verifier checks one consumed '{}' Input is split across {} created Outputs by a verifier-recomputed u64 amount subtraction with matching split outputs; resource-conservation=checked-runtime; fields: amount",
            type_name,
            created.len()
        ));
    }

    if resource_conservation_amm_swap_is_checked(name, body, type_layouts, availability, type_name, consumed, created) {
        return Some(format!(
            "Compiler-emitted AMM verifier checks one consumed '{}' input is exchanged for one created output through Pool symbol admission, fee accounting, and constant-product pricing; resource-conservation=checked-runtime; fields: amount, symbol",
            type_name
        ));
    }

    if resource_conservation_launch_token_is_checked(name, body, type_layouts, availability, params, type_name, consumed, created) {
        return Some(format!(
            "Compiler-emitted launch verifier checks '{}' issuance through MintAuthority minted supply, distribution plus pool-seed bounds, paired-token Pool reserve accounting, and verifier-covered created token outputs; resource-conservation=checked-runtime; fields: amount, symbol",
            type_name
        ));
    }

    None
}

fn resource_conservation_pair_is_checked(
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    consumed: &ir::IrVar,
    created: &ir::CreatePattern,
) -> bool {
    if !metadata_can_verify_create_output_fields(created, type_layouts, availability)
        || !metadata_can_verify_output_lock(created, availability)
    {
        return false;
    }
    let aliases = metadata_field_aliases(body);
    created.fields.iter().all(|(field, operand)| {
        let ir::IrOperand::Var(var) = operand else {
            return false;
        };
        aliases.get(&var.id).is_some_and(|alias| alias.root_id == consumed.id && alias.field == field.as_str())
    })
}

fn resource_conservation_updated_successor_is_checked(
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    params: &[ir::IrParam],
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
    flow_states: &HashMap<String, Vec<String>>,
    flow_state_fields: &HashMap<String, String>,
) -> bool {
    if consumed.len() != 1 || created.len() != 1 {
        return false;
    }
    let created = &created[0];
    if !metadata_can_verify_create_output_fields(created, type_layouts, availability)
        || !metadata_can_verify_output_lock(created, availability)
    {
        return false;
    }
    let aliases = metadata_field_aliases(body);
    let sources = metadata_u64_sources(body);
    let consumed_id = consumed[0].id;
    created.fields.iter().all(|(field, operand)| {
        // A constant for the type's flow-state field is a declared state
        // assignment (`transition lock.state: Pending -> Claimed`). The
        // state-graph rules check it, and complete output-field admission
        // binds its codec and actual value.
        if matches!(operand, ir::IrOperand::Const(_))
            && super::verifier_obligations::is_flow_state_field(&created.ty, field, flow_states, flow_state_fields)
        {
            return true;
        }
        // A literal names no predecessor value: `amount: 999999999` after
        // `consume` would mint, not preserve. A reviewed reset has to state
        // its update as an expression of the consumed Input.
        let ir::IrOperand::Var(var) = operand else { return false };
        // Preserved verbatim: a pure alias of the same field on the consumed
        // input.
        if aliases.get(&var.id).is_some_and(|alias| alias.root_id == consumed_id && alias.field == *field) {
            return true;
        }
        // A resolved tag-only enum is a checked state/value assignment, not a
        // quantity update. Complete output-field admission above already binds
        // its actual value and one-byte codec. Requiring u64 predecessor roots
        // would reject the supported enum transition path before codegen.
        if named_type_name(&var.ty).is_some_and(|name| type_layouts.enum_fixed_sizes.get(name) == Some(&1)) {
            return true;
        }
        // Updated: the consumed input's own field exactly once, plus literal
        // addends (`note.amount + 1`), so the create's field check verifies
        // the update against the consumed input. A leaf read twice doubles
        // the amount, and a subtraction, a repeated leaf, or a value with no
        // field leaf is left to the guarded updates below.
        if var.ty != ir::IrType::U64 {
            return false;
        }
        sources.get(&var.id).is_some_and(|source| {
            let mut leaves = 0;
            updated_from_consumed_field(source, consumed_id, field, &mut leaves) && leaves == 1
        }) || guarded_updates::checked(body, params, consumed_id, field, var, created)
    })
}

/// Whether every part of `source` is the consumed input's `field` or a
/// literal, counting the field reads. Addition by a literal can only wrap
/// downward, from `u64::MAX` to a small value; a subtraction could wrap
/// upward and is never tracked here.
fn updated_from_consumed_field(source: &MetadataU64Source, consumed_id: usize, field: &str, leaves: &mut usize) -> bool {
    match source {
        MetadataU64Source::Field(alias) if alias.root_id == consumed_id && alias.field == field => {
            *leaves += 1;
            true
        }
        MetadataU64Source::Const(_) => true,
        MetadataU64Source::Add(left, right) => {
            updated_from_consumed_field(left, consumed_id, field, leaves)
                && updated_from_consumed_field(right, consumed_id, field, leaves)
        }
        MetadataU64Source::Field(_) | MetadataU64Source::Sub(_, _) => false,
    }
}

fn resource_conservation_pairs_are_checked(
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
) -> bool {
    if consumed.len() < 2 || consumed.len() != created.len() {
        return false;
    }
    let mut unmatched = consumed.iter().collect::<Vec<_>>();
    for output in created {
        let Some(index) =
            unmatched.iter().position(|input| resource_conservation_pair_is_checked(body, type_layouts, availability, input, output))
        else {
            return false;
        };
        unmatched.remove(index);
    }
    unmatched.is_empty()
}

fn resource_conservation_amount_merge_is_checked(
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
) -> bool {
    if consumed.len() < 2 || created.len() != 1 {
        return false;
    }
    let created = &created[0];
    if !metadata_can_verify_create_output_fields(created, type_layouts, availability)
        || !metadata_can_verify_output_lock(created, availability)
        || !resource_conservation_has_u64_amount_field(type_layouts, &created.ty)
    {
        return false;
    }
    let Some((_, operand)) = created.fields.iter().find(|(field, _)| field == "amount") else {
        return false;
    };
    let ir::IrOperand::Var(var) = operand else {
        return false;
    };

    // `u64` addition wraps silently. The sum is conservation only where an
    // enforced comparison proves each addition cannot overflow.
    let Some(use_block) = single_create_block(body, created) else {
        return false;
    };
    let sources = exact_u64_sources(body, use_block);
    let Some(source) = sources.get(&var.id) else {
        return false;
    };
    let mut source_roots = Vec::new();
    // Every leaf is one consumed Input's amount exactly once: a constant
    // addend or a repeated Input is not a merge.
    if !metadata_u64_source_collect_field_roots(source, "amount", &mut source_roots) {
        return false;
    }
    source_roots.sort_unstable();
    let mut consumed_roots = consumed.iter().map(|var| var.id).collect::<Vec<_>>();
    consumed_roots.sort_unstable();
    source_roots == consumed_roots && resource_conservation_created_identity_fields_are_checked(body, consumed, created)
}

fn resource_conservation_amount_split_is_checked(
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
) -> bool {
    if consumed.len() != 1 || created.len() < 2 {
        return false;
    }
    if !resource_conservation_has_single_u64_amount_field(type_layouts, &created[0].ty) {
        return false;
    }
    if !created.iter().all(|pattern| {
        metadata_can_verify_create_output_fields(pattern, type_layouts, availability)
            && metadata_can_verify_output_lock(pattern, availability)
            && resource_conservation_has_single_u64_amount_field(type_layouts, &pattern.ty)
            && pattern.fields.len() == 1
            && pattern.fields.first().is_some_and(|(field, _)| field == "amount")
    }) {
        return false;
    }

    let amount_operands = created.iter().filter_map(|pattern| pattern.fields.first().map(|(_, operand)| operand)).collect::<Vec<_>>();
    let mut sources_by_block = HashMap::<ir::BlockId, HashMap<usize, MetadataU64Source>>::new();
    let mut split_remainders = Vec::new();
    for (index, operand) in amount_operands.iter().enumerate() {
        // `u64` subtraction wraps silently. The remainder is conservation only
        // where an enforced comparison proves each difference cannot underflow.
        let Some(use_block) = single_create_block(body, &created[index]) else {
            continue;
        };
        let sources = sources_by_block.entry(use_block).or_insert_with(|| exact_u64_sources(body, use_block));
        let Some(source) = metadata_u64_source_for_operand(operand, sources) else {
            continue;
        };
        let Some(subtrahends) = metadata_u64_source_collect_amount_split_subtrahends(&source, consumed[0].id) else {
            continue;
        };
        split_remainders.push((index, subtrahends));
    }
    if split_remainders.len() != 1 {
        return false;
    }

    let (remainder_index, subtrahends) = split_remainders.remove(0);
    let Some(remainder_block) = single_create_block(body, &created[remainder_index]) else {
        return false;
    };
    let sources = &sources_by_block[&remainder_block];
    let mut unmatched_outputs = amount_operands
        .iter()
        .enumerate()
        .filter_map(|(index, operand)| (index != remainder_index).then_some(canonical_metadata_operand(operand, sources)))
        .collect::<Vec<_>>();
    if unmatched_outputs.len() != subtrahends.len() {
        return false;
    }
    for subtrahend in subtrahends {
        let Some(position) = unmatched_outputs.iter().position(|operand| ir_operands_same_verifier_source(operand, &subtrahend))
        else {
            return false;
        };
        unmatched_outputs.remove(position);
    }
    unmatched_outputs.is_empty()
}

fn resource_conservation_amm_swap_is_checked(
    name: &str,
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    type_name: &str,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
) -> bool {
    if name != "swap_a_for_b" || type_name != "Token" || consumed.len() != 1 || created.len() != 1 {
        return false;
    }
    let created = &created[0];
    if created.ty != "Token"
        || !metadata_can_verify_create_output_fields(created, type_layouts, availability)
        || !metadata_can_verify_output_lock(created, availability)
    {
        return false;
    }
    if let Some(pool_pattern) = body.mutate_set.iter().find(|pattern| pattern.binding == "pool" && pattern.ty == "Pool") {
        return pool_swap_a_for_b_admission_is_checked(
            name,
            pool_pattern,
            body,
            &pool_checked_invariant_guard_names(name, "mutation-invariants", body_assert_invariant_count(body)),
            type_layouts,
            availability,
        ) && pool_swap_a_for_b_fee_accounting_is_checked(name, pool_pattern, body, type_layouts)
            && pool_swap_a_for_b_constant_product_pricing_is_checked(name, pool_pattern, body, type_layouts, availability);
    }

    let Some(pool_output) = output_pool_pattern(body) else {
        return false;
    };
    let admission = pool_output_param_admission_is_checked(name, pool_output, body, type_layouts, availability);
    let fee = pool_output_param_fee_accounting_is_checked(name, pool_output, body, type_layouts);
    let pricing = pool_output_param_constant_product_pricing_is_checked(name, pool_output, created, body, type_layouts, availability);
    admission && fee && pricing
}

#[allow(clippy::too_many_arguments)]
fn resource_conservation_launch_token_is_checked(
    name: &str,
    body: &ir::IrBody,
    type_layouts: &MetadataTypeLayouts,
    availability: &MetadataPreludeAvailability,
    params: &[ir::IrParam],
    type_name: &str,
    consumed: &[ir::IrVar],
    created: &[ir::CreatePattern],
) -> bool {
    if name != "launch_token"
        || type_name != "Token"
        || consumed.len() != 1
        || consumed.first().is_none_or(|var| var.name != "pool_paired_token")
    {
        return false;
    }
    let Some(distribution_param) = params.iter().find(|param| param.name == "distribution") else {
        return false;
    };
    let Some(distribution_len) = launch_distribution_amount_count(&distribution_param.ty) else {
        return false;
    };
    if created.len() != distribution_len + 1 {
        return false;
    }
    if !created.iter().all(|pattern| {
        pattern.ty == "Token"
            && matches!(pattern.operation.as_str(), "create" | "output")
            && metadata_can_verify_create_output_fields(pattern, type_layouts, availability)
            && metadata_can_verify_output_lock(pattern, availability)
            && create_field_matches_param(pattern, "symbol", "symbol", params, type_layouts, availability, 8)
    }) {
        return false;
    }
    if !launch_distribution_sum_coupling_is_checked(body, params, availability) {
        return false;
    }
    let Some((_, auth_pattern)) = body.create_set.iter().enumerate().find(|(_, pattern)| pattern.ty == "MintAuthority") else {
        return false;
    };
    if !create_field_matches_param(auth_pattern, "token_symbol", "symbol", params, type_layouts, availability, 8)
        || !create_field_matches_param(auth_pattern, "minted", "initial_mint", params, type_layouts, availability, 8)
    {
        return false;
    }
    let Some((_, pool_pattern)) =
        body.create_set.iter().enumerate().find(|(_, pattern)| pattern.ty == "Pool" && pattern.binding == "pool")
    else {
        return false;
    };
    if !create_field_matches_param(pool_pattern, "token_a_symbol", "symbol", params, type_layouts, availability, 8)
        || !create_field_matches_param(pool_pattern, "reserve_a", "pool_seed_amount", params, type_layouts, availability, 8)
        || !create_field_matches_param(pool_pattern, "fee_rate_bps", "fee_rate_bps", params, type_layouts, availability, 2)
        || !create_pattern_field_is_alias(body, pool_pattern, "token_b_symbol", "pool_paired_token", "symbol")
        || !create_pattern_field_is_alias(body, pool_pattern, "reserve_b", "pool_paired_token", "amount")
        || !create_pattern_field_is_type_hash_of(body, pool_pattern, "token_a_type", "dist0")
        || !create_pattern_field_is_type_hash_of(body, pool_pattern, "token_b_type", "pool_paired_token")
    {
        return false;
    }
    let Some((_, lp_pattern)) =
        body.create_set.iter().enumerate().find(|(_, pattern)| pattern.ty == "LPReceipt" && pattern.binding == "lp_receipt")
    else {
        return false;
    };
    metadata_can_verify_create_output_fields(lp_pattern, type_layouts, availability)
        && pool_launch_token_lp_supply_invariant_is_checked(name, pool_pattern, body, type_layouts, availability)
}

fn resource_conservation_has_single_u64_amount_field(type_layouts: &MetadataTypeLayouts, type_name: &str) -> bool {
    let Some(layouts) = type_layouts.get(type_name) else {
        return false;
    };
    if layouts.len() != 1 {
        return false;
    }
    layouts.get("amount").is_some_and(|layout| layout.ty == ir::IrType::U64 && metadata_layout_fixed_scalar_width(layout) == Some(8))
}

fn resource_conservation_has_u64_amount_field(type_layouts: &MetadataTypeLayouts, type_name: &str) -> bool {
    type_layouts
        .get(type_name)
        .and_then(|layouts| layouts.get("amount"))
        .is_some_and(|layout| layout.ty == ir::IrType::U64 && metadata_layout_fixed_scalar_width(layout) == Some(8))
}

fn resource_conservation_created_identity_fields_are_checked(
    body: &ir::IrBody,
    consumed: &[ir::IrVar],
    created: &ir::CreatePattern,
) -> bool {
    let creates = create_blocks(body, created);
    if creates.is_empty() {
        return false;
    }
    let aliases = metadata_field_aliases(body);
    let blocks = body.blocks.iter().map(|block| (block.id.0, block)).collect::<HashMap<_, _>>();
    // An identity check must hold on every path into each block that
    // creates the output. One inside a conditional, or on one branch, does
    // not: the other path reaches the create unchecked.
    let equalities = metadata_asserted_field_guards(body, &aliases)
        .into_iter()
        .filter(|(_, guarded)| creates.iter().all(|create| control_flow::dominates(body, &blocks, guarded.0, create.0)))
        .map(|(equality, _)| equality)
        .collect::<BTreeSet<_>>();
    let consumed_roots = consumed.iter().map(|var| var.id).collect::<BTreeSet<_>>();

    created.fields.iter().all(|(field, operand)| {
        if field == "amount" {
            return true;
        }
        let ir::IrOperand::Var(var) = operand else {
            return false;
        };
        let Some(alias) = aliases.get(&var.id) else {
            return false;
        };
        if alias.field != *field || !consumed_roots.contains(&alias.root_id) {
            return false;
        }
        consumed.iter().all(|root| {
            root.id == alias.root_id || equalities.contains(&canonical_metadata_field_equality(alias.root_id, field, root.id, field))
        })
    })
}

pub(super) fn metadata_asserted_field_equalities(
    body: &ir::IrBody,
    aliases: &HashMap<usize, MetadataFieldAlias>,
) -> BTreeSet<(usize, String, usize, String)> {
    metadata_asserted_field_guards(body, aliases).into_iter().map(|(equality, _)| equality).collect()
}

/// Each field equality a `require` proved, with the block it guards: the
/// comparison's true edge is the only way in, and its false edge exits.
fn metadata_asserted_field_guards(
    body: &ir::IrBody,
    aliases: &HashMap<usize, MetadataFieldAlias>,
) -> Vec<((usize, String, usize, String), ir::BlockId)> {
    // A condition local that several instructions write asserted none of
    // them alone.
    let mut eq_by_var = HashMap::<usize, Option<(usize, String, usize, String)>>::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            if let ir::IrInstruction::Binary {
                dest,
                op: ast::BinaryOp::Eq,
                left: ir::IrOperand::Var(left),
                right: ir::IrOperand::Var(right),
            } = instruction
            {
                let equality = match (aliases.get(&left.id), aliases.get(&right.id)) {
                    (Some(left_alias), Some(right_alias)) => Some(canonical_metadata_field_equality(
                        left_alias.root_id,
                        &left_alias.field,
                        right_alias.root_id,
                        &right_alias.field,
                    )),
                    _ => None,
                };
                if eq_by_var.insert(dest.id, equality.clone()).is_some_and(|previous| previous != equality) {
                    eq_by_var.insert(dest.id, None);
                }
            }
        }
    }

    let mut guarded = Vec::new();
    for block in &body.blocks {
        let Some((cond, success)) = control_flow::exclusive_guard(body, block) else {
            continue;
        };
        if let Some(Some(equality)) = eq_by_var.get(&cond.id) {
            guarded.push((equality.clone(), success));
        }
    }
    guarded
}

/// The one block that creates `pattern`. A pattern created on either of two
/// branches has no single place where its proofs must hold.
fn single_create_block(body: &ir::IrBody, pattern: &ir::CreatePattern) -> Option<ir::BlockId> {
    let [block] = create_blocks(body, pattern)[..] else {
        return None;
    };
    Some(block)
}

fn create_blocks(body: &ir::IrBody, pattern: &ir::CreatePattern) -> Vec<ir::BlockId> {
    body.blocks
        .iter()
        .filter(|block| {
            block.instructions.iter().any(|instruction| {
                created_pattern(instruction)
                    .is_some_and(|candidate| candidate.binding == pattern.binding && candidate.ty == pattern.ty)
            })
        })
        .map(|block| block.id)
        .collect()
}

/// The output an instruction creates, whatever its lifecycle operation.
fn created_pattern(instruction: &ir::IrInstruction) -> Option<&ir::CreatePattern> {
    match instruction {
        ir::IrInstruction::Create { pattern, .. }
        | ir::IrInstruction::CreateUnique { pattern, .. }
        | ir::IrInstruction::ReplaceUnique { pattern, .. } => Some(pattern),
        _ => None,
    }
}

/// A local that holds a literal stands for it, so `fee` and `5` match.
fn canonical_metadata_operand(operand: &ir::IrOperand, sources: &HashMap<usize, MetadataU64Source>) -> ir::IrOperand {
    match operand {
        ir::IrOperand::Var(var) => match sources.get(&var.id) {
            Some(MetadataU64Source::Const(value)) => ir::IrOperand::Const(ir::IrConst::U64(*value)),
            _ => operand.clone(),
        },
        _ => operand.clone(),
    }
}

pub(super) fn canonical_metadata_field_equality(
    left_root: usize,
    left_field: &str,
    right_root: usize,
    right_field: &str,
) -> (usize, String, usize, String) {
    let left = (left_root, left_field.to_string());
    let right = (right_root, right_field.to_string());
    if left <= right {
        (left.0, left.1, right.0, right.1)
    } else {
        (right.0, right.1, left.0, left.1)
    }
}

pub(super) fn block_returns_error(body: &ir::IrBody, block_id: ir::BlockId) -> bool {
    body.blocks.iter().find(|block| block.id == block_id).is_some_and(
        |block| matches!(block.terminator, ir::IrTerminator::Return(Some(ir::IrOperand::Const(ir::IrConst::U64(code)))) if code != 0),
    )
}

pub(super) fn metadata_field_aliases(body: &ir::IrBody) -> HashMap<usize, MetadataFieldAlias> {
    let singly_defined = control_flow::singly_defined_locals(body);
    let mut aliases = HashMap::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            // Any other write ends the provenance the destination held:
            // after `amount = token.amount; amount = witness`, `amount` is
            // no longer a field of `token`.
            for dest in ir::defined_locals(instruction).into_iter().flatten() {
                aliases.remove(&dest.id);
            }
            // A local that several instructions or branches write has no
            // single provenance: a create may see any of its values, and a
            // value copied from it inherits that doubt.
            let Some(dest) = ir::defined_locals(instruction).into_iter().flatten().find(|dest| singly_defined.contains(&dest.id))
            else {
                continue;
            };
            match instruction {
                ir::IrInstruction::FieldAccess { obj: ir::IrOperand::Var(obj), field, .. } => {
                    let alias = aliases.get(&obj.id).cloned().map_or_else(
                        || MetadataFieldAlias { root_id: obj.id, root_name: obj.name.clone(), field: field.clone() },
                        |parent: MetadataFieldAlias| MetadataFieldAlias {
                            root_id: parent.root_id,
                            root_name: parent.root_name,
                            field: format!("{}.{}", parent.field, field),
                        },
                    );
                    aliases.insert(dest.id, alias);
                }
                ir::IrInstruction::Move { src: ir::IrOperand::Var(src), .. } => {
                    if let Some(alias) = aliases.get(&src.id).cloned() {
                        aliases.insert(dest.id, alias);
                    }
                }
                _ => {}
            }
        }
    }
    aliases
}

fn metadata_u64_sources(body: &ir::IrBody) -> HashMap<usize, MetadataU64Source> {
    build_u64_sources(body, None)
}

/// The sources that reach the create in `use_block`. A `u64` sum or
/// difference stays untracked unless an enforced comparison proves it cannot
/// wrap there; a `u128` value must pass a guarded narrowing cast.
fn exact_u64_sources(body: &ir::IrBody, use_block: ir::BlockId) -> HashMap<usize, MetadataU64Source> {
    build_u64_sources(body, Some(use_block))
}

/// `None` keeps the provenance of every value. `Some(block)` keeps only the
/// values whose arithmetic is proven exact there. Comparisons name their
/// operands by provenance, so that pass resolves them against a complete one.
fn build_u64_sources(body: &ir::IrBody, use_block: Option<ir::BlockId>) -> HashMap<usize, MetadataU64Source> {
    let (provenance, exactness) = match use_block {
        None => (None, None),
        Some(use_block) => {
            let provenance = build_u64_sources(body, None);
            let exactness = exact_arithmetic::Exactness::new(body, use_block, &provenance);
            (Some(provenance), Some(exactness))
        }
    };
    let singly_defined = control_flow::singly_defined_locals(body);
    let aliases = metadata_field_aliases(body);
    let mut sources = HashMap::new();
    // Exact `u128` values, and the `u64` operand each plain widening holds.
    let mut wide = HashMap::<usize, MetadataU64Source>::new();
    let mut widened = HashMap::<usize, ir::IrOperand>::new();
    for block in &body.blocks {
        for instruction in &block.instructions {
            // Any other write ends the provenance the destination held:
            // after `amount = token.amount; amount = witness`, `amount` is
            // no longer the consumed Input's amount.
            for dest in ir::defined_locals(instruction).into_iter().flatten() {
                sources.remove(&dest.id);
                wide.remove(&dest.id);
                widened.remove(&dest.id);
            }
            // A local that several instructions or branches write has no
            // single provenance: a create may see any of its values, and a
            // value computed from it inherits that doubt.
            let Some(dest) = ir::defined_locals(instruction).into_iter().flatten().find(|dest| singly_defined.contains(&dest.id))
            else {
                continue;
            };
            match instruction {
                ir::IrInstruction::FieldAccess { obj: ir::IrOperand::Var(obj), field, .. } if dest.ty == ir::IrType::U64 => {
                    let alias = aliases.get(&dest.id).cloned().unwrap_or_else(|| MetadataFieldAlias {
                        root_id: obj.id,
                        root_name: obj.name.clone(),
                        field: field.clone(),
                    });
                    sources.insert(dest.id, MetadataU64Source::Field(alias));
                }
                ir::IrInstruction::LoadConst { value: ir::IrConst::U64(value), .. } if dest.ty == ir::IrType::U64 => {
                    sources.insert(dest.id, MetadataU64Source::Const(*value));
                }
                ir::IrInstruction::Binary { op: ast::BinaryOp::Add, left, right, .. } if dest.ty == ir::IrType::U64 => {
                    // A constant addend is part of the value. An amount plus a
                    // literal is not that amount, so nothing is dropped here.
                    if let (Some(left_source), Some(right_source)) =
                        (metadata_u64_source_for_operand(left, &sources), metadata_u64_source_for_operand(right, &sources))
                        && exactness.as_ref().is_none_or(|proof| {
                            let left_key = metadata_key(left, provenance.as_ref(), &sources);
                            let right_key = metadata_key(right, provenance.as_ref(), &sources);
                            let sum = Key::Sum(Box::new(left_key.clone()), Box::new(right_key.clone()));
                            proof.add_is_exact(&sum, &left_key, &right_key)
                        })
                    {
                        sources.insert(dest.id, MetadataU64Source::Add(Box::new(left_source), Box::new(right_source)));
                    }
                }
                ir::IrInstruction::Binary { op: ast::BinaryOp::Sub, left, right, .. } if dest.ty == ir::IrType::U64 => {
                    if let Some(left_source) = metadata_u64_source_for_operand(left, &sources)
                        && exactness.as_ref().is_none_or(|proof| {
                            proof.sub_is_exact(
                                &metadata_key(left, provenance.as_ref(), &sources),
                                &metadata_key(right, provenance.as_ref(), &sources),
                            )
                        })
                    {
                        sources.insert(
                            dest.id,
                            MetadataU64Source::Sub(Box::new(left_source), canonical_metadata_operand(right, &sources)),
                        );
                    }
                }
                // Sums of `u64` values cannot overflow `u128`.
                ir::IrInstruction::Binary {
                    op: ast::BinaryOp::Add,
                    left: ir::IrOperand::Var(left),
                    right: ir::IrOperand::Var(right),
                    ..
                } if dest.ty == ir::IrType::U128 => {
                    if let (Some(left), Some(right)) = (wide.get(&left.id), wide.get(&right.id)) {
                        wide.insert(dest.id, MetadataU64Source::Add(Box::new(left.clone()), Box::new(right.clone())));
                    }
                }
                ir::IrInstruction::Binary {
                    op: ast::BinaryOp::Sub,
                    left: ir::IrOperand::Var(left),
                    right: ir::IrOperand::Var(right),
                    ..
                } if dest.ty == ir::IrType::U128 => {
                    if let (Some(left), Some(subtrahend)) = (wide.get(&left.id), widened.get(&right.id)) {
                        wide.insert(dest.id, MetadataU64Source::Sub(Box::new(left.clone()), subtrahend.clone()));
                    }
                }
                ir::IrInstruction::Move { src: ir::IrOperand::Var(src), .. } => match (&dest.ty, &src.ty) {
                    (ir::IrType::U64, ir::IrType::U64) => {
                        if let Some(source) = sources.get(&src.id).cloned() {
                            sources.insert(dest.id, source);
                        }
                    }
                    // Widening a `u64` value to `u128` loses nothing.
                    (ir::IrType::U128, ir::IrType::U64) => {
                        widened.insert(dest.id, ir::IrOperand::Var(src.clone()));
                        if let Some(source) = sources.get(&src.id).cloned() {
                            wide.insert(dest.id, source);
                        }
                    }
                    // Narrowing keeps the value only behind a checked cast of a
                    // value nothing has reassigned since.
                    (ir::IrType::U64, ir::IrType::U128) => {
                        if singly_defined.contains(&src.id)
                            && exactness.as_ref().is_some_and(|proof| proof.narrowing_is_guarded(src))
                            && let Some(source) = wide.get(&src.id).cloned()
                        {
                            sources.insert(dest.id, source);
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }
    sources
}

/// The exactness proofs name operands by the provenance of the whole body.
fn metadata_key(
    operand: &ir::IrOperand,
    provenance: Option<&HashMap<usize, MetadataU64Source>>,
    sources: &HashMap<usize, MetadataU64Source>,
) -> Key {
    Key::of_operand(operand, provenance.unwrap_or(sources))
}

fn metadata_u64_source_for_operand(operand: &ir::IrOperand, sources: &HashMap<usize, MetadataU64Source>) -> Option<MetadataU64Source> {
    match operand {
        ir::IrOperand::Var(var) => sources.get(&var.id).cloned(),
        ir::IrOperand::Const(ir::IrConst::U64(value)) => Some(MetadataU64Source::Const(*value)),
        _ => None,
    }
}

fn metadata_u64_source_collect_field_roots(source: &MetadataU64Source, field: &str, roots: &mut Vec<usize>) -> bool {
    match source {
        MetadataU64Source::Field(alias) if alias.field == field => {
            roots.push(alias.root_id);
            true
        }
        MetadataU64Source::Field(_) | MetadataU64Source::Const(_) => false,
        MetadataU64Source::Add(left, right) => {
            metadata_u64_source_collect_field_roots(left, field, roots) && metadata_u64_source_collect_field_roots(right, field, roots)
        }
        MetadataU64Source::Sub(_, _) => false,
    }
}

fn metadata_u64_source_collect_amount_split_subtrahends(
    source: &MetadataU64Source,
    consumed_root: usize,
) -> Option<Vec<ir::IrOperand>> {
    match source {
        MetadataU64Source::Field(alias) if alias.root_id == consumed_root && alias.field == "amount" => Some(Vec::new()),
        MetadataU64Source::Sub(left, right) => {
            let mut subtrahends = metadata_u64_source_collect_amount_split_subtrahends(left, consumed_root)?;
            subtrahends.push(right.clone());
            Some(subtrahends)
        }
        MetadataU64Source::Field(_) | MetadataU64Source::Const(_) | MetadataU64Source::Add(_, _) => None,
    }
}
