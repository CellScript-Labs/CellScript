//! A private-node experiment using two existing Fiber channels.

#[allow(dead_code)]
#[path = "../../../examples/finance_client/quote.rs"]
mod quote;

use anyhow::{ensure, Context, Result};
use cellscript_fiber_adapter::{FiberRpcClient, ScriptIdentity};
use clap::Parser;
use quote::{swap_exact_in, Direction, PoolState};
use reqwest::blocking::Client;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

#[derive(Parser)]
struct Args {
    #[arg(long)]
    trader_rpc: String,
    #[arg(long)]
    maker_rpc: String,
    #[arg(long)]
    ckb_rpc: String,
    /// Local AMM reference quantities and the exact token Type Script.
    #[arg(long)]
    reference: PathBuf,
    #[arg(long)]
    input_shannons: u128,
    #[arg(long)]
    minimum_token_units: u128,
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=32))]
    trades: u32,
}

#[derive(Deserialize)]
struct Reference {
    reserve_shannons: u128,
    reserve_token_units: u128,
    total_lp: u128,
    fee_bps: u64,
    token: ScriptIdentity,
    confirmed_pool: Option<ConfirmedPool>,
}

#[derive(Deserialize, Serialize)]
struct ConfirmedPool {
    tip: String,
    out_points: [Value; 3],
}

impl ConfirmedPool {
    fn check(&self, ckb: &Rpc<'_>, tip: &Value) -> Result<()> {
        ensure!(tip["hash"] == self.tip, "the confirmed pool quote uses a different tip");
        for point in &self.out_points {
            let cell = ckb.call("get_live_cell", vec![point.clone(), json!(false)])?;
            ensure!(cell["status"] == "live", "pool quote predecessor is no longer live: {point}");
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
struct Balances {
    trader: [u128; 2],
    maker: [u128; 2],
}

struct Rpc<'a> {
    client: &'a Client,
    endpoint: FiberRpcClient,
}

impl Rpc<'_> {
    fn call(&self, method: &str, params: Vec<Value>) -> Result<Value> {
        let response = self
            .client
            .post(self.endpoint.url())
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()?
            .error_for_status()?
            .json::<Value>()?;
        ensure!(response.get("error").is_none(), "{method} failed: {}", response["error"]);
        response.get("result").cloned().with_context(|| format!("{method} omitted its result"))
    }

    fn call_with(&self, method: &str, args: Value) -> Result<Value> {
        self.call(method, vec![args])
    }

    fn channels(&self, peer_key: &str, token: &Value) -> Result<[u128; 2]> {
        let response = self.call_with("list_channels", json!({"pubkey":peer_key}))?;
        let channels = response["channels"].as_array().context("list_channels omitted channels")?;
        let balance = |asset: &Value| {
            let mut matching = channels
                .iter()
                .filter(|channel| channel["state"]["state_name"] == "ChannelReady" && &channel["funding_udt_type_script"] == asset);
            let channel = matching.next().context("a required channel is unavailable")?;
            ensure!(matching.next().is_none(), "multiple channels match the same asset");
            let amount = channel["local_balance"].as_str().context("channel omitted the local balance")?;
            Ok(u128::from_str_radix(amount.trim_start_matches("0x"), 16)?)
        };
        Ok([balance(&Value::Null)?, balance(token)?])
    }

    fn invoice(&self, hash: &str, amount: u128, asset: &Value, delta: u64) -> Result<String> {
        let mut arguments = json!({"payment_hash":hash,"currency":"Fibd","hash_algorithm":"sha256",
            "expiry":"0x258","final_expiry_delta":format!("0x{delta:x}"),"amount":format!("0x{amount:x}")});
        if !asset.is_null() {
            arguments["udt_type_script"] = asset.clone();
        }
        self.call_with("new_invoice", arguments)?["invoice_address"]
            .as_str()
            .map(str::to_owned)
            .context("new_invoice omitted the invoice address")
    }

    fn send(&self, invoice: &str) -> Result<()> {
        self.call_with("send_payment", json!({"invoice":invoice}))?;
        Ok(())
    }

    fn status(&self, method: &str, hash: &str, expected: &str) -> Result<Value> {
        wait_for(method, || {
            let result = self.call_with(method, json!({"payment_hash":hash}))?;
            if result["status"] == expected {
                return Ok(Some(result));
            }
            ensure!(result["status"] != "Failed", "{method} failed: {}", result["failed_error"]);
            Ok(None)
        })
    }

    fn settle(&self, hash: &str, preimage: &str) -> Result<()> {
        self.call_with("settle_invoice", json!({"payment_hash":hash,"payment_preimage":preimage}))?;
        Ok(())
    }
}

fn wait_for<T>(description: &str, mut check: impl FnMut() -> Result<Option<T>>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Some(result) = check()? {
            return Ok(result);
        }
        ensure!(Instant::now() < deadline, "timed out waiting for {description}");
        thread::sleep(Duration::from_millis(25));
    }
}

fn new_payment() -> Result<(String, String)> {
    let mut preimage = [0u8; 32];
    SystemRandom::new().fill(&mut preimage).map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    Ok((format!("0x{}", hex::encode(digest::digest(&digest::SHA256, &preimage))), format!("0x{}", hex::encode(preimage))))
}

