use super::*;

#[test]
fn shared_wide_divider_rejects_a_changed_machine_body() {
    let fixture = Fixture::from_source(
        r#"
module shared_divider;
pub action verify(witness numerator: u128, witness divisor: u128, witness expected: u128) {
    let quotient = numerator / divisor;
    let residue = numerator % divisor;
    let again = quotient / divisor;
    require again + residue == expected;
}
"#,
    );
    let elf = parse_elf(&fixture.artifact, CheckerBudgets::default().instructions).unwrap();
    let counter = elf
        .instructions
        .iter()
        .find(|instruction| {
            instruction.word == 0x0800_0713 // addi a4, zero, 128
                    && fixture.record.blocks.iter().any(|block| {
                        block.owner_entry == "runtime:__cellscript_u128_div_rem" && block.range.contains(instruction.address)
                    })
        })
        .expect("shared divider loop counter");
    let mut changed = fixture.clone();
    changed.replace_machine_word(counter.address, 0x07f0_0713); // addi a4, zero, 127
    assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);

    let entry = fixture.record.entries.iter().find(|entry| entry.id == "runtime:__cellscript_u128_div_rem").unwrap();
    let start = fixture.record.blocks.iter().find(|block| block.id == entry.entry_block).unwrap().range.start;
    let call = elf.control_flow.iter().find(|edge| edge.target == start).unwrap();
    let guard = elf.instructions.iter().find(|instruction| instruction.address == call.address + 4).unwrap();
    assert_eq!(guard.word & 0x707f, 0x63, "divider's incoming guard must test status for zero");
    let mut changed = fixture;
    changed.replace_machine_word(guard.address, guard.word ^ (1 << 12)); // beqz to bnez
    assert_code(&changed, CheckerRejectionCode::V2420TypedMachineBindingInvalid);
}
