//! Full signed transactions for deferred payments against real inventory reserves.

use super::*;

#[path = "../../examples/finance_client/deferred_rebate.rs"]
mod deferred_rebate;
use deferred_rebate::{EncodedTerms, RebateTerms};

const CHECK_ONLY: u64 = 1 << 7;
const RETURN_AFTER_SWAP: u64 = 1 << 11;

impl Fixture {
    fn deferred_swap(&self, route: Delivery, request: [u64; 5], fields: [u64; 10], units: u64) -> (TransactionView, EncodedTerms) {
        let rebate = self.rebate.as_ref().unwrap();
        let quote = quote_payload(fields);
        let mut args = request.into_iter().map(Arg::U64).collect::<Vec<_>>();
        args.extend([Arg::U64(0), Arg::U64(0), Arg::U64(units), Arg::Hash(digest(&quote))]);
        let entry = self.controller.witness(&args);
        let entry_bytes = packed::WitnessArgs::from_slice(&entry.raw_data()).unwrap().input_type().to_opt().unwrap().raw_data();
        let mut outputs = self.swap_outputs(request, fields);
        let predecessor = &self.points[0];
        let pool = self.pool.calc_script_hash();
        let before = &self.ledger.live[predecessor].1;
        let operation = deferred_rebate::operation(pool.unpack(), predecessor, before, &outputs[0].1, &entry_bytes);
        let bought = usize::from(matches!(request[0], 1 | 10));
        let asset = outputs[3 + bought].0.type_().to_opt().unwrap();
        let terms = RebateTerms {
            operation,
            asset: asset.calc_script_hash().unpack(),
            beneficiary: owner_lock(TRADER).calc_script_hash().unpack(),
            authority: owner_lock(AUTHORITY).calc_script_hash().unpack(),
            amount: units,
        }
        .encode(&rebate.metadata)
        .unwrap();
        let reserve = 9 + bought;
        let balance = value(&self.ledger, &self.points[reserve]);
        outputs[reserve].1 = amount(&self.asset, balance.saturating_sub(u128::from(units))).into();
        if u128::from(units) > balance {
            // Keep the deliberately underfunded variant balanced at the asset Type.
            outputs[3 + bought].1 = amount(
                &self.asset,
                value(&self.ledger, &self.points[3 + bought]) + u128::from(fields[4]) + balance - u128::from(units),
            )
            .into();
        }
        if route == Delivery::Receipt {
            let data = self.hook.data("InventoryQuoteReceipt", &[("operation", operation.to_vec()), ("quote", quote)]);
            let (output, bytes) = cell(owner_lock(TRADER), Some(self.hook.script(pool.as_slice())), data);
            let capacity = output.occupied_capacity(Capacity::bytes(bytes.len()).unwrap()).unwrap();
            outputs.push((output.as_builder().capacity(capacity.as_u64()).build(), bytes));
        }
        if units > 0 {
            outputs.push(cell(rebate.script(&terms.commitment()), Some(asset), amount(&self.asset, u128::from(units))));
        }
        let mut witnesses = vec![packed::WitnessArgs::default().as_bytes().pack(); self.points.len()];
        for slot in [0, 3, 12] {
            witnesses[slot] = entry.clone();
        }
        (self.ledger.build(&self.points, outputs, 13, witnesses), terms)
    }

    fn release(&self, held: &packed::OutPoint, terms: &EncodedTerms, inputs: &[packed::OutPoint], cancel: bool) -> TransactionView {
        let reserve = &self.ledger.live[held];
        let authority = if cancel { AUTHORITY } else { TRADER };
        let funding = if cancel { &self.ledger.live[&inputs[1]] } else { reserve };
        let output = reserve.0.clone().as_builder().lock(owner_lock(authority)).capacity(funding.0.capacity()).build();
        let rebate = self.rebate.as_ref().unwrap();
        let all = std::iter::once(held.clone()).chain(inputs.iter().cloned()).collect::<Vec<_>>();
        let outputs = vec![(output, reserve.1.clone()), cell(owner_lock(TRADER), None, vec![])];
        self.ledger.build(&all, outputs, 1, vec![rebate.witness(&terms.release_args(cancel))])
    }

    fn replace_wallet(&self, tx: &TransactionView, index: usize, owner: u8) -> TransactionView {
        let mut outputs = tx.outputs().into_iter().collect::<Vec<_>>();
        outputs[index] = outputs[index].clone().as_builder().lock(owner_lock(owner)).build();
        self.ledger.authorize(&tx.as_advanced_builder().set_outputs(outputs).build())
    }
}

fn measure(fixture: &mut Fixture, tx: &TransactionView, label: &str) -> (Vec<packed::OutPoint>, (u64, usize)) {
    let points = fixture.ledger.commit(tx, label);
    let result = fixture.ledger.records.last().unwrap();
    let cost = result["transaction_cycles"].as_u64().unwrap();
    let bytes = tx.data().as_slice().len();
    assert!(cost <= 6_000_000 && bytes <= 8192 && result["witness_bytes"].as_u64().unwrap() <= 2048, "{label}");
    (points, (cost, bytes))
}

