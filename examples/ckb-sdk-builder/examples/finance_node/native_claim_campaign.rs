//! Replays the shared seeded native Claim campaign through the pinned CKB node.

use super::*;
use crate::{
    native_capacity::LiquidityChange,
    native_claim_plan::{self, Action, Command, Plan, Posting},
    native_pool::{self, wallet_output, wallet_principal, Pool, CKB},
};
use native_claims::{fund_payment_storage, measured, set_capacity, NativeVault};
use native_pool_swaps::{native_sale, token_sale, Swap};
use serde_json::Value;

const BACKING: [u128; 2] = [250 * CKB, 250_000];

struct Holder {
    wallet: Wallet,
    native: NativeVault,
    typed: Position,
    tickets: [packed::OutPoint; 2],
    payouts: [Vec<packed::OutPoint>; 2],
    opening_wallet: [u128; 2],
    expected_wallet: [u128; 2],
    expected_backing: [u128; 2],
    expected_shares: u128,
}

impl Holder {
    fn open(node: &mut Backend, programs: &Programs, pool: &Pool, mut wallet: Wallet) -> Result<Self> {
        let origin = wallet.a.clone();
        let (native, native_ticket) = native_claims::issue(node, programs, &mut wallet, origin, u64::try_from(BACKING[0])?)?;
        wallet.a = packed::OutPoint::new(native.point.tx_hash(), 2);
        let origin = wallet.b.clone();
        let (mut typed, asset) = open(node, programs, pool.cells.token.clone(), &mut wallet, origin)?;
        let deposited = deposit(node, programs, &mut typed, &mut wallet, asset, BACKING[1])?;
        wallet.b = deposited[3].clone();
        let opening_wallet = [wallet_principal(node, &wallet.a)?, value(node, &wallet.b)?];
        Ok(Self {
            wallet,
            native,
            typed,
            tickets: [native_ticket, deposited[2].clone()],
            payouts: Default::default(),
            opening_wallet,
            expected_wallet: opening_wallet,
            expected_backing: BACKING,
            expected_shares: 0,
        })
    }

    fn wallet_balances(&self, node: &Backend, pool: &Pool) -> Result<[u128; 2]> {
        let lock = node.owner(self.wallet.key);
        let mut balances = [0u128; 2];
        for (side, change) in [&self.wallet.a, &self.wallet.b].into_iter().enumerate() {
            for point in std::iter::once(change).chain(&self.payouts[side]) {
                let (output, data) = node.live.get(point).context("missing live wallet output")?;
                ensure!(output.lock() == lock, "wallet payment changed owner");
                let amount = if side == 0 {
                    ensure!(output.type_().is_none() && data.is_empty(), "native wallet payment envelope differs");
                    wallet_principal(node, point)?
                } else {
                    ensure!(output.type_().to_opt().as_ref() == Some(&pool.cells.token), "wallet payment changed asset");
                    value(node, point)?
                };
                balances[side] = balances[side].checked_add(amount).context("wallet amount overflow")?;
            }
        }
        ensure!(balances == self.expected_wallet, "observed wallet balances differ from the ledger of postings");
        Ok(balances)
    }

    fn observe(&self, node: &Backend, pool: &Pool) -> Result<Value> {
        let balances = self.wallet_balances(node, pool)?;
        let lock = node.owner(self.wallet.key);
        let backing = [wallet_principal(node, &self.native.point)?, value(node, &self.typed.points[1])?];
        for (point, amount) in self.tickets.iter().zip(backing) {
            ensure!(node.live[point].0.lock() == lock && value(node, point)? == amount, "live Claim ticket differs from backing");
        }
        ensure!(
            backing == self.expected_backing && backing == [self.native.supply.into(), self.typed.supply],
            "observed vault backing differs from campaign postings"
        );
        let shares = if let Some(point) = &self.wallet.lp {
            let (output, _) = node.live.get(point).context("missing live LP holding")?;
            ensure!(output.lock() == lock && output.type_().to_opt().as_ref() == Some(&pool.cells.lp), "LP owner or class differs");
            value(node, point)?
        } else {
            0
        };
        ensure!(shares == self.expected_shares, "observed LP balance differs from campaign postings");
        let delta = [0, 1].map(|side| balances[side] as i128 - self.opening_wallet[side] as i128);
        Ok(json!({"owner":self.wallet.key,"wallet":balances,"wallet_delta":delta,"claim_backing":backing,"shares":shares}))
    }

