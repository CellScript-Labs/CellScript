use super::*;
use crate::temporal::committed_header;
use cellscript::runtime_errors::CellScriptRuntimeError;
use ckb_types::core::HeaderView;
use std::collections::BTreeMap;

const AMOUNTS: [u64; 2] = [1, 2];
const PAGE_OUTPUT: usize = 6;
const Q32: u128 = 1 << 32;

#[derive(Clone, Copy, Default)]
struct Sample {
    revision: u64,
    block: u64,
    timestamp: u64,
    price: u64,
    tick: u64,
    liquidity: u64,
    cumulative_price: u128,
    cumulative_tick: u128,
    cumulative_liquidity: u128,
    active_millis: u64,
}

impl Sample {
    fn for_donation(state: PoolBalances, header: &HeaderView, start: u64) -> Result<Self> {
        // The fixture changes neither the price nor the active range during
        // donations. Integrate that constant curve directly from the origin.
        let price = u64::try_from(state.price.checked_mul(state.price).context("fixture price overflow")? / Q32)?;
        let liquidity = state.liquidity;
        ensure!(liquidity > 0, "observation fixture lost its active range");
        let duration = header.timestamp().checked_sub(start).context("creation clock went backward")?;
        Ok(Self {
            revision: state.revision,
            block: header.number(),
            timestamp: header.timestamp(),
            price,
            tick: state.tick,
            liquidity,
            cumulative_price: u128::from(price) * u128::from(duration),
            cumulative_tick: u128::from(state.tick) * u128::from(duration),
            cumulative_liquidity: u128::from(liquidity) * u128::from(duration),
            active_millis: duration,
        })
    }

    fn encode(self) -> Vec<u8> {
        let mut bytes = [self.revision, self.block, self.timestamp, self.price, self.tick, self.liquidity]
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .collect::<Vec<_>>();
        bytes.extend([self.cumulative_price, self.cumulative_tick, self.cumulative_liquidity].into_iter().flat_map(u128::to_le_bytes));
        bytes.extend(self.active_millis.to_le_bytes());
        bytes
    }
}

struct Page {
    script: packed::Script,
    pool: [u8; 32],
    state_lock: [u8; 32],
    count: u64,
    samples: [Sample; 3],
    point: Option<packed::OutPoint>,
}

impl Page {
    fn record(&mut self, sample: Sample) {
        if self.count == 0 {
            self.samples = [sample; 3];
        } else {
            self.samples.rotate_left(1);
            self.samples[2] = sample;
        }
        self.count = (self.count + 1).min(3);
    }

    fn data(&self, program: &Program, header: &packed::Byte32) -> Result<Vec<u8>> {
        program.data(
            "Page",
            &[
                ("pool", self.pool.to_vec()),
                ("state_lock", self.state_lock.to_vec()),
                ("head_header", header.as_slice().to_vec()),
                ("count", self.count.to_le_bytes().to_vec()),
                ("samples", self.samples.into_iter().flat_map(Sample::encode).collect()),
            ],
        )
    }
}

struct Donation {
    inputs: Vec<packed::OutPoint>,
    outputs: Vec<Cell>,
    witness: packed::WitnessArgs,
    next: PoolBalances,
}

impl Donation {
    fn prepare(node: &Backend, programs: &Programs, pool: &Pool, state: &LivePosition, owner: &mut Wallet) -> Result<Self> {
        let current = state.balances;
        let quote = quote_donation(current.growth, current.liquidity, AMOUNTS).context("active observation donation")?;
        let next = PoolBalances {
            growth: quote.growth,
            position_fees: std::array::from_fn(|i| current.position_fees[i] + u128::from(quote.position_inventory[i])),
            revision: current.revision + 1,
            ..current
        };
        let mut outputs = pool_cells(programs, pool, next)?;
        for (asset, donation) in AMOUNTS.into_iter().enumerate() {
            let balance = value(node, &state.funding_cells[asset])?;
            let left = balance.checked_sub(u128::from(donation)).context("observation donor balance")?;
            outputs.push(token_cell(&programs.asset, node, &pool.key.assets[asset], owner.key, left)?);
        }
        outputs.push(cell(node.owner(owner.key), None, vec![]));
        let mut inputs = state.cells[..3].to_vec();
        inputs.extend(state.funding_cells.iter().cloned());
        inputs.push(owner.funding()?);
        let witness = programs.pool.witness(&[Arg::U64(0), Arg::U64(0)])?;
        Ok(Self { inputs, outputs, witness, next })
    }

    fn build(&self, node: &Backend, observation: Option<(&Page, &Program, &packed::Byte32)>) -> Result<TransactionView> {
        let mut inputs = self.inputs.clone();
        let mut outputs = self.outputs.clone();
        let mut witnesses = vec![self.witness.clone()];
        let header_deps = if let Some((page, program, header)) = observation {
            ensure!(outputs.len() == PAGE_OUTPUT, "unexpected page output index");
            if let Some(prev) = &page.point {
                ensure!(inputs.len() == PAGE_OUTPUT, "unexpected page input index");
                inputs.push(prev.clone());
            }
            outputs.push(cell(self.outputs[5].0.lock(), Some(page.script.clone()), page.data(program, header)?));
            witnesses.resize(PAGE_OUTPUT, packed::WitnessArgs::default());
            witnesses.push(program.witness(&[
                Arg::U64(0),
                Arg::U64(0),
                Arg::U64(PAGE_OUTPUT as u64),
                Arg::U64(PAGE_OUTPUT as u64),
                Arg::U64(0),
            ])?);
            vec![header.clone()]
        } else {
            vec![]
        };
        node.build_with_header_deps(&inputs, outputs, 5, witnesses, &header_deps)
    }

