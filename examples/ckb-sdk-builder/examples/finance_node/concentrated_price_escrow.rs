use super::*;
use crate::observation_quote::{self, Quote, QuoteError, Request, Terms, VerifiedQuote};

const BUDGET: CommitBudget = CommitBudget { cycles: 5_000_000, transaction_bytes: 4096, witness_bytes: 1024 };
const WALLET_AGE_LIMIT: u64 = 150_000;

pub(super) struct EscrowFixture<'a> {
    pub program: &'a Program,
    pub deployment: &'a [&'a Program],
    pub page_layout: &'a FixedCellContract,
    pub pool_layout: &'a FixedCellContract,
}

pub(super) struct Escrow {
    point: packed::OutPoint,
    terms: Terms,
}

#[derive(Clone, Copy)]
struct Opening<'a> {
    page: &'a packed::OutPoint,
    pool: &'a packed::OutPoint,
    head_header: [u8; 32],
    pool_header: [u8; 32],
    quote: Quote,
}

impl<'a> From<&'a VerifiedQuote> for Opening<'a> {
    fn from(value: &'a VerifiedQuote) -> Self {
        Self {
            page: &value.page,
            pool: &value.pool,
            head_header: value.head_header.hash,
            pool_header: value.pool_header.hash,
            quote: value.quote,
        }
    }
}

pub(super) struct Waiting {
    escrow: Escrow,
    quote: VerifiedQuote,
}

