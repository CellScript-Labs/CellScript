use super::*;
use crate::error::Span;
use crate::ir::IrConst;

enum Use {
    Local,
    Reassigned,
    AcrossBranch,
    OtherConsumer,
}

fn conversion(usage: Use) -> IrBody {
    let var = |id, name: &str, ty| IrVar { id, name: name.into(), ty };
    let tag = var(0, "tag", IrType::U64);
    let saved_tag = var(1, "saved_tag", IrType::U64);
    let amount = var(2, "amount", IrType::U64);
    let saved_amount = var(3, "saved_amount", IrType::U64);
    let wire = var(4, "wire", IrType::Named("Wire".into()));
    let wide = var(5, "wide", IrType::U128);
    let order = var(6, "order", IrType::Named("Order".into()));
    let read = |dest| IrInstruction::Call { dest: Some(dest), func: IrCallTarget::Function("read_word".into()), args: vec![] };
    let mut instructions = vec![
        read(tag.clone()),
        IrInstruction::Move { dest: saved_tag.clone(), src: IrOperand::Var(tag.clone()) },
        read(amount.clone()),
        IrInstruction::Move { dest: saved_amount.clone(), src: IrOperand::Var(amount.clone()) },
        IrInstruction::Tuple { dest: wire, fields: vec![IrOperand::Var(tag), IrOperand::Var(amount.clone())] },
    ];
    let mut blocks = vec![];
    match usage {
        Use::Local => {}
        Use::Reassigned => instructions.push(IrInstruction::LoadConst { dest: amount, value: IrConst::U64(9) }),
        Use::OtherConsumer => instructions.push(IrInstruction::Call {
            dest: None,
            func: IrCallTarget::Function("observe".into()),
            args: vec![IrOperand::Var(saved_amount.clone())],
        }),
        Use::AcrossBranch => {
            let condition = var(7, "condition", IrType::Bool);
            instructions.push(read(condition.clone()));
            blocks.push(IrBlock {
                id: BlockId(0),
                instructions: std::mem::take(&mut instructions),
                terminator: IrTerminator::Branch { cond: IrOperand::Var(condition), then_block: BlockId(2), else_block: BlockId(1) },
                failure: None,
            });
            blocks.push(IrBlock { id: BlockId(1), instructions: vec![], terminator: IrTerminator::Jump(BlockId(2)), failure: None });
        }
    }
    instructions.push(IrInstruction::Move { dest: wide.clone(), src: IrOperand::Var(saved_amount) });
    instructions.push(IrInstruction::Tuple { dest: order.clone(), fields: vec![IrOperand::Var(saved_tag), IrOperand::Var(wide)] });
    blocks.push(IrBlock {
        id: BlockId(blocks.len()),
        instructions,
        terminator: IrTerminator::Return(Some(IrOperand::Var(order))),
        failure: None,
    });
    let mut body = IrBody {
        parameter_spans: vec![],
        runtime_source_spans: vec![(2, 0, Span::new(12, 19, 2, 7))],
        source_bindings: vec![],
        cell_bindings: vec![],
        consume_set: vec![],
        read_refs: vec![],
        create_set: vec![],
        mutate_set: vec![],
        write_intents: vec![],
        bounded_collection_ops: vec![],
        borrow_regions: vec![],
        trusted_external_calls: vec![],
        enforced_claims: vec![],
        materialized_branches: vec![],
        zk_origins: vec![],
        blocks,
    };
    let mut layouts = FixedNominalLayouts::default();
    layouts.records.insert("Wire".into(), vec![IrType::U64, IrType::U64]);
    layouts.records.insert("Order".into(), vec![IrType::U64, IrType::U128]);
    prune_dead_record_storage(&mut body, &[], false, &layouts, &HashMap::new());
    body
}

#[test]
fn conversion_keeps_both_readers_and_the_widening_without_field_copies() {
    let body = conversion(Use::Local);
    let [IrInstruction::Call { dest: Some(tag), .. }, IrInstruction::Call { dest: Some(amount), .. }, IrInstruction::Move { dest: wide, src: IrOperand::Var(source) }, IrInstruction::Tuple { dest, fields }] =
        body.blocks[0].instructions.as_slice()
    else {
        panic!("{body:?}");
    };
    assert_eq!(amount, source);
    assert_eq!(wide.ty, IrType::U128);
    assert_eq!(dest.name, "order");
    assert_eq!(fields, &[IrOperand::Var(tag.clone()), IrOperand::Var(wide.clone())]);
    assert_eq!(amount.id, 1);
    assert_eq!(body.runtime_source_spans, [(amount.id, 0, Span::new(12, 19, 2, 7))]);
}

#[test]
fn conversion_keeps_a_snapshot_for_changed_or_nonlocal_values() {
    for usage in [Use::Reassigned, Use::AcrossBranch, Use::OtherConsumer] {
        let body = conversion(usage);
        let saved = body.blocks[0]
            .instructions
            .iter()
            .find_map(|instruction| match instruction {
                IrInstruction::Move { dest, .. } if dest.name == "saved_amount" => Some(dest),
                _ => None,
            })
            .expect("original amount must be saved");
        let last = body.blocks.last().unwrap();
        assert!(last.instructions.iter().any(|instruction| matches!(instruction,
            IrInstruction::Move { dest, src: IrOperand::Var(value) } if dest.name == "wide" && value == saved)));
    }
}