fn exercise(route: Delivery, root: &Path) -> (Vec<u128>, Vec<(u64, usize)>) {
    let mut scenario = Fixture::build(root, route, false, Some(CHECK_ONLY | RETURN_AFTER_SWAP), None);
    let parent = ["Inputs[0].Type", "Outputs[14].Type"];
    let buy = [1, 28, 2, 0, 0];
    let quote = model(PRIOR_SOLD, buy).unwrap();
    let (zero, _) = scenario.deferred_swap(route, buy, quote, 0);
    scenario.ledger.accept_candidate(&zero, "no-deferred-result-pays-the-same-liquid-output");
    let (issue, first_terms) = scenario.deferred_swap(route, buy, quote, 2);
    let claim_slot = issue.outputs().len() - 1;
    let overdraw = scenario.deferred_swap(route, buy, quote, 3).0;
    scenario.ledger.reject(&overdraw, &parent, "signed-deferred-result-cannot-overdraw-the-extension-reserve");
    let moved = scenario.replace_wallet(&issue, claim_slot, 0x62);
    scenario.ledger.reject(&moved, &parent, "signed-issue-binds-the-rebate-lock-and-operation");
    let counted_as_output = scenario.deferred_swap(route, [1, 28, 4, 0, 0], quote, 2).0;
    scenario.ledger.reject(&counted_as_output, &parent, "deferred-balance-does-not-meet-the-immediate-output-floor");
    let misallocated = scenario.redirect(&issue, claim_slot, 4);
    scenario.ledger.reject(&misallocated, &parent, "reserved-rebate-cannot-also-be-credited-to-the-wallet");

    let old_wallet = value(&scenario.ledger, &scenario.points[4]);
    let (outputs, first) = measure(&mut scenario, &issue, "issue-a-fully-backed-deferred-inventory-buy-rebate");
    let first_held = &outputs[claim_slot];
    assert_eq!([value(&scenario.ledger, first_held), value(&scenario.ledger, &outputs[10])], [2, 0]);
    assert_eq!(value(&scenario.ledger, &outputs[4]) - old_wallet, u128::from(quote[4]));
    scenario.points = outputs[..14].to_vec();

    let sell = [11, 25, 3, 0, 0];
    let quote = model(12, sell).unwrap();
    let (sell, second_terms) = scenario.deferred_swap(route, sell, quote, 1);
    let (outputs, second) = measure(&mut scenario, &sell, "issue-an-exact-output-deferred-inventory-sell-rebate");
    let second_held = &outputs[sell.outputs().len() - 1];
    assert_eq!(value(&scenario.ledger, second_held), 1);
    assert_eq!(value(&scenario.ledger, &outputs[9]), 1);

    let trader = scenario.ledger.seed_funding(TRADER, 73);
    let authority = scenario.ledger.seed_funding(AUTHORITY, 74);
    let forger = scenario.ledger.seed_funding(0x62, 75);
    let release = scenario.release(first_held, &first_terms, std::slice::from_ref(&trader), false);
    let substituted = scenario.release(first_held, &second_terms, std::slice::from_ref(&trader), false);
    scenario.ledger.reject(&substituted, &["Inputs[0].Lock"], "cannot-replay-terms-from-the-other-pool-predecessor");
    let stolen = scenario.replace_wallet(&release, 0, 0x62);
    scenario.ledger.reject(&stolen, &["Inputs[0].Lock"], "redemption-cannot-pay-a-different-recipient");
    let their_cancel = scenario.release(second_held, &second_terms, &[forger, authority.clone()], true);
    scenario.ledger.reject(&their_cancel, &["Inputs[0].Lock"], "extension-authority-cannot-cancel-without-the-beneficiary");
    let unrelated_authority = scenario.ledger.seed_funding(0x62, 76);
    let unpaid_cancel = scenario.release(second_held, &second_terms, &[trader, unrelated_authority], true);
    scenario.ledger.reject(&unpaid_cancel, &["Inputs[0].Lock"], "beneficiary-cannot-cancel-with-a-different-authority");

    let (payout, third) = measure(&mut scenario, &release, "later-redeem-the-buy-rebate-to-its-original-beneficiary");
    let cancel = scenario.release(second_held, &second_terms, &[payout[1].clone(), authority], true);
    let (refund, fourth) = measure(&mut scenario, &cancel, "later-cancel-with-both-signatures-and-return-the-reserved-asset");
    assert!(!scenario.ledger.live.contains_key(first_held) && !scenario.ledger.live.contains_key(second_held));
    let balances = [value(&scenario.ledger, &payout[0]), value(&scenario.ledger, &refund[0])];
    assert_eq!(balances, [2, 1]);
    let name = if route == Delivery::Child { "inventory-deferred-child" } else { "inventory-deferred-receipt" };
    scenario.ledger.archive(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(name),
        &[&scenario.controller, &scenario.asset, &scenario.custody, &scenario.hook, scenario.rebate.as_ref().unwrap()],
    );

    let mut check_only = Fixture::build(root, route, false, Some(CHECK_ONLY), None);
    let forbidden = check_only.deferred_swap(route, buy, model(PRIOR_SOLD, buy).unwrap(), 1).0;
    check_only.ledger.reject(&forbidden, &parent, "check-only-capability-cannot-create-a-funded-deferred-return");
    let control = check_only.deferred_swap(route, buy, model(PRIOR_SOLD, buy).unwrap(), 0).0;
    check_only.ledger.accept_candidate(&control, "check-only-pool-still-executes-the-underlying-trade");
    (balances.to_vec(), vec![first, second, third, fourth])
}

#[test]
fn signed_inventory_deferred_rebates_settle_or_cancel_across_hook_routes() {
    let temporary = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let root = temporary.path().join("finance");
    for package in
        ["inventory-hook", "inventory-curve", "inventory-settlement", "inventory-share", "deferred-rebate", "asset", "layouts"]
    {
        copy_package(&examples.join("finance").join(package), &root.join(package));
    }
    copy_package(&examples.join("finance_math"), &temporary.path().join("finance_math"));
    let (child, child_cost) = exercise(Delivery::Child, &root);
    let (receipt, receipt_cost) = exercise(Delivery::Receipt, &root);
    assert_eq!(child, receipt);
    println!(
        "deferred issue, reverse issue, redemption and cancellation (cycles, bytes): child={child_cost:?}, receipt={receipt_cost:?}"
    );
}