impl EscrowFixture<'_> {
    fn witness(&self, operation: u64, terms: &Terms, opening: Option<&Opening<'_>>, first_dep: u64) -> Result<packed::WitnessArgs> {
        self.program.witness(&[
            Arg::U64(0),
            Arg::U64(operation),
            Arg::U64(opening.map_or(0, |_| first_dep)),
            Arg::U64(opening.map_or(0, |_| first_dep + 1)),
            Arg::U64(0),
            Arg::U64(u64::from(opening.is_some_and(|opening| opening.head_header != opening.pool_header))),
            Arg::Bytes(terms.packed()),
            Arg::Bytes(opening.map_or_else(Quote::default, |opening| opening.quote).packed()),
        ])
    }

    fn fund(&self, node: &mut Backend, owner: &mut Wallet, terms: Terms) -> Result<Escrow> {
        let type_script = self.program.script(&ckb_hash::blake2b_256(terms.packed()));
        let owner_lock = node.owner(owner.key);
        let outputs = vec![cell(owner_lock.clone(), Some(type_script), vec![]), cell(owner_lock, None, vec![])];
        let funding = owner.funding()?;
        let tx = node.build(&[funding], outputs, 1, vec![self.witness(0, &terms, None, 0)?])?;
        let (signed, evidence) = submit_programs(node, self.deployment, &tx, &BUDGET)?;
        let points = node.complete_submitted(&signed, "price-escrow-fund", evidence)?;
        Ok(Escrow { point: points[0].clone(), terms })
    }

    fn query(
        &self,
        node: &Backend,
        terms: &Terms,
        page: &packed::OutPoint,
        pool: &packed::OutPoint,
        tip: BlockRef,
        max_tip_age_millis: u64,
    ) -> std::result::Result<VerifiedQuote, QuoteError> {
        observation_quote::query(
            &node.rpc,
            terms,
            Request {
                genesis: node.network_domain,
                tip,
                page,
                pool,
                page_layout: self.page_layout,
                pool_layout: self.pool_layout,
                max_tip_age_millis,
            },
        )
    }

    fn release(
        &self,
        node: &mut Backend,
        escrow: &Escrow,
        funding: &packed::OutPoint,
        opening: Opening<'_>,
        beneficiary: packed::Script,
    ) -> Result<TransactionView> {
        let inputs = [escrow.point.clone(), funding.clone()];
        let owner = node.live[funding].0.lock();
        let previous = &node.live[&escrow.point].0;
        let mut payment = cell(beneficiary, None, vec![]);
        payment.0 = payment.0.as_builder().capacity(previous.capacity()).build();
        let outputs = vec![payment, cell(owner, None, vec![])];
        let mut header_deps = vec![opening.head_header.pack()];
        if opening.head_header != opening.pool_header {
            header_deps.push(opening.pool_header.pack());
        }
        let witness = self.witness(0, &escrow.terms, Some(&opening), node.deps.len() as u64)?;
        for point in [opening.page, opening.pool] {
            node.deps.push(packed::CellDep::new_builder().out_point(point.clone()).build());
        }
        let tx = node.build_with_header_deps(&inputs, outputs, 1, vec![witness], &header_deps);
        node.deps.truncate(node.deps.len() - 2);
        tx
    }

    fn refund(&self, node: &Backend, escrow: &Escrow, funding: &packed::OutPoint, since: u64) -> Result<TransactionView> {
        let inputs = [escrow.point.clone(), funding.clone()];
        let previous = &node.live[&escrow.point].0;
        let outputs = vec![
            (previous.clone().as_builder().type_(Option::<packed::Script>::None.pack()).build(), Bytes::new()),
            cell(node.live[funding].0.lock(), None, vec![]),
        ];
        let tx = node.build(&inputs, outputs, 1, vec![self.witness(1, &escrow.terms, None, 0)?])?;
        let mut inputs = tx.inputs().into_iter().collect::<Vec<_>>();
        inputs[0] = inputs[0].clone().as_builder().since(since).build();
        Ok(tx.as_advanced_builder().set_inputs(inputs).build())
    }

    pub(super) fn compare(
        &self,
        node: &mut Backend,
        owner: &mut Wallet,
        pool: &LivePosition,
        pages: [&Page; 2],
    ) -> Result<(Vec<Value>, Waiting)> {
        let escrow_owner = node.owner(owner.key);
        let beneficiary = node.owner(node.key_labels[1]);
        let price = u64::try_from(pool.balances.price.pow(2) / Q32)?;
        let assertion = CellScriptRuntimeError::AssertionFailed as i64;
        let mut observed = Vec::new();
        let mut co_spend: Option<(Terms, VerifiedQuote)> = None;
        for (slot, page) in pages.into_iter().enumerate() {
            let point = page.point.as_ref().context("missing live observation page")?;
            let terms = Terms {
                page_type: script_hash(&page.script),
                pool_type: page.pool,
                state_lock: page.state_lock,
                beneficiary: script_hash(&beneficiary),
                min_window_millis: 9000,
                max_window_millis: 12000,
                max_sample_gap_millis: 6000,
                min_end_height: page.samples[2].block,
                max_pool_lag_millis: 6000,
                min_mean_liquidity: pool.balances.liquidity,
                min_price_q32: price,
                max_price_q32: price,
                refund_height: page.samples[2].block,
            };
            let escrow = self.fund(node, owner, terms)?;
            let selected_tip = tip(node)?;
            ensure!(
                self.query(node, &terms, point, &pool.cells[0], selected_tip, 0) == Err(QuoteError::StaleAtObservedTip),
                "the wallet accepted historic data under a zero-age policy"
            );
            let verified = self
                .query(node, &terms, point, &pool.cells[0], selected_tip, WALLET_AGE_LIMIT)
                .map_err(|error| anyhow::anyhow!("live observation quote: {error:?}"))?;
            ensure!(
                verified.quote.price_q32 == price
                    && verified.quote.mean_liquidity == pool.balances.liquidity
                    && verified.quote.biased_tick == pool.balances.tick
                    && verified.quote.end_millis - verified.quote.start_millis == 12000,
                "query differs from the independent fixture integral"
            );
            let funding = owner.funding()?;
            let opening = Opening::from(&verified);
            let wrong_price = Opening { quote: Quote { price_q32: verified.quote.price_q32 + 1, ..verified.quote }, ..opening };
            let tx = self.release(node, &escrow, &funding, wrong_price, beneficiary.clone())?;
            node.reject(&tx, self.program, "price-escrow-wrong-price", assertion)?;
            let other = pages[1 - slot].point.as_ref().context("missing alternate page")?;
            let tx = self.release(node, &escrow, &funding, Opening { page: other, ..opening }, beneficiary.clone())?;
            node.reject(&tx, self.program, "price-escrow-wrong-page-type", CellScriptRuntimeError::TypeHashMismatch as i64)?;
            let tx = self.release(node, &escrow, &funding, opening, escrow_owner.clone())?;
            node.reject(&tx, self.program, "price-escrow-redirected-release", CellScriptRuntimeError::ScriptRoleMismatch as i64)?;
            let tx = self.release(node, &escrow, &funding, opening, beneficiary.clone())?;
            let (signed, evidence) = submit_programs(node, self.deployment, &tx, &BUDGET)?;
            let released = node.complete_submitted(&signed, "price-escrow-release", evidence)?;
            let (output, _) = node.refresh(&released[0])?;
            ensure!(output.lock() == beneficiary, "price gate paid the wrong beneficiary");
            ensure!(
                self.query(node, &terms, point, &pool.cells[0], verified.tip, WALLET_AGE_LIMIT) == Err(QuoteError::TipChanged),
                "the SDK reused a prior tip after confirmation"
            );
            if let Some((_, first)) = &co_spend {
                ensure!(
                    first.quote == verified.quote
                        && first.pool == verified.pool
                        && first.head_header == verified.head_header
                        && first.pool_header == verified.pool_header,
                    "publisher modes disagree on the verified window and market anchor"
                );
            }
            observed.push(json!({ "quote":verified.quote, "head":verified.head_header, "anchor":verified.pool_header,
                "page_creation": verified.page_creation, "page":prefixed(verified.page.as_slice()),
                "pool":prefixed(verified.pool.as_slice()), "tip":verified.tip, "payout":prefixed(released[0].as_slice()),
                "released_shannons":u64::from(output.capacity()), "prior_tip_rejected":true, "wallet_age_guard_rejected":true }));
            if slot == 0 {
                co_spend = Some((terms, verified));
            }
        }
        let (terms, quote) = co_spend.context("missing co-spend price quote")?;
        let escrow = self.fund(node, owner, terms)?;
        Ok((observed, Waiting { escrow, quote }))
    }

    pub(super) fn observe_stale(
        &self,
        node: &mut Backend,
        owner: &mut Wallet,
        pool: &packed::OutPoint,
        old: Waiting,
    ) -> Result<Value> {
        let terms = old.escrow.terms;
        ensure!(
            self.query(node, &terms, &old.quote.page, pool, tip(node)?, WALLET_AGE_LIMIT) == Err(QuoteError::StalePoolAnchor),
            "SDK missed a two-revision gap"
        );
        let funding = owner.funding()?;
        let advance = committed_header(node, &pool.tx_hash())?;
        let stale = Opening { pool, pool_header: advance.hash().unpack(), ..Opening::from(&old.quote) };
        let assertion = CellScriptRuntimeError::AssertionFailed as i64;
        let beneficiary = node.owner(node.key_labels[1]);
        let tx = self.release(node, &old.escrow, &funding, stale, beneficiary)?;
        node.reject(&tx, self.program, "price-escrow-stale-pool", assertion)?;
        let wrong_refund = self.refund(node, &old.escrow, &funding, terms.refund_height - 1)?;
        node.reject(&wrong_refund, self.program, "price-escrow-early-refund-wire", assertion)?;
        let refund = self.refund(node, &old.escrow, &funding, terms.refund_height)?;
        let (signed, evidence) = submit_programs(node, self.deployment, &refund, &BUDGET)?;
        let points = node.complete_submitted(&signed, "price-escrow-refund", evidence)?;
        let (output, _) = node.refresh(&points[0])?;
        ensure!(output.lock() == node.owner(owner.key), "price escrow refunded the wrong wallet");
        Ok(json!({ "sdk": "stale-pool-anchor", "pool":prefixed(pool.as_slice()), "refund_since":terms.refund_height,
            "refunded_shannons":u64::from(output.capacity()) }))
    }
}

fn tip(node: &Backend) -> Result<BlockRef> {
    let header = node.rpc.get_tip_header()?;
    Ok(BlockRef { hash: header.hash.into(), height: header.inner.number.value() })
}
