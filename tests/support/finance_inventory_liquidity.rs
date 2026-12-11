//! Complete signed inventory stock and extension balance transitions.

use super::*;

impl Fixture {
    fn adjust(&self, route: Delivery, request: [u64; 5], fields: [u64; 10]) -> TransactionView {
        let [inventory, remaining, _, _, debit_b, payout_b, extension_credit_b, extension_debit_b, extension_debit_a, payout_a] =
            fields;
        let quote = quote_payload(fields);
        let mut args = request.into_iter().map(Arg::U64).collect::<Vec<_>>();
        args.push(Arg::Hash(digest(&quote)));
        let entry = self.controller.witness(&args);
        let mut witnesses = vec![packed::WitnessArgs::default().as_bytes().pack(); self.points.len()];
        for index in [0, 3, 12] {
            witnesses[index] = entry.clone();
        }
        let mut outputs = self.points.iter().map(|point| self.ledger.live[point].clone()).collect::<Vec<_>>();
        let sold = u64::from_le_bytes(outputs[0].1[24..32].try_into().unwrap());
        let revision = u64::from_le_bytes(outputs[0].1[64..72].try_into().unwrap());
        let successor = book_for_inventory(&self.controller, inventory, sold, revision + 1, RATE);
        outputs[0].1 = Bytes::copy_from_slice(&successor);
        let old = |index: usize| value(&self.ledger, &self.points[index]);
        for (index, balance) in [
            (2, u128::from(remaining)),
            (3, old(3) + u128::from(payout_a)),
            (4, old(4) + u128::from(payout_b) - u128::from(debit_b)),
            (9, old(9) - u128::from(extension_debit_a)),
            (10, old(10) + u128::from(extension_credit_b) - u128::from(extension_debit_b)),
        ] {
            outputs[index].1 = Bytes::from(amount(&self.asset, balance));
        }
        if route == Delivery::Receipt {
            let hook = self.adjustment.as_ref().unwrap();
            let data = receipt_payload(hook, &self.ledger, &self.pool, &self.points[0], &successor, &entry, &quote);
            let (output, bytes) = cell(outputs[3].0.lock(), Some(hook.script(self.pool.calc_script_hash().as_slice())), data);
            let occupied = output.occupied_capacity(Capacity::bytes(bytes.len()).unwrap()).unwrap();
            outputs.push((output.as_builder().capacity(occupied.as_u64()).build(), bytes));
        }
        self.ledger.build(&self.points, outputs, 13, witnesses)
    }

    fn authority_wallet(&mut self) -> [packed::OutPoint; 3] {
        let fund = self.ledger.seed_funding(0x62, 46);
        let mut outputs = Vec::new();
        for point in [&self.spare_a, &self.spare_b] {
            let script = self.ledger.live[point].0.type_().to_opt().unwrap();
            outputs.push(token(&self.asset, &script, AUTHORITY, 40));
            outputs.push(token(&self.asset, &script, 0x62, value(&self.ledger, point) - 40));
        }
        outputs.push(cell(owner_lock(0x62), None, vec![]));
        let tx = self.ledger.build(&[self.spare_a.clone(), self.spare_b.clone(), fund], outputs, 4, vec![]);
        let points = self.ledger.commit(&tx, "fund-extension-authority-wallet");
        [points[0].clone(), points[2].clone(), self.ledger.seed_funding(AUTHORITY, 47)]
    }

    fn commit_successor(&mut self, tx: &TransactionView, label: &str) -> (u64, usize) {
        let mut points = self.ledger.commit(tx, label);
        points.truncate(14);
        self.points = points;
        let record = self.ledger.records.last().unwrap();
        let cycles = record["transaction_cycles"].as_u64().unwrap();
        let bytes = tx.data().as_slice().len();
        assert!(cycles <= 5_000_000 && bytes <= 8192 && record["witness_bytes"].as_u64().unwrap() <= 1024, "{label}");
        (cycles, bytes)
    }
}

