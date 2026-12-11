//! Bounded ordered settlement over separately authenticated concentrated pools.

use super::{
    concentrated_pool::{Digest, PoolBalances, SettlementDeployment},
    concentrated_positions::{FundingChange, TickRange, MAX_AMOUNT},
    concentrated_range_settlement::{
        append_funding_record, prepare_funding, replay_range_funding, PositionFunding, RANGE_RECORD_BYTES,
    },
    concentrated_settlement::{apply_donation, order_words, prepare_swap, request_from_order, reserves_fit, STEP_BYTES},
    concentrated_swaps::Request,
    concentrated_tick_index::TickIndex,
};
use std::collections::BTreeSet;

pub const MODE: u64 = 73;
pub const CLAIM_MODE: u64 = 74;
pub const POSITION_MODE: u64 = 75;
pub const MAX_POOLS: usize = 3;
pub const MAX_ASSETS: usize = 4;
pub const MAX_OWNERS: usize = 4;
pub const MAX_OPERATIONS: usize = 8;
pub const HEADER_BYTES: usize = 24;
pub const ROW_BYTES: usize = 104;
const MAX_STEPS: usize = 16;
const MAGIC: &[u8; 8] = b"CSBATCH2";
const CLAIM_MAGIC: &[u8; 8] = b"CSBATCH3";
const POSITION_MAGIC: &[u8; 8] = b"CSBATCH4";
const MAX_CLAIMS: usize = 2;
const MAX_POSITIONS: usize = 2;
const MAX_FUNDINGS: usize = 4;

pub struct Market {
    pub pool: Digest,
    pub assets: [Digest; 2],
    pub fee: u64,
    pub spacing: u64,
    pub deployment: Digest,
    pub balances: PoolBalances,
    pub index: TickIndex,
}

#[derive(Clone, Copy)]
pub enum Action {
    Swap { pool: usize, request: Request },
    Donate { pool: usize, amounts: [u64; 2] },
    Pay { recipient: usize, asset: usize, amount: u64 },
    Forfeit { pool: usize, side: usize, amount: u64 },
    Redeem { claim: usize, amount: u64 },
    FundPosition { pool: usize, position: usize, change: FundingChange, liquidity: u64 },
}

#[derive(Clone, Copy)]
pub struct Operation {
    pub owner: usize,
    pub action: Action,
}

pub struct Execution {
    pub closing: Vec<Vec<u128>>,
    pub redeemed: Vec<u128>,
    pub markets: Vec<Market>,
    pub positions: Vec<PositionFunding>,
    pub mode: u64,
    pub tape: Vec<u8>,
    pub wallet_postings: Vec<Vec<WalletPosting>>,
    rows_start: usize,
}

pub struct WalletPosting {
    pub owner: usize,
    pub asset: usize,
    pub change: WalletChange,
}

pub enum WalletChange {
    Debit(u128),
    Credit(u128),
}

impl Execution {
    /// Assemble the existing transcript records and their proofs in the
    /// caller's dependency order. The quote still checks the signed order.
    pub fn tape_for_order(&self, order: &[usize]) -> Option<Vec<u8>> {
        let count = self.wallet_postings.len();
        if order.len() != count || order.iter().any(|&index| index >= count) || order.iter().collect::<BTreeSet<_>>().len() != count {
            return None;
        }
        let rows_end = self.rows_start.checked_add(count.checked_mul(ROW_BYTES)?)?;
        let rows = self.tape.get(self.rows_start..rows_end)?;
        let mut proof_cursor = rows_end;
        let mut proofs = Vec::with_capacity(count);
        for row in rows.chunks_exact(ROW_BYTES) {
            let row = Row::parse(row)?;
            if row.steps > MAX_STEPS {
                return None;
            }
            let end = proof_cursor.checked_add(row.proof_bytes())?;
            proofs.push(self.tape.get(proof_cursor..end)?);
            proof_cursor = end;
        }
        if proof_cursor != self.tape.len() {
            return None;
        }
        let mut tape = self.tape[..self.rows_start].to_vec();
        for &index in order {
            tape.extend_from_slice(&rows[index * ROW_BYTES..(index + 1) * ROW_BYTES]);
        }
        for &index in order {
            tape.extend_from_slice(proofs[index]);
        }
        Some(tape)
    }
}