    fn apply(&mut self, node: &mut Backend, programs: &Programs, pool: &mut Pool, command: &Command, posting: &Posting) -> Result<()> {
        let label = format!("native-campaign-step-{:02}", command.id);
        match command.action {
            Action::ExactInput { native_sold, amount } | Action::ExactOutput { native_sold, amount } => {
                let direction = if native_sold { quote::Direction::AForB } else { quote::Direction::BForA };
                let amount = u128::from(amount);
                let (input, priced) = if matches!(command.action, Action::ExactOutput { .. }) {
                    let cap = if native_sold { 16 * CKB } else { 20_000 };
                    (
                        SwapAmount::ExactOutput { output: amount, maximum_input: cap },
                        quote::swap_exact_out(pool.state, direction, amount, cap),
                    )
                } else {
                    (
                        SwapAmount::ExactInput { gross: amount, minimum_output: 1 },
                        quote::swap_exact_in(pool.state, direction, amount, 1),
                    )
                };
                let swap = Swap { input, quote: priced?, label: &label };
                let side = usize::from(!native_sold);
                let ticket = &self.tickets[side];
                let settled = if native_sold {
                    native_sale(node, programs, pool, &mut self.wallet, &mut self.native, ticket, &swap)?
                } else {
                    token_sale(node, programs, pool, &mut self.wallet, &mut self.typed, ticket, &swap)?
                };
                self.tickets[side] = settled.ticket;
                self.payouts[1 - side].push(settled.payout);
            }
            Action::Deposit | Action::Withdraw => {
                let change = match command.action {
                    Action::Deposit => LiquidityChange::Deposit { offered: [8 * CKB, 20_000], minimum_shares: 1 },
                    _ => LiquidityChange::Withdraw { shares: self.expected_shares, minimum: [1, 1] },
                };
                let proceeds =
                    native_pool::liquidity_named(node, &programs.pool, pool, &mut self.wallet, change, false, Some(&label))?;
                if matches!(command.action, Action::Withdraw) {
                    for (payouts, point) in self.payouts.iter_mut().zip(proceeds) {
                        payouts.push(point);
                    }
                }
            }
            Action::Donate { native, token } => self.donate(node, programs, pool, [native.into(), token.into()], &label)?,
        }
        for side in 0..2 {
            self.expected_wallet[side] =
                self.expected_wallet[side].checked_add_signed(posting.wallet_delta[side]).context("wallet posting underflow")?;
            self.expected_backing[side] =
                self.expected_backing[side].checked_sub(posting.claim_debit[side]).context("Claim posting underflow")?;
        }
        self.expected_shares = posting.lp;
        Ok(())
    }

    fn donate(
        &mut self,
        node: &mut Backend,
        programs: &Programs,
        pool: &mut Pool,
        [native, token]: [u128; 2],
        label: &str,
    ) -> Result<()> {
        let wallet = &mut self.wallet;
        let revision = pool.revision + 1;
        let next =
            quote::PoolState { reserve_a: pool.state.reserve_a + native, reserve_b: pool.state.reserve_b + token, ..pool.state };
        let [a, b] = [
            wallet_principal(node, &wallet.a)?.checked_sub(native).context("native donation exceeds wallet")?,
            value(node, &wallet.b)?.checked_sub(token).context("token donation exceeds wallet")?,
        ];
        let mut inputs = pool.points.clone();
        inputs.extend([wallet.funding()?, wallet.a.clone(), wallet.b.clone()]);
        let mut outputs = pool.outputs(&programs.pool, next, revision)?;
        outputs.extend([
            wallet_output(node, wallet.key, a)?,
            token_cell(&programs.pool.asset, node, &pool.cells.token, wallet.key, b)?,
            cell(node.owner(wallet.key), None, vec![]),
        ]);
        let args = protocol::witness_args(node, 12, 0, native, token, 0, 0, 0, wallet.key);
        let tx = node.build(&inputs, outputs, 5, vec![programs.pool.pool.witness(&args)?])?;
        let points = submit(node, programs, &tx, label)?;
        wallet.a = points[3].clone();
        wallet.b = points[4].clone();
        pool.observe(node, &points, next, revision)
    }