fn main() -> Result<()> {
    let args = Args::parse();
    let reference: Reference = serde_json::from_slice(&fs::read(args.reference)?)?;
    let token = serde_json::to_value(reference.token.canonicalized()?)?;
    let pool = PoolState {
        reserve_a: reference.reserve_shannons,
        reserve_b: reference.reserve_token_units,
        total_lp: reference.total_lp,
        fee_bps: reference.fee_bps,
    };
    let quote = swap_exact_in(pool, Direction::AForB, args.input_shannons, args.minimum_token_units)?;

    let client = Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(5)).build()?;
    let rpc = |url| Ok::<_, anyhow::Error>(Rpc { client: &client, endpoint: FiberRpcClient::trusted_local(url)? });
    let [trader, maker, ckb] = [rpc(args.trader_rpc)?, rpc(args.maker_rpc)?, rpc(args.ckb_rpc)?];
    let [trader_info, maker_info] = [trader.endpoint.node_info()?, maker.endpoint.node_info()?];
    let genesis = ckb.call("get_block_hash", vec![json!("0x0")])?;
    let network = ckb.call("get_consensus", vec![])?;
    ensure!(network["id"] == "ckb_dev", "this example uses the private Fiber dev chain");
    ensure!(genesis == trader_info.chain_hash && genesis == maker_info.chain_hash, "nodes use different CKB genesis hashes");
    ensure!(trader_info.pubkey != maker_info.pubkey, "two distinct Fiber nodes are required");
    let balances = || {
        Ok::<_, anyhow::Error>(Balances {
            trader: trader.channels(&maker_info.pubkey, &token)?,
            maker: maker.channels(&trader_info.pubkey, &token)?,
        })
    };
    let starting = balances()?;
    let count = u128::from(args.trades);
    ensure!(
        starting.trader[0] >= quote.amount_in * count && starting.maker[1] >= quote.amount_out * count,
        "the selected channels cannot cover the requested repetitions"
    );
    ensure!(
        starting.trader[1].checked_add(quote.amount_out * count).is_some()
            && starting.maker[0].checked_add(quote.amount_in * count).is_some(),
        "the receiving balances exceed the representable domain"
    );
    let tip_before = ckb.call("get_tip_header", vec![])?;
    if let Some(pool) = &reference.confirmed_pool {
        pool.check(&ckb, &tip_before)?;
    }

    let (cancelled_hash, _) = new_payment()?;
    let cancelled = maker.invoice(&cancelled_hash, quote.amount_in, &Value::Null, 14_400_000)?;
    trader.send(&cancelled)?;
    maker.status("get_invoice", &cancelled_hash, "Received")?;
    maker.call_with("cancel_invoice", json!({"payment_hash":cancelled_hash}))?;
    trader.status("get_payment", &cancelled_hash, "Failed")?;
    wait_for("balances after invoice cancellation", || {
        let current = balances()?;
        Ok((current == starting).then_some(current))
    })?;

    let mut samples = Vec::new();
    let mut expected = starting.clone();
    for _ in 0..args.trades {
        let (hash, preimage) = new_payment()?;
        let debit = maker.invoice(&hash, quote.amount_in, &Value::Null, 14_400_000)?;
        let credit = trader.invoice(&hash, quote.amount_out, &token, 10_800_000)?;
        let started = Instant::now();
        trader.send(&debit)?;
        maker.status("get_invoice", &hash, "Received")?;
        maker.send(&credit)?;
        trader.status("get_invoice", &hash, "Received")?;
        trader.settle(&hash, &preimage)?;
        let maker_payment = maker.status("get_payment", &hash, "Success")?;
        let learned = maker_payment["payment_preimage"].as_str().context("maker did not receive the settled preimage")?;
        ensure!(learned == preimage, "the two payments disclosed different preimages");
        maker.settle(&hash, learned)?;
        let trader_payment = trader.status("get_payment", &hash, "Success")?;
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        maker.status("get_invoice", &hash, "Paid")?;
        trader.status("get_invoice", &hash, "Paid")?;
        expected.trader[0] -= quote.amount_in;
        expected.trader[1] += quote.amount_out;
        expected.maker[0] += quote.amount_in;
        expected.maker[1] -= quote.amount_out;
        let observed = wait_for("both peers' channel balances", || {
            let current = balances()?;
            Ok((current == expected).then_some(current))
        })?;
        samples.push(json!({"payment_hash":hash,"settlement_ms":elapsed_ms,
            "routing_fees":[trader_payment["fee"],maker_payment["fee"]],"balances":observed}));
    }

    let tip_after = ckb.call("get_tip_header", vec![])?;
    ensure!(tip_before["hash"] == tip_after["hash"], "CKB tip changed during the measured off-chain run");
    if let Some(pool) = &reference.confirmed_pool {
        pool.check(&ckb, &tip_after)?;
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "genesis":genesis,"tip":tip_after["hash"],"fiber_nodes":[trader_info,maker_info],
            "token":token,"debit_shannons":quote.amount_in,"credit_token_units":quote.amount_out,
            "reference_reserves":[pool.reserve_a,pool.reserve_b],"reference_fee_bps":pool.fee_bps,
            "confirmed_pool": reference.confirmed_pool,
            "starting":starting,"cancelled_payment_hash":cancelled_hash,"samples":samples,
        }))?
    );
    Ok(())
}