pub struct ClaimCredit {
    pub owner: usize,
    pub asset: Digest,
    pub vault: Digest,
    pub ticket: u128,
    pub supply: u128,
}

pub struct PositionLane {
    pub owner: usize,
    pub pool: usize,
    pub identity: Digest,
    pub state: PositionFunding,
}

pub struct PositionInputs<'a> {
    pub positions: &'a [PositionLane],
    pub codes: [Digest; 6],
}

struct PoolPosting {
    market: Market,
    proof: Vec<u8>,
    fill: Option<[u64; 2]>,
}

#[derive(Clone, Copy)]
struct Row {
    kind: u64,
    owner: usize,
    selector: usize,
    recipient: usize,
    amount: u64,
    limit: u64,
    price_limit: u128,
    tick: u64,
    steps: usize,
    gross: u64,
    payout: u64,
    pool: usize,
}

impl Row {
    fn operation(operation: Operation) -> Self {
        let mut row = Self {
            kind: 0,
            owner: operation.owner,
            selector: 0,
            recipient: 0,
            amount: 0,
            limit: 0,
            price_limit: 0,
            tick: 0,
            steps: 0,
            gross: 0,
            payout: 0,
            pool: 0,
        };
        match operation.action {
            Action::Swap { pool, request } => {
                let (mode, amount, limit) = order_words(request);
                row.pool = pool;
                row.selector = mode as usize;
                row.amount = amount;
                row.limit = limit;
                row.price_limit = request.price_limit;
            }
            Action::Donate { pool, amounts } => {
                row.kind = 1;
                row.pool = pool;
                [row.amount, row.limit] = amounts;
            }
            Action::Pay { recipient, asset, amount } => {
                row.kind = 2;
                row.recipient = recipient;
                row.selector = asset;
                row.amount = amount;
            }
            Action::Forfeit { pool, side, amount } => {
                row.kind = 3;
                row.pool = pool;
                row.selector = side;
                row.amount = amount;
            }
            Action::Redeem { claim, amount } => {
                row.kind = 4;
                row.selector = claim;
                row.amount = amount;
            }
            Action::FundPosition { pool, position, change, liquidity } => {
                row.kind = if change == FundingChange::Add { 5 } else { 6 };
                row.pool = pool;
                row.selector = position;
                row.amount = liquidity;
            }
        }
        row
    }

    fn bytes(self, tape: &mut Vec<u8>) {
        tape.extend(
            [self.kind, self.owner as u64, self.selector as u64, self.recipient as u64, self.amount, self.limit]
                .into_iter()
                .flat_map(u64::to_le_bytes),
        );
        tape.extend(self.price_limit.to_le_bytes());
        tape.extend([self.tick, self.steps as u64, self.gross, self.payout, self.pool as u64].into_iter().flat_map(u64::to_le_bytes));
    }

    fn parse(bytes: &[u8]) -> Option<Self> {
        let word = |offset| Some(u64::from_le_bytes(bytes.get(offset..offset + 8)?.try_into().ok()?));
        let index = |offset| usize::try_from(word(offset)?).ok();
        Some(Self {
            kind: word(0)?,
            owner: index(8)?,
            selector: index(16)?,
            recipient: index(24)?,
            amount: word(32)?,
            limit: word(40)?,
            price_limit: u128::from_le_bytes(bytes.get(48..64)?.try_into().ok()?),
            tick: word(64)?,
            steps: index(72)?,
            gross: word(80)?,
            payout: word(88)?,
            pool: index(96)?,
        })
    }