    fn close(&mut self, node: &mut Backend, programs: &Programs, pool: &Pool, index: usize) -> Result<Value> {
        let [native, typed] = self.expected_backing;
        let key = self.wallet.key;
        let native_payment = wallet_output(node, key, native)?;
        let sponsor = fund_payment_storage(node, &mut self.wallet, measured(&native_payment)?.occupied)?;
        let [native_storage, typed_storage] =
            [&self.tickets[0], &self.tickets[1]].map(|point| u64::from(node.live[point].0.capacity()));
        let mut native_refund = cell(node.owner(key), None, vec![]);
        set_capacity(&mut native_refund, native_storage);
        let [typed_state, reserve, token_payment, mut typed_refund] =
            self.typed.release(node, programs, key, key, &self.tickets[1], typed)?;
        set_capacity(&mut typed_refund, typed_storage);
        let native_outputs = [self.native.state(programs, 0, self.native.revision + 1)?, native_payment, native_refund];
        let typed_outputs = [typed_state, reserve, token_payment, typed_refund];
        let points = lifecycle::complete(
            node,
            programs,
            &[
                Leg {
                    operation: ClaimOperation::Redeem(Backing::Native),
                    inputs: &[self.native.point.clone(), self.tickets[0].clone(), sponsor],
                    outputs: &native_outputs,
                },
                Leg {
                    operation: ClaimOperation::Redeem(Backing::Token),
                    inputs: &[self.typed.points[0].clone(), self.typed.points[1].clone(), self.tickets[1].clone()],
                    outputs: &typed_outputs,
                },
            ],
            &[self.wallet.funding()?],
            cell(node.owner(key), None, vec![]),
            &format!("native-campaign-close-{index}"),
        )?;
        self.native.continue_at(node, &points[0], 0)?;
        self.typed.continue_at(&points[3..], 0);
        observe_vault(node, &self.typed)?;
        for (slot, capacity) in [(2, native_storage), (6, typed_storage)] {
            let (output, data) = node.refresh(&points[slot])?;
            ensure!(
                output.lock() == node.owner(key)
                    && output.type_().is_none()
                    && data.is_empty()
                    && u64::from(output.capacity()) == capacity,
                "closing Claim storage refund differs"
            );
        }
        self.payouts[0].push(points[1].clone());
        self.payouts[1].push(points[5].clone());
        self.expected_wallet[0] += native;
        self.expected_wallet[1] += typed;
        self.expected_backing = [0; 2];
        let balances = self.wallet_balances(node, pool)?;
        let delta = [0, 1].map(|side| balances[side] as i128 - self.opening_wallet[side] as i128);
        Ok(json!({"owner":key,"redeemed":[native,typed],"claim_backing":[0,0],"wallet":balances,
                  "wallet_delta":delta,"claim_storage_refunds":[native_storage,typed_storage],"retained_lp":self.expected_shares}))
    }
}

pub(crate) fn run(node: &mut Backend, programs: &Programs, seed: u64) -> Result<()> {
    let plan = Plan::generate(seed);
    let postings = native_claim_plan::quote_plan(&plan).map_err(|(id, error)| anyhow::anyhow!("command {id}: {error}"))?;
    node.records.push(json!({"case":"native-campaign-plan","status":"matched","plan":plan}));
    let funding = [(node.key_labels[0], 30), (node.key_labels[1], 26)];
    let [mut provider, mut trader] = protocol::deploy_and_fund(node, &programs.all(), funding)?;
    let token = native_pool::fund_wallets_with_inventory(node, &programs.pool.asset, &mut provider, &mut trader, [10_000_000; 2])?;
    let mut pool = native_pool::initialise(node, &programs.pool, token, &mut provider)?;
    provider.a = packed::OutPoint::new(pool.points[0].tx_hash(), 3);
    provider.b = packed::OutPoint::new(pool.points[0].tx_hash(), 4);
    let mut holders = [Holder::open(node, programs, &pool, provider)?, Holder::open(node, programs, &pool, trader)?];
    let totals = [0, 1].map(|side| {
        native_claim_plan::OPENING[side] + holders.iter().map(|holder| holder.opening_wallet[side] + BACKING[side]).sum::<u128>()
    });
    for (command, posting) in plan.commands.iter().zip(&postings) {
        holders[command.owner]
            .apply(node, programs, &mut pool, command, posting)
            .with_context(|| format!("native campaign command {}", command.id))?;
        let reserves = [u128::from(pool.native(node)?.tradable()), value(node, &pool.points[2])?];
        let shares =
            protocol::sum_amounts(node.live.values().filter(|cell| cell.0.type_().to_opt().as_ref() == Some(&pool.cells.lp)))?;
        let [a, b, supply] = ["a", "b", "supply"].map(|key| posting.step[key].as_str().and_then(|amount| amount.parse::<u128>().ok()));
        ensure!(
            [Some(reserves[0]), Some(reserves[1]), Some(shares)] == [a, b, supply] && shares == pool.state.total_lp,
            "pool or LP account differs from independent model"
        );
        let owners = [holders[0].observe(node, &pool)?, holders[1].observe(node, &pool)?];
        let observed = [0, 1].map(|side| {
            reserves[side] + holders.iter().map(|holder| holder.expected_wallet[side] + holder.expected_backing[side]).sum::<u128>()
        });
        ensure!(observed == totals, "campaign tracked asset conservation differs");
        node.records.push(json!({"case":"native-campaign-posting","status":"matched","command":command,"quote":posting.step,
            "observed":{"reserves":reserves,"owners":owners,"revision":pool.revision,"asset_totals":observed,"share_supply":shares}}));
    }
    for (index, holder) in holders.iter_mut().enumerate() {
        ensure!(holder.wallet.lp.is_none(), "campaign closure retains circulating LP shares");
        let closing = holder.close(node, programs, &pool, index)?;
        node.records.push(json!({"case":"native-campaign-closing","status":"matched","closing":closing}));
    }
    Ok(())
}