fn liquidity_sequence(route: Delivery) -> Vec<(u64, usize)> {
    let temporary = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let root = temporary.path().join("finance");
    for package in
        ["inventory-hook", "inventory-curve", "inventory-settlement", "inventory-share", "deferred-rebate", "asset", "layouts"]
    {
        copy_package(&examples.join("finance").join(package), &root.join(package));
    }
    copy_package(&examples.join("finance_math"), &temporary.path().join("finance_math"));
    let mut fixture = Fixture::new(&root, route, true);
    let buy = [10, 10, 180, 8, 0];
    let initial = fixture.swap(route, buy, model(PRIOR_SOLD, buy).unwrap());
    fixture.commit_successor(&initial, "trade-before-adjusting-inventory");
    let rejects = ["Inputs[0].Type", "Outputs[14].Type"];
    let deposit = [20, 20, 23, 3, 0];
    let deposit_quote = [120, 100, 20, 0, 23, 0, 3, 0, 0, 0];
    let tx = fixture.adjust(route, deposit, deposit_quote);
    let omitted_charge = fixture.redirect(&tx, 10, 4);
    fixture.ledger.reject(&omitted_charge, &rejects, "adjustment-omits-a-signed-extension-charge");
    let under_cap = fixture.adjust(route, [20, 20, 22, 3, 0], deposit_quote);
    fixture.ledger.reject(&under_cap, &rejects, "adjustment-debit-exceeds-the-signed-cap");
    let mut metrics = vec![fixture.commit_successor(&tx, "add-unsold-inventory-with-a-funded-fee")];

    let withdrawal = [21, 10, 13, 0, 3];
    let withdrawal_quote = [110, 90, 0, 10, 0, 13, 0, 3, 0, 0];
    let tx = fixture.adjust(route, withdrawal, withdrawal_quote);
    let below_floor = fixture.adjust(route, [21, 10, 14, 0, 3], withdrawal_quote);
    fixture.ledger.reject(&below_floor, &rejects, "inventory-withdrawal-pays-below-the-signed-floor");
    metrics.push(fixture.commit_successor(&tx, "remove-unsold-inventory-with-a-funded-rebate"));

    let tx = fixture.adjust(route, [22, 7, 7, 0, 0], [110, 90, 0, 0, 7, 0, 7, 0, 0, 0]);
    metrics.push(fixture.commit_successor(&tx, "donate-to-the-extension-without-moving-stock"));

    let trader_wallet = [3, 4, 13].map(|slot| fixture.points[slot].clone());
    let authority_wallet = fixture.authority_wallet();
    let tx = fixture.adjust(route, [23, 6, 6, 0, 0], [110, 90, 0, 0, 0, 6, 0, 6, 0, 0]);
    fixture.ledger.reject(&tx, &rejects, "trader-cannot-withdraw-the-extension-vault");
    for (slot, point) in [3, 4, 13].into_iter().zip(authority_wallet) {
        fixture.points[slot] = point;
    }
    let wrong_owner = fixture.adjust(route, [20, 1, 1, 0, 0], [111, 91, 1, 0, 1, 0, 0, 0, 0, 0]);
    fixture.ledger.reject(&wrong_owner, &rejects, "extension-authority-cannot-resize-the-owner-stock");
    let overdraw = fixture.adjust(route, [23, 10, 10, 0, 0], [110, 90, 0, 0, 0, 9, 0, 9, 0, 0]);
    fixture.ledger.reject(&overdraw, &rejects, "extension-claim-exceeds-backed-balance");
    let tx = fixture.adjust(route, [23, 6, 6, 0, 0], [110, 90, 0, 0, 0, 6, 0, 6, 0, 0]);
    metrics.push(fixture.commit_successor(&tx, "withdraw-authorized-extension-b"));
    let tx = fixture.adjust(route, [24, 8, 8, 0, 0], [110, 90, 0, 0, 0, 0, 0, 0, 8, 8]);
    metrics.push(fixture.commit_successor(&tx, "withdraw-authorized-extension-a"));
    assert_eq!([3, 4, 9, 10].map(|slot| value(&fixture.ledger, &fixture.points[slot])), [48, 46, 2, 3]);
    for (slot, point) in [3, 4, 13].into_iter().zip(trader_wallet) {
        fixture.points[slot] = point;
    }
    let sell = [11, 165, 11, 0, 0];
    let final_swap = fixture.swap(route, sell, model_inventory(110, 20, sell).unwrap());
    fixture.commit_successor(&final_swap, "trade-from-the-resized-and-reconciled-book");
    let balances = [1, 2, 5, 6, 7, 8, 9, 10].map(|slot| value(&fixture.ledger, &fixture.points[slot]));
    assert_eq!(balances, [65, 100, 5, 1, 1, 0, 2, 3]);
    let archive = match route {
        Delivery::Direct => "inventory-liquidity-direct",
        Delivery::Child => "inventory-liquidity-child",
        Delivery::Receipt => "inventory-liquidity-receipt",
    };
    let mut programs = vec![&fixture.controller, &fixture.asset, &fixture.custody];
    if route != Delivery::Direct {
        programs.push(&fixture.hook);
        programs.extend(fixture.adjustment.iter());
    }
    fixture.ledger.archive(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(archive), &programs);
    metrics
}

#[test]
fn signed_inventory_liquidity_and_extension_redemption_match_across_routes() {
    let direct = liquidity_sequence(Delivery::Direct);
    let child = liquidity_sequence(Delivery::Child);
    let receipt = liquidity_sequence(Delivery::Receipt);
    println!("inventory adjustment (cycles, bytes): direct={direct:?} child={child:?} receipt={receipt:?}");
}