    fn valid(self, ledger: &Ledger) -> bool {
        if self.owner >= ledger.opening.len() || self.pool >= ledger.sides.len() || self.amount > MAX_AMOUNT || self.limit > MAX_AMOUNT
        {
            return false;
        }
        if self.kind == 0 {
            return self.selector <= 3
                && self.recipient == 0
                && (1..=8).contains(&self.steps)
                && (1..=MAX_AMOUNT).contains(&self.gross)
                && (1..=MAX_AMOUNT).contains(&self.payout);
        }
        if matches!(self.kind, 5 | 6) {
            return self.recipient == 0
                && self.amount > 0
                && self.limit == 0
                && self.price_limit == 0
                && self.tick == 0
                && self.steps == 0
                && self.gross <= MAX_AMOUNT
                && self.payout <= MAX_AMOUNT
                && ledger.positions.get(self.selector) == Some(&[self.owner, self.pool]);
        }
        if self.price_limit != 0
            || self.tick != 0
            || self.steps != 0
            || self.gross != 0
            || self.payout != 0
            || (self.amount == 0 && self.limit == 0)
        {
            return false;
        }
        match self.kind {
            1 => self.selector == 0 && self.recipient == 0,
            2 => {
                self.pool == 0
                    && self.selector < ledger.assets.len()
                    && self.recipient < ledger.opening.len()
                    && self.recipient != self.owner
                    && self.amount != 0
                    && self.limit == 0
            }
            3 => self.selector <= 1 && self.recipient == 0 && self.amount != 0 && self.limit == 0,
            4 => {
                self.pool == 0
                    && self.recipient == 0
                    && self.amount != 0
                    && self.limit == 0
                    && ledger.claims.get(self.selector).is_some_and(|claim| claim[0] == self.owner)
            }
            _ => false,
        }
    }

    fn proof_bytes(self) -> usize {
        match self.kind {
            0 => self.steps * STEP_BYTES,
            5 | 6 => RANGE_RECORD_BYTES,
            _ => 0,
        }
    }

    fn funding_change(self) -> FundingChange {
        if self.kind == 5 {
            FundingChange::Add
        } else {
            FundingChange::Remove
        }
    }
}

struct Ledger {
    assets: Vec<Digest>,
    sides: Vec<[usize; 2]>,
    opening: Vec<Vec<u128>>,
    balances: Vec<Vec<u128>>,
    claims: Vec<[usize; 2]>,
    redeemed: Vec<u128>,
    positions: Vec<[usize; 2]>,
    funded: Vec<bool>,
}

impl Ledger {
    fn new(
        assets: Vec<Digest>,
        sides: Vec<[usize; 2]>,
        opening: Vec<Vec<u128>>,
        claims: Vec<[usize; 2]>,
        positions: Vec<[usize; 2]>,
    ) -> Option<Self> {
        if !(2..=MAX_POOLS).contains(&sides.len())
            || !(2..=MAX_ASSETS).contains(&assets.len())
            || !(1..=MAX_OWNERS).contains(&opening.len())
            || assets.iter().collect::<BTreeSet<_>>().len() != assets.len()
            || assets.contains(&[0; 32])
            || sides.iter().any(|[a, b]| a == b || *a >= assets.len() || *b >= assets.len())
            || (0..assets.len()).any(|asset| !sides.iter().any(|pair| pair.contains(&asset)))
            || claims.len() > MAX_CLAIMS
            || claims.iter().any(|[owner, asset]| *owner >= opening.len() || *asset >= assets.len())
            || positions.len() > MAX_POSITIONS
            || positions.iter().any(|[owner, pool]| *owner >= opening.len() || *pool >= sides.len())
            || 4 * sides.len() + opening.len() * assets.len() + 3 * claims.len() + positions.len() + 1 > 32
            || opening
                .iter()
                .any(|wallet| wallet.len() != assets.len() || wallet.iter().any(|balance| *balance > u128::from(MAX_AMOUNT)))
        {
            return None;
        }
        let redeemed = vec![0; claims.len()];
        let funded = vec![false; positions.len()];
        Some(Self { assets, sides, balances: opening.clone(), opening, claims, redeemed, positions, funded })
    }

