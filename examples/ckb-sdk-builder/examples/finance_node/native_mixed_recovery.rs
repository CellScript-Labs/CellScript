//! Reprice a native sweep after a competing trade spends its wallet pool.

use super::*;
use crate::{
    claim_swap_plan::NativeMixedIntent,
    native_capacity::AmountMode,
    route_quote_rpc::{observe_freshness, QuoteFreshness},
    route_search::ChainSnapshot,
};

const COMPETING_INPUT: u128 = 25 * CKB;

pub(super) struct Approval {
    transaction: TransactionView,
    origin: ChainSnapshot,
    inputs: Vec<LiveCell>,
}

impl Approval {
    pub(super) fn before_signing(&self, node: &Backend, candidate: &TransactionView) -> Result<()> {
        ensure!(
            self.transaction.data().as_slice() == candidate.data().as_slice(),
            "rebuilt transaction differs from its live unsigned quote"
        );
        let freshness = observe_freshness(&node.rpc, self.origin, &self.inputs)?;
        ensure!(freshness == QuoteFreshness::Current, "native mixed quote became stale before signing: {freshness:?}");
        Ok(())
    }
}

struct Draft<'a> {
    programs: &'a Programs,
    owners: [u8; 2],
    claim: &'a ClaimTrade,
    wallet: &'a WalletTrade,
    sweeps: &'a [WalletSweep; 2],
}

impl Draft<'_> {
    fn build(
        &self,
        node: &Backend,
        (claim, wallet): (&ClaimSwapLeg, &WalletSwapLeg),
        quotes: &(ClaimSwapQuote, WalletSwapQuote),
        (sponsor, fee_input): (u8, &packed::OutPoint),
    ) -> Result<Approval> {
        let mut builder = NativeBuilder::default();
        builder.claim(node, self.programs, self.owners[0], self.claim, claim, &quotes.0)?;
        builder.wallet(node, self.programs, self.owners[1], self.wallet, wallet, &quotes.1)?;
        builder.sweeps(self.sweeps)?;
        let (candidate, reference) = builder.finish(node, sponsor, fee_input.clone())?;
        candidate.check_reference(&reference)?;
        check_sweeps(&candidate.layout, &candidate.transaction, self.sweeps)?;
        let transaction = candidate.transaction;
        let inputs = transaction
            .inputs()
            .into_iter()
            .map(|input| {
                let out_point = input.previous_output();
                let (output, data) = node.live.get(&out_point).context("missing native quote input")?.clone();
                Ok(LiveCell { out_point, output, data })
            })
            .collect::<Result<_>>()?;
        let tip = node.rpc.get_tip_header()?;
        let origin =
            ChainSnapshot { genesis: node.network_domain, tip: tip.hash.into(), height: tip.inner.number.value(), confirmed: true };
        Ok(Approval { transaction, origin, inputs })
    }
}

fn same_order(old: &TransactionView, rebuilt: &TransactionView) -> Result<()> {
    let old_raw = old.data().raw();
    let new_raw = rebuilt.data().raw();
    let same_inputs = old_raw.inputs().into_iter().zip(new_raw.inputs()).enumerate().all(|(index, (before, after))| {
        if (8..11).contains(&index) {
            before != after
        } else {
            before == after
        }
    });
    let same_fixed_outputs = old_raw
        .outputs()
        .into_iter()
        .zip(old_raw.outputs_data())
        .zip(new_raw.outputs().into_iter().zip(new_raw.outputs_data()))
        .enumerate()
        .all(|(index, ((before, before_data), (after, after_data)))| {
            if (8..12).contains(&index) {
                before.lock() == after.lock() && before.type_() == after.type_()
            } else {
                before == after && before_data == after_data
            }
        });
    ensure!(
        old_raw.inputs().len() == new_raw.inputs().len()
            && old_raw.outputs().len() == new_raw.outputs().len()
            && same_inputs
            && same_fixed_outputs
            && old_raw.version() == new_raw.version()
            && old_raw.cell_deps().as_slice() == new_raw.cell_deps().as_slice()
            && old_raw.header_deps().as_slice() == new_raw.header_deps().as_slice()
            && old.witnesses().as_slice() == rebuilt.witnesses().as_slice(),
        "rebuild changed the native command, an approved recipient, a sweep or fee funding"
    );
    Ok(())
}

