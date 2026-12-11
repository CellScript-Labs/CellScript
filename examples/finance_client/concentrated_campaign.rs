//! One generated plan and independent reference for local and pinned-node campaigns.

use super::{
    concentrated_settlement,
    concentrated_swaps::{price_at_tick, Amount, Direction, Request},
};
use anyhow::Context;
use serde::Serialize;
use serde_json::Value;
use std::{
    io::Write,
    path::Path,
    process::{Command as Process, Stdio},
};

pub const ORACLE: &str = include_str!("../../tests/support/finance_concentrated_campaign.mjs");
pub const REFERENCE_MATH: &str = include_str!("../../tests/support/finance_concentrated_reference_math.mjs");

pub const CYCLES: u64 = 10_000_000;
pub const TX_BYTES: usize = 12_288;
pub const WITNESS_BYTES: usize = 8_192;

#[derive(Clone, Copy, Serialize)]
pub struct Opening {
    pub owner: usize,
    pub bounds: [u64; 2],
    pub liquidity: u64,
}

const OPENINGS: [Opening; 4] = [
    Opening { owner: 0, bounds: [3976, 4156], liquidity: 48_000 },
    Opening { owner: 1, bounds: [4036, 4216], liquidity: 45_000 },
    Opening { owner: 0, bounds: [4156, 4336], liquidity: 50_500 },
    Opening { owner: 1, bounds: [4216, 4396], liquidity: 52_000 },
];

#[derive(Clone, Copy, Serialize)]
pub struct Swap {
    pub position: usize,
    pub left: bool,
    pub exact_input: bool,
    pub amount: u64,
    pub cap: u64,
    pub limit: u64,
    pub withdraw: u64,
    pub deposit: u64,
}

impl Swap {
    pub fn request(self) -> Request {
        let amount = if self.exact_input {
            Amount::ExactInput { gross: self.amount, minimum_output: self.cap }
        } else {
            Amount::ExactOutput { output: self.amount, maximum_input: self.cap }
        };
        Request {
            direction: if self.left { Direction::AToB } else { Direction::BToA },
            amount,
            price_limit: price_at_tick(self.limit).unwrap(),
            fee_bps: 30,
            step_limit: concentrated_settlement::STEPS,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Command {
    Swap(Swap),
    Donate { amounts: [u64; 2] },
    Collect { position: usize },
}

#[derive(Serialize)]
pub struct Plan {
    pub seed: u64,
    pub openings: [Opening; 4],
    pub commands: Vec<Command>,
}

pub fn plan(seed: u64) -> Plan {
    let mut word = seed;
    let mut draw = |bound| {
        word = word.wrapping_add(0x9e3779b97f4a7c15);
        let bits = (word ^ (word >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        let bits = (bits ^ (bits >> 27)).wrapping_mul(0x94d049bb133111eb);
        (bits ^ (bits >> 31)) % bound
    };
    let mut commands = Vec::new();
    for round in 0..6 {
        let first = draw(4) as usize;
        let lower = 3998 + draw(24);
        let upper = 4270 + draw(32);
        for (index, (left, exact_input)) in [(false, true), (true, false), (true, true), (false, false)].into_iter().enumerate() {
            let position = (first + round + index) % OPENINGS.len();
            let (amount, cap) = if exact_input { (12_000 + draw(2_000), 1) } else { (1_380 + draw(210), 4_000) };
            let withdraw = if (round + index) % 2 == 0 { 75 + draw(200) } else { 0 };
            let deposit = 150 + draw(200);
            let limit = if left { lower } else { upper };
            commands.push(Command::Swap(Swap { position, left, exact_input, amount, cap, limit, withdraw, deposit }));
            if index == 0 {
                commands.push(Command::Donate { amounts: [100 + draw(500), 150 + draw(500)] });
            }
        }
    }
    for position in 0..OPENINGS.len() {
        commands.push(Command::Collect { position });
    }
    Plan { seed, openings: OPENINGS, commands }
}

pub fn independent(root: &Path, plan: &Plan) -> anyhow::Result<Value> {
    let support = root.join("tests/support");
    let script = support.join("finance_concentrated_campaign.mjs");
    anyhow::ensure!(
        std::fs::read(&script)? == ORACLE.as_bytes()
            && std::fs::read(support.join("finance_concentrated_reference_math.mjs"))? == REFERENCE_MATH.as_bytes(),
        "concentrated campaign model differs from the compiled application"
    );
    let mut model = Process::new("node").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    model.stdin.take().context("concentrated campaign model stdin")?.write_all(&serde_json::to_vec(plan)?)?;
    let result = model.wait_with_output()?;
    anyhow::ensure!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    Ok(serde_json::from_slice(&result.stdout)?)
}