    fn post(&mut self, row: Row) -> Option<()> {
        if !row.valid(self) {
            return None;
        }
        let sides = self.sides[row.pool];
        match row.kind {
            0 => {
                let sold = row.selector % 2;
                self.debit(row.owner, sides[sold], row.gross)?;
                self.credit(row.owner, sides[1 - sold], row.payout)?;
            }
            1 => {
                self.debit(row.owner, sides[0], row.amount)?;
                self.debit(row.owner, sides[1], row.limit)?;
            }
            2 => {
                self.debit(row.owner, row.selector, row.amount)?;
                self.credit(row.recipient, row.selector, row.amount)?;
            }
            3 => {
                let asset = sides[row.selector];
                self.debit(row.owner, asset, row.amount)?;
                if self.balances[row.owner][asset] < self.opening[row.owner][asset] {
                    return None;
                }
            }
            4 => {
                let asset = self.claims[row.selector][1];
                let total = &mut self.redeemed[row.selector];
                *total = total.checked_add(u128::from(row.amount)).filter(|amount| *amount <= u128::from(MAX_AMOUNT))?;
                self.credit(row.owner, asset, row.amount)?;
            }
            5 | 6 => {
                for (asset, amount) in sides.into_iter().zip([row.gross, row.payout]) {
                    match row.funding_change() {
                        FundingChange::Add => self.debit(row.owner, asset, amount)?,
                        FundingChange::Remove => self.credit(row.owner, asset, amount)?,
                    }
                }
                self.funded[row.selector] = true;
            }
            _ => return None,
        }
        Some(())
    }

    fn debit(&mut self, owner: usize, asset: usize, amount: u64) -> Option<()> {
        self.balances[owner][asset] = self.balances[owner][asset].checked_sub(u128::from(amount))?;
        Some(())
    }

    fn credit(&mut self, owner: usize, asset: usize, amount: u64) -> Option<()> {
        let balance = &mut self.balances[owner][asset];
        *balance = balance.checked_add(u128::from(amount)).filter(|value| *value <= u128::from(MAX_AMOUNT))?;
        Some(())
    }
}

pub fn asset_catalog(markets: &[Market]) -> Vec<Digest> {
    markets.iter().flat_map(|market| market.assets).collect::<BTreeSet<_>>().into_iter().collect()
}