pub(super) fn requote(
    node: &mut Backend,
    programs: &Programs,
    payer: &mut Wallet,
    owners: [u8; 2],
    claim: &ClaimTrade,
    [staged, wallet]: [&mut WalletTrade; 2],
    sweeps: &[WalletSweep; 2],
) -> Result<Approval> {
    let fee_input = payer.funding()?;
    let funding = node.build(
        &[payer.funding()?],
        vec![wallet_output(node, payer.key, 80 * CKB)?, cell(node.owner(payer.key), None, vec![])],
        1,
        vec![],
    )?;
    payer.a = node.commit(&node.sign(&funding)?, "native-mixed-fund-competing-trades")?[0].clone();
    let claim_open = claim.quote_input(node, programs, owners[0])?;
    let wallet_open = wallet.quote_input(node, programs, owners[1])?;
    let storage = [claim.storage.clone(), claim.funding.clone()];
    let intent = NativeMixedIntent::new(claim_open.clone(), storage.clone(), wallet_open.clone());
    let original = intent.quote(&claim_open, &storage, &wallet_open)?;
    let first = Draft { programs, owners, claim, wallet, sweeps }.build(
        node,
        (&claim_open, &wallet_open),
        &original,
        (payer.key, &fee_input),
    )?;
    first.before_signing(node, &first.transaction)?;

    let mode = AmountMode::ExactInput { input: COMPETING_INPUT, minimum_output: 1 };
    native_pool::trade(node, &programs.pool, &mut wallet.pool, payer, Direction::AForB, mode, Some("native-mixed-competing-atomic"))?;
    native_pool::trade(node, &programs.pool, &mut staged.pool, payer, Direction::AForB, mode, Some("native-mixed-competing-staged"))?;

    ensure!(
        matches!(observe_freshness(&node.rpc, first.origin, &first.inputs)?, QuoteFreshness::TipChanged(_)),
        "spent quote did not expire"
    );
    for point in &wallet_open.inputs[..3] {
        let cell = node.rpc.get_live_cell_with_include_tx_pool(point.clone().into(), true, true)?;
        ensure!(cell.status != "live", "competing trade left an original pool Cell live");
    }
    ensure!(first.before_signing(node, &first.transaction).is_err(), "stale draft reached signing");

    let claim_next = claim.quote_input(node, programs, owners[0])?;
    let wallet_next = wallet.quote_input(node, programs, owners[1])?;
    let refreshed = intent.quote(&claim_next, &storage, &wallet_next)?;
    let cap = original.1.swap.amount_in;
    let tight_open = WalletSwapLeg { maximum_input: cap, ..wallet_open };
    let tight_next = WalletSwapLeg { maximum_input: cap, ..wallet_next.clone() };
    let tight = NativeMixedIntent::new(claim_open, storage.clone(), tight_open);
    let error = tight.quote(&claim_next, &storage, &tight_next).err().context("tight original cap admitted a more expensive trade")?;
    ensure!(
        matches!(
            error.downcast_ref::<quote::QuoteError>(),
            Some(quote::QuoteError::MaximumExceeded { maximum, actual, .. })
                if *maximum == cap && *actual == refreshed.1.swap.amount_in
        ),
        "tight cap did not reject the repriced order"
    );
    let second = Draft { programs, owners, claim, wallet, sweeps }.build(
        node,
        (&claim_next, &wallet_next),
        &refreshed,
        (payer.key, &fee_input),
    )?;
    same_order(&first.transaction, &second.transaction)?;
    second.before_signing(node, &second.transaction)?;
    let original_hash = prefixed(first.transaction.hash().as_slice());
    let status = node.node.rpc("get_transaction", vec![json!(original_hash)])?;
    ensure!(status.is_null() || status["tx_status"]["status"] == "unknown", "stale unsigned candidate reached the node");
    node.records.push(json!({"case":"native-mixed-stale-rebuilt","status":"matched",
        "abandoned":prefixed(first.transaction.data().as_slice()),"abandoned_hash":original_hash,
        "rebuilt_hash":prefixed(second.transaction.hash().as_slice()),
        "old_tip":{"hash":prefixed(&first.origin.tip),"height":first.origin.height},
        "new_tip":{"hash":prefixed(&second.origin.tip),"height":second.origin.height},
        "original_debit":cap,"rebuilt_debit":refreshed.1.swap.amount_in,"wallet_cap":wallet_next.maximum_input,
        "stale_rejected_before_signing":true,"tight_cap_rejected":true}));
    payer.funding.push(fee_input);
    Ok(second)
}