    fn apply(self, state: &mut LivePosition, outputs: &[packed::OutPoint]) {
        state.cells[..3].clone_from_slice(&outputs[..3]);
        state.funding_cells = [outputs[3].clone(), outputs[4].clone()];
        state.balances = self.next;
    }
}

fn origin(program: &Program, pool: [u8; 32], first: &packed::OutPoint) -> packed::Script {
    let mut origin = 0u64.to_le_bytes().to_vec();
    origin.extend_from_slice(first.as_slice());
    origin.extend_from_slice(&(PAGE_OUTPUT as u64).to_le_bytes());
    origin.extend_from_slice(&pool);
    program.script(&ckb_hash::blake2b_256(origin))
}

pub(crate) fn run(node: &mut Backend, programs: &Programs, cellc: &Path, elfs: &mut BTreeMap<String, String>) -> Result<Value> {
    let program = Program::compile_entry(
        &node.run_dir.join("packages/finance/price-observation"),
        "price-observation",
        EntrySelection::Artifact("page".into()),
        cellc,
        node,
        &node.run_dir.join("artifacts"),
    )?;
    elfs.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
    let mut deployment = programs.all();
    deployment.push(&program);
    let [mut owner, mut issuer] = deploy_and_fund(node, &deployment[..6], [(node.key_labels[0], 12), (node.key_labels[1], 2)])?;
    deploy_code(node, &deployment[6..], "observation-page-and-optional-funding-code-deployment")?;
    let pool = genesis(node, programs, &mut owner, &mut issuer, 0, 30, 60)?;
    let initial = [
        pool.state.clone(),
        packed::OutPoint::new(pool.state.tx_hash(), 1),
        packed::OutPoint::new(pool.state.tx_hash(), 2),
        pool.assets[0].clone(),
        pool.assets[1].clone(),
    ];
    let layout = fixed_cell_contracts(&programs.pool.metadata)?.remove("PoolState").context("missing PoolState layout")?;
    let mut state = open_position(node, programs, &pool, &mut owner, &initial, &layout, "observation-fund-position")?;
    let pool_hash = script_hash(&pool.identity);
    let mut page = Page {
        script: origin(&program, pool_hash, &state.cells[0]),
        pool: pool_hash,
        state_lock: script_hash(&node.refresh(&state.cells[0])?.0.lock()),
        count: 0,
        samples: [Sample::default(); 3],
        point: None,
    };
    let start = committed_header(node, &state.cells[0].tx_hash())?.timestamp();
    let budget = CommitBudget { cycles: 5_000_000, transaction_bytes: 6144, witness_bytes: 1024 };
    let assertion = CellScriptRuntimeError::AssertionFailed as i64;
    let mut observations = Vec::new();
    for index in 0..4 {
        let header = committed_header(node, &state.cells[0].tx_hash())?;
        page.record(Sample::for_donation(state.balances, &header, start)?);
        let donation = Donation::prepare(node, programs, &pool, &state, &mut owner)?;
        if index == 0 {
            let foreign: packed::Byte32 = packed::Byte32::from_slice(&pool.creation_block.hash)?;
            let candidate = donation
                .build(node, Some((&page, &program, &foreign)))?
                .as_advanced_builder()
                .set_header_deps(vec![foreign, header.hash()])
                .build();
            node.reject(&candidate, &program, "observation-unrelated-creation-header", assertion)?;
        } else if index == 2 {
            page.samples[2].cumulative_price += 1;
            let candidate = donation.build(node, Some((&page, &program, &header.hash())))?;
            node.reject(&candidate, &program, "observation-changed-integral", assertion)?;
            page.samples[2].cumulative_price -= 1;
        }
        let tx = donation.build(node, Some((&page, &program, &header.hash())))?;
        let (signed, evidence) = submit_programs(node, &deployment, &tx, &budget)?;
        let outputs = node.complete_submitted(&signed, "observation-append", evidence)?;
        let observed = node.refresh(&outputs[PAGE_OUTPUT])?;
        let data = page.data(&program, &header.hash())?;
        ensure!(
            observed.0.type_().to_opt() == Some(page.script.clone()) && observed.1.as_ref() == data,
            "node page differs from the expected state"
        );
        observations.push(json!({ "header": prefixed(header.hash().as_slice()), "height": header.number(),
            "timestamp_millis": header.timestamp(), "revision": page.samples[2].revision, "page_data": prefixed(&data),
            "page_out_point": prefixed(outputs[PAGE_OUTPUT].as_slice()), "count": page.count }));
        page.point = Some(outputs[PAGE_OUTPUT].clone());
        donation.apply(&mut state, &outputs);
    }
    let donation = Donation::prepare(node, programs, &pool, &state, &mut owner)?;
    let (signed, evidence) = submit_programs(node, &deployment, &donation.build(node, None)?, &budget)?;
    let outputs = node.complete_submitted(&signed, "observation-pool-only-transition", evidence)?;
    donation.apply(&mut state, &outputs);
    let header = committed_header(node, &state.cells[0].tx_hash())?;
    page.record(Sample::for_donation(state.balances, &header, start)?);
    let donation = Donation::prepare(node, programs, &pool, &state, &mut owner)?;
    let skip = donation.build(node, Some((&page, &program, &header.hash())))?;
    node.reject(&skip, &program, "observation-skipped-revision", assertion)?;
    Ok(json!({ "observation_page": observations, "page_type": prefixed(page.script.calc_script_hash().as_slice()),
        "pool_type": prefixed(&pool_hash), "remaining_cell": prefixed(page.point.context("missing final page")?.as_slice()) }))
}