pub fn receipt_fields(pool: Digest, sponsor: Digest, owners: usize, operations: usize, mode: u64) -> [(&'static str, Vec<u8>); 6] {
    [
        ("pool", pool.to_vec()),
        ("owner", sponsor.to_vec()),
        ("mode", mode.to_le_bytes().to_vec()),
        ("specified", (owners as u64).to_le_bytes().to_vec()),
        ("limit", (operations as u64).to_le_bytes().to_vec()),
        ("price_limit", 0u128.to_le_bytes().to_vec()),
    ]
}

pub fn prepare(markets: Vec<Market>, opening: Vec<Vec<u128>>, operations: &[Operation]) -> Option<Execution> {
    prepare_with_claims(markets, opening, operations, &[])
}

pub fn prepare_with_claims(
    markets: Vec<Market>,
    opening: Vec<Vec<u128>>,
    operations: &[Operation],
    claims: &[ClaimCredit],
) -> Option<Execution> {
    prepare_batch(markets, opening, operations, claims, None)
}

pub fn prepare_batch(
    markets: Vec<Market>,
    opening: Vec<Vec<u128>>,
    operations: &[Operation],
    claims: &[ClaimCredit],
    positions: Option<PositionInputs<'_>>,
) -> Option<Execution> {
    let assets = asset_catalog(&markets);
    let sides = markets
        .iter()
        .map(|market| market.assets.map(|asset| assets.binary_search(&asset).expect("market asset in catalog")))
        .collect();
    let claim_lanes =
        claims.iter().map(|claim| Some([claim.owner, assets.binary_search(&claim.asset).ok()?])).collect::<Option<Vec<_>>>()?;
    let position_lanes = positions.as_ref().map_or(&[][..], |inputs| inputs.positions);
    let mut ledger =
        Ledger::new(assets, sides, opening, claim_lanes, position_lanes.iter().map(|lane| [lane.owner, lane.pool]).collect())?;
    if !(1..=MAX_OPERATIONS).contains(&operations.len())
        || markets.iter().map(|market| market.pool).collect::<BTreeSet<_>>().len() != markets.len()
        || markets.iter().any(|market| !market.index.matches(market.pool, market.balances.root) || !reserves_fit(market.balances))
        || claims.iter().map(|claim| claim.vault).collect::<BTreeSet<_>>().len() != claims.len()
        || claims.iter().any(|claim| claim.ticket == 0 || claim.ticket > claim.supply || claim.supply > u128::from(MAX_AMOUNT))
    {
        return None;
    }
    if let Some(inputs) = &positions {
        let deployment = SettlementDeployment::new(inputs.codes).committed;
        if inputs.positions.is_empty()
            || inputs.positions.iter().map(|lane| lane.identity).collect::<BTreeSet<_>>().len() != inputs.positions.len()
            || markets.iter().any(|market| market.deployment != deployment)
            || inputs.positions.iter().any(|lane| lane.state.opening.pool != markets[lane.pool].pool)
        {
            return None;
        }
    }
    let mut markets: Vec<_> = markets.into_iter().map(Some).collect();
    let mut used = vec![false; markets.len()];
    let mut rows = Vec::with_capacity(operations.len());
    let mut wallet_postings = Vec::with_capacity(operations.len());
    let mut proof = Vec::new();
    let mut steps = 0;
    let mut fundings = 0;
    let mut position_states = position_lanes.iter().map(|lane| lane.state).collect::<Vec<_>>();
    for &operation in operations {
        let mut row = Row::operation(operation);
        if !matches!(row.kind, 2 | 4) {
            let market = markets.get_mut(row.pool)?;
            let prior = market.take()?;
            let request = match operation.action {
                Action::Swap { request, .. } if request.fee_bps == prior.fee => Some(request),
                Action::Swap { .. } => return None,
                _ => None,
            };
            let posted = if matches!(row.kind, 5 | 6) {
                let balance = position_states.get_mut(row.selector)?;
                fundings += 1;
                apply_funding(prior, row, balance)?
            } else {
                apply_pool(prior, row, request)?
            };
            if let Some([gross, payout]) = posted.fill {
                if row.kind == 0 {
                    row.tick = posted.market.balances.tick;
                    row.steps = posted.proof.len() / STEP_BYTES;
                    steps += row.steps;
                }
                row.gross = gross;
                row.payout = payout;
                proof.extend(posted.proof);
            }
            *market = Some(posted.market);
            used[row.pool] = true;
        }
        let before = ledger.balances.clone();
        ledger.post(row)?;
        let mut postings = Vec::new();
        for (owner, (before, after)) in before.into_iter().zip(&ledger.balances).enumerate() {
            for (asset, (before, &after)) in before.into_iter().zip(after).enumerate() {
                let change = match before.cmp(&after) {
                    std::cmp::Ordering::Less => WalletChange::Credit(after - before),
                    std::cmp::Ordering::Greater => WalletChange::Debit(before - after),
                    std::cmp::Ordering::Equal => continue,
                };
                postings.push(WalletPosting { owner, asset, change });
            }
        }
        wallet_postings.push(postings);
        rows.push(row);
    }
    if steps > MAX_STEPS || fundings > MAX_FUNDINGS || used.into_iter().any(|used| !used) || ledger.funded.contains(&false) {
        return None;
    }
    if ledger.redeemed.iter().zip(claims).any(|(spent, claim)| *spent == 0 || *spent > claim.ticket) {
        return None;
    }
    let (magic, mode) = if positions.is_some() {
        (POSITION_MAGIC, POSITION_MODE)
    } else if claims.is_empty() {
        (MAGIC, MODE)
    } else {
        (CLAIM_MAGIC, CLAIM_MODE)
    };
    let mut tape = magic.to_vec();
    tape.extend((ledger.sides.len() as u64).to_le_bytes());
    tape.extend((ledger.assets.len() as u64).to_le_bytes());
    if mode != MODE {
        tape.extend((claims.len() as u64).to_le_bytes());
    }
    if mode == POSITION_MODE {
        tape.extend((ledger.positions.len() as u64).to_le_bytes());
    }
    tape.extend(ledger.assets.iter().flatten().copied());
    tape.extend(ledger.sides.iter().flatten().flat_map(|side| (*side as u64).to_le_bytes()));
    tape.extend(ledger.claims.iter().flatten().flat_map(|lane| (*lane as u64).to_le_bytes()));
    if let Some(inputs) = positions {
        tape.extend(ledger.positions.iter().flatten().flat_map(|lane| (*lane as u64).to_le_bytes()));
        tape.extend(inputs.codes[..5].iter().flatten());
    }
    tape.extend(ledger.opening.iter().flatten().flat_map(|balance| balance.to_le_bytes()));
    let rows_start = tape.len();
    for row in rows {
        row.bytes(&mut tape);
    }
    tape.extend(proof);
    let markets = markets.into_iter().map(|market| finish(market?)).collect::<Option<Vec<_>>>()?;
    Some(Execution {
        closing: ledger.balances,
        redeemed: ledger.redeemed,
        markets,
        positions: position_states,
        mode,
        tape,
        wallet_postings,
        rows_start,
    })
}

fn apply_funding(mut market: Market, row: Row, position: &mut PositionFunding) -> Option<PoolPosting> {
    let funded = prepare_funding(market.spacing, market.balances, &market.index, *position, row.funding_change(), row.amount)?;
    let mut proof = Vec::with_capacity(RANGE_RECORD_BYTES);
    append_funding_record(&mut proof, &funded);
    let fill = [u64::try_from(funded.principal[0]).ok()?, u64::try_from(funded.principal[1]).ok()?];
    market.index = market.index.apply_range_update(&funded.update)?;
    market.balances = funded.balances;
    *position = funded.position;
    Some(PoolPosting { market, proof, fill: Some(fill) })
}

fn apply_pool(mut market: Market, row: Row, request: Option<Request>) -> Option<PoolPosting> {
    let (proof, fill) = match row.kind {
        0 => {
            let request =
                request.or_else(|| request_from_order(row.selector as u64, row.amount, row.limit, row.price_limit, market.fee))?;
            let trade = prepare_swap(market.pool, market.balances, market.index, request)?;
            market.index = trade.index;
            market.balances = PoolBalances { revision: market.balances.revision, ..trade.successor };
            (trade.proof, Some([trade.input, trade.output]))
        }
        1 => {
            let amounts = [row.amount, row.limit];
            (market.balances, _) = apply_donation(market.balances, amounts.map(u128::from), amounts)?;
            (Vec::new(), None)
        }
        3 => {
            let surplus = market.balances.surplus.get_mut(row.selector)?;
            *surplus = surplus.checked_add(u128::from(row.amount))?;
            if !reserves_fit(market.balances) {
                return None;
            }
            (Vec::new(), None)
        }
        _ => return None,
    };
    Some(PoolPosting { market, proof, fill })
}

fn finish(mut market: Market) -> Option<Market> {
    market.balances.revision = market.balances.revision.checked_add(1)?;
    Some(market)
}

pub struct Replay {
    pub mode: u64,
    pub pools: usize,
    pub assets: Vec<Digest>,
    pub closing: Vec<Vec<u128>>,
    pub redeemed: Vec<u128>,
    pub positions: usize,
    pub market: Market,
}

pub fn replay(
    mut market: Market,
    own: usize,
    owners: usize,
    operations: usize,
    tape: &[u8],
    receipt_code: Digest,
    position_range: impl Fn(usize, usize) -> Option<TickRange>,
) -> Option<Replay> {
    if !(1..=MAX_OPERATIONS).contains(&operations) || !(1..=MAX_OWNERS).contains(&owners) {
        return None;
    }
    let word = |offset| usize::try_from(u64::from_le_bytes(tape.get(offset..offset + 8)?.try_into().ok()?)).ok();
    let (mode, header, claim_count, positions) = match tape.get(..8)? {
        magic if magic == MAGIC => (MODE, HEADER_BYTES, 0, 0),
        magic if magic == CLAIM_MAGIC => {
            let count = word(24)?;
            if !(1..=MAX_CLAIMS).contains(&count) {
                return None;
            }
            (CLAIM_MODE, 32, count, 0)
        }
        magic if magic == POSITION_MAGIC => {
            let claims = word(24)?;
            let positions = word(32)?;
            if claims > MAX_CLAIMS || !(1..=MAX_POSITIONS).contains(&positions) {
                return None;
            }
            (POSITION_MODE, 40, claims, positions)
        }
        _ => return None,
    };
    let pools = word(8)?;
    let asset_count = word(16)?;
    if !(2..=MAX_POOLS).contains(&pools) || !(2..=MAX_ASSETS).contains(&asset_count) || own >= pools {
        return None;
    }
    let maps = header + asset_count * 32;
    let claim_offset = maps + pools * 16;
    let position_offset = claim_offset + claim_count * 16;
    let deployment_offset = position_offset + positions * 16;
    let opening_offset = deployment_offset + if positions > 0 { 160 } else { 0 };
    let row_start = opening_offset + owners * asset_count * 16;
    let step_start = row_start + operations * ROW_BYTES;
    let assets = tape.get(header..maps)?.chunks_exact(32).map(|asset| asset.try_into().ok()).collect::<Option<Vec<Digest>>>()?;
    let sides = (0..pools).map(|index| Some([word(maps + 16 * index)?, word(maps + 16 * index + 8)?])).collect::<Option<Vec<_>>>()?;
    let claims = (0..claim_count)
        .map(|index| Some([word(claim_offset + 16 * index)?, word(claim_offset + 16 * index + 8)?]))
        .collect::<Option<Vec<_>>>()?;
    let position_lanes = (0..positions)
        .map(|index| Some([word(position_offset + 16 * index)?, word(position_offset + 16 * index + 8)?]))
        .collect::<Option<Vec<_>>>()?;
    if positions > 0 {
        let mut codes = [receipt_code; 6];
        for (index, bytes) in tape.get(deployment_offset..opening_offset)?.chunks_exact(32).enumerate() {
            codes[index] = bytes.try_into().ok()?;
        }
        if SettlementDeployment::new(codes).committed != market.deployment {
            return None;
        }
    }
    let opening = tape
        .get(opening_offset..row_start)?
        .chunks_exact(asset_count * 16)
        .map(|wallet| {
            wallet.chunks_exact(16).map(|amount| Some(u128::from_le_bytes(amount.try_into().ok()?))).collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let mut ledger = Ledger::new(assets, sides, opening, claims, position_lanes)?;
    if ledger.sides[own].map(|index| ledger.assets[index]) != market.assets {
        return None;
    }
    let mut next_step = step_start;
    let mut steps = 0;
    let mut fundings = 0;
    let mut used = vec![false; pools];
    for bytes in tape.get(row_start..step_start)?.chunks_exact(ROW_BYTES) {
        let row = Row::parse(bytes)?;
        ledger.post(row)?;
        let limit = next_step.checked_add(row.proof_bytes())?;
        let record = tape.get(next_step..limit)?;
        steps += row.steps;
        if matches!(row.kind, 5 | 6) {
            fundings += 1;
        }
        if !matches!(row.kind, 2 | 4) {
            used[row.pool] = true;
            if row.pool == own {
                if matches!(row.kind, 5 | 6) {
                    let slot = 4 * pools + owners * asset_count + 3 * claim_count + row.selector;
                    let wallet_slot = 4 * pools + row.owner * asset_count;
                    let range = position_range(slot, wallet_slot)?;
                    if record[..16] != u128::from(row.gross).to_le_bytes() || record[16..32] != u128::from(row.payout).to_le_bytes() {
                        return None;
                    }
                    let (balances, index) =
                        replay_range_funding(market.balances, market.index, range, row.funding_change(), row.amount, record)?;
                    market.balances = balances;
                    market.index = index;
                } else {
                    let posted = apply_pool(market, row, None)?;
                    if let Some(fill) = posted.fill
                        && (fill != [row.gross, row.payout] || posted.market.balances.tick != row.tick)
                    {
                        return None;
                    }
                    if posted.proof != record {
                        return None;
                    }
                    market = posted.market;
                }
            }
        }
        next_step = limit;
    }
    if next_step != tape.len()
        || steps > MAX_STEPS
        || fundings > MAX_FUNDINGS
        || used.into_iter().any(|used| !used)
        || ledger.funded.contains(&false)
        || ledger.redeemed.contains(&0)
    {
        return None;
    }
    Some(Replay {
        mode,
        pools,
        assets: ledger.assets,
        closing: ledger.balances,
        redeemed: ledger.redeemed,
        positions,
        market: finish(market)?,
    })
}
