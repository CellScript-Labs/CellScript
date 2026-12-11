use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const OPENING: [u128; 2] = [500 * CKB, 500_000];
const MAX_COMMANDS: usize = 40;
pub(super) const CLOSE_ID: u32 = MAX_COMMANDS as u32;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "operation")]
pub(super) enum Action {
    ExactInput { native_sold: bool, amount: u64 },
    ExactOutput { native_sold: bool, amount: u64 },
    Deposit,
    Donate { native: u64, token: u64 },
    Withdraw,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct Command {
    pub id: u32,
    pub owner: usize,
    #[serde(flatten)]
    pub action: Action,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Plan {
    pub seed: u64,
    pub commands: Vec<Command>,
}

impl Plan {
    pub(super) fn generate(seed: u64) -> Self {
        // A fixed SplitMix64 stream keeps archived seeds portable.
        let mut word = seed;
        let mut next = || {
            word = word.wrapping_add(0x9e3779b97f4a7c15);
            let first = (word ^ (word >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
            let second = (first ^ (first >> 27)).wrapping_mul(0x94d049bb133111eb);
            second ^ (second >> 31)
        };
        let mut commands = Vec::new();
        let mut push = |owner, action| commands.push(Command { id: commands.len() as u32, owner, action });
        for round in 0..4 {
            let provider = round % 2;
            push(provider, Action::Deposit);
            let mut trades = [
                Action::ExactInput { native_sold: true, amount: (1 + next() % 4) * CKB as u64 },
                Action::ExactInput { native_sold: false, amount: 300 + next() % 2_200 },
                Action::ExactOutput { native_sold: true, amount: 300 + next() % 2_200 },
                Action::ExactOutput { native_sold: false, amount: (1 + next() % 3) * CKB as u64 },
            ];
            for end in (1..trades.len()).rev() {
                trades.swap(end, (next() % (end as u64 + 1)) as usize);
            }
            let donor = next() as usize % 2;
            push(provider, trades[0]);
            push(donor, Action::Donate { native: (1 + next() % 3) * CKB as u64, token: 50 + next() % 200 });
            for (index, trade) in trades[1..].iter().enumerate() {
                push((provider + index + 1) % 2, *trade);
            }
            push(provider, Action::Withdraw);
        }
        Self { seed, commands }
    }

    pub(super) fn valid_commands(&self) -> bool {
        if self.commands.len() > MAX_COMMANDS {
            return false;
        }
        let mut positions = [false; 2];
        let mut ids = BTreeSet::new();
        for command in &self.commands {
            if command.owner >= positions.len() || command.id >= MAX_COMMANDS as u32 || !ids.insert(command.id) {
                return false;
            }
            let open = &mut positions[command.owner];
            match command.action {
                Action::Deposit if !*open => *open = true,
                Action::Withdraw if *open => *open = false,
                Action::Deposit | Action::Withdraw => return false,
                Action::ExactInput { native_sold, amount } => {
                    let range = if native_sold { CKB as u64..=4 * CKB as u64 } else { 300..=2_500 };
                    if !range.contains(&amount) {
                        return false;
                    }
                }
                Action::ExactOutput { native_sold, amount } => {
                    let range = if native_sold { 300..=2_500 } else { CKB as u64..=3 * CKB as u64 };
                    if !range.contains(&amount) {
                        return false;
                    }
                }
                Action::Donate { native, token } => {
                    if native > 3 * CKB as u64 || token > 250 || native + token == 0 {
                        return false;
                    }
                }
            }
        }
        // Prefixes may retain open LP rights. The replay settles them during
        // normal cleanup and retains them as obligations on a failing prefix.
        true
    }
}

pub(super) struct Posting {
    pub step: Value,
    pub wallet_delta: [i128; 2],
    pub claim_debit: [u128; 2],
    pub lp: u128,
}

pub(super) type Difference = (u32, &'static str);

pub(super) fn quote_plan(plan: &Plan) -> Result<Vec<Posting>, Difference> {
    let mut state = quote::initialise(OPENING[0], OPENING[1], 30, 1).unwrap().next;
    let mut owned = [0; 2];
    let mut operations = Vec::new();
    let mut proposals = Vec::new();
    let string = |v: u128| v.to_string();
    for command in &plan.commands {
        let native_sold = match command.action {
            Action::ExactInput { native_sold, .. } | Action::ExactOutput { native_sold, .. } => native_sold,
            _ => false,
        };
        let direction = if native_sold { quote::Direction::AForB } else { quote::Direction::BForA };
        let sold = usize::from(!native_sold);
        let before = json!({"a":string(state.reserve_a),"b":string(state.reserve_b),"supply":string(state.total_lp)});
        let mut wallet_delta = [0; 2];
        let mut claim_debit = [0; 2];
        let (next, request, detail) = match command.action {
            Action::ExactInput { amount, .. } | Action::ExactOutput { amount, .. } => {
                let exact_output = matches!(command.action, Action::ExactOutput { .. });
                let amount = u128::from(amount);
                let (kind, result) = if exact_output {
                    let cap = if native_sold { 16 * CKB } else { 20_000 };
                    (if native_sold { "swap_a_out" } else { "swap_b_out" }, quote::swap_exact_out(state, direction, amount, cap))
                } else {
                    (if native_sold { "swap_a" } else { "swap_b" }, quote::swap_exact_in(state, direction, amount, 1))
                };
                let q = result.map_err(|_| (command.id, "sdk-swap"))?;
                claim_debit[sold] = q.amount_in;
                wallet_delta[1 - sold] = q.amount_out as i128;
                (
                    q.next,
                    json!({"kind":kind,"amount":string(amount)}),
                    json!({"input":string(q.amount_in),"received":string(q.amount_out)}),
                )
            }
            Action::Deposit => {
                let q = quote::deposit(state, 8 * CKB, 20_000, 1).map_err(|_| (command.id, "sdk-deposit"))?;
                owned[command.owner] = q.minted;
                wallet_delta = [-(q.used_a as i128), -(q.used_b as i128)];
                (
                    q.next,
                    json!({"kind":"deposit","a":string(8*CKB),"b":"20000"}),
                    json!({"minted":string(q.minted),"usedA":string(q.used_a),"usedB":string(q.used_b),
                           "refundA":string(q.refund_a),"refundB":string(q.refund_b)}),
                )
            }
            Action::Withdraw => {
                let burned = std::mem::take(&mut owned[command.owner]);
                let q = quote::withdraw(state, burned, 1, 1).map_err(|_| (command.id, "sdk-withdraw"))?;
                wallet_delta = [q.paid_a as i128, q.paid_b as i128];
                (
                    q.next,
                    json!({"kind":"withdraw","shares":string(burned)}),
                    json!({"burned":string(burned),"paidA":string(q.paid_a),"paidB":string(q.paid_b)}),
                )
            }
            Action::Donate { native, token } => {
                let [a, b] = [native, token].map(u128::from);
                wallet_delta = [-(a as i128), -(b as i128)];
                (
                    quote::PoolState { reserve_a: state.reserve_a + a, reserve_b: state.reserve_b + b, ..state },
                    json!({"kind":"donate","a":string(a),"b":string(b)}),
                    json!({"addedA":string(a),"addedB":string(b)}),
                )
            }
        };
        let mut step = detail;
        step["operation"] = request["kind"].clone();
        step["before"] = before;
        step["a"] = json!(string(next.reserve_a));
        step["b"] = json!(string(next.reserve_b));
        step["supply"] = json!(string(next.total_lp));
        proposals.push(Posting { step, wallet_delta, claim_debit, lp: owned[command.owner] });
        operations.push(request);
        state = next;
    }
    let reference = model_with_reserves(OPENING, &operations);
    for (index, posting) in proposals.iter().enumerate() {
        if posting.step != reference[index + 1] {
            return Err((plan.commands[index].id, "independent-price"));
        }
    }
    Ok(proposals)
}

pub(super) fn shrink(mut plan: Plan, mut reproduces: impl FnMut(&Plan) -> bool) -> (Plan, usize) {
    let mut attempts = 0;
    let mut parts = 2usize;
    while !plan.commands.is_empty() {
        let chunk = plan.commands.len().div_ceil(parts);
        let mut reduced = false;
        for start in (0..plan.commands.len()).step_by(chunk) {
            let end = (start + chunk).min(plan.commands.len());
            let mut candidate = plan.clone();
            candidate.commands.drain(start..end);
            if candidate.valid_commands() {
                attempts += 1;
                if reproduces(&candidate) {
                    plan = candidate;
                    parts = parts.saturating_sub(1).max(2);
                    reduced = true;
                    break;
                }
            }
        }
        if !reduced {
            if chunk == 1 {
                break;
            }
            parts = (parts * 2).min(plan.commands.len());
        }
    }
    (plan, attempts)
}
