//! Real Fiber channels, a confirmed native pool and the maker's wallet rebalance.

use super::{
    backend::{point, prefixed, Backend},
    native_capacity::AmountMode,
    native_pool::{self, CKB},
    protocol,
    quote::{swap_exact_in, swap_exact_out, Direction},
    Options,
};
use anyhow::{ensure, Context, Result};
use cellscript_tools::ckb_devnet::CkbDevnet;
use ckb_types::{core::ScriptHashType, packed, prelude::*};
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(super) const CKB_REVISION: &str = "2592ddf0502cd4adfe886db893cccc866db3c60f";
const FIBER_REVISION: &str = "d9b6bbd74faf5b168244e3ddea5b6762a04e0a71";
const FILLS: u32 = 4;

pub(super) struct Runtime {
    checkout: PathBuf,
    binary: PathBuf,
    rfq: PathBuf,
}

impl Runtime {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let checkout = root.join("fiber");
        let head = Command::new("git").arg("-C").arg(&checkout).args(["rev-parse", "HEAD"]).output()?;
        ensure!(
            head.status.success() && String::from_utf8(head.stdout)?.trim() == FIBER_REVISION,
            "Fiber checkout must match the fixture's v0.10.1 pin"
        );
        let contracts =
            Command::new("git").arg("-C").arg(&checkout).args(["status", "--porcelain", "--", "tests/deploy/contracts"]).output()?;
        ensure!(contracts.status.success() && contracts.stdout.is_empty(), "Fiber fixture contracts differ from the pinned checkout");
        let binary = root.join("bin/fnn");
        let version = Command::new(&binary).arg("--version").output()?;
        ensure!(
            version.status.success() && String::from_utf8(version.stdout)?.starts_with("fnn Fiber v0.10.1 (d9b6bbd "),
            "Fiber binary does not match the fixture's v0.10.1 pin"
        );
        let rfq = root.join("bin/finance_rfq");
        ensure!(rfq.is_file(), "build finance_rfq and install it in the Fiber runtime directory");
        Ok(Self { checkout, binary, rfq })
    }

    pub(super) fn start_chain(&self, options: &Options, keys: Vec<u8>) -> Result<Backend> {
        let run_clock = Instant::now();
        let mut node = CkbDevnet::new(options.ckb_repo.clone(), options.ckb_bin.clone(), options.run.clone())?;
        let spec_path = node.ckb_dir.join("specs/integration.toml");
        let spec = fs::read_to_string(&spec_path)?;
        let marker = "[[genesis.system_cells]]\nfile = { file = \"cells/always_success\" }";
        ensure!(spec.matches(marker).count() == 1, "CKB template is missing the fixture mining cell");
        // Fiber's pinned dev chain reads these four slots before the miner code.
        let mut additions = String::new();
        for file in ["auth", "funding-lock", "commitment-lock", "simple_udt"] {
            fs::copy(self.checkout.join("tests/deploy/contracts").join(file), node.ckb_dir.join("specs/cells").join(file))?;
            additions.push_str(&format!("[[genesis.system_cells]]\nfile = {{ file = \"cells/{file}\" }}\ncreate_type_id = false\n"));
        }
        additions.push_str(marker);
        fs::write(&spec_path, spec.replacen("ckb_integration_test", "ckb_dev", 1).replace(marker, &additions))?;
        node.start_indexed()?;
        Backend::from_started(node, options.run.clone(), keys, options.artifact_assurance, ScriptHashType::Type, run_clock)
    }

    pub(super) fn run(&self, node: &mut Backend, root: &Path, cellc: &Path, elf_hashes: &mut BTreeMap<String, String>) -> Result<()> {
        let programs = protocol::Programs::compile(root, &node.run_dir, cellc, node, false)?;
        let deployed = [&programs.asset, &programs.reserve, &programs.pool, &programs.lp, &programs.minimum];
        for program in &deployed {
            elf_hashes.insert(program.name.clone(), prefixed(&ckb_hash::blake2b_256(program.code())));
        }
        let keys = [node.key_labels[0], node.key_labels[1]];
        let [mut maker, mut trader] = protocol::deploy_and_fund(node, &deployed, [(keys[0], 7), (keys[1], 4)])?;
        let asset = native_pool::fund_wallets(node, &programs.asset, &mut maker, &mut trader)?;
        let mut pool = native_pool::initialise(node, &programs, asset.clone(), &mut maker)?;
        let script = serde_json::to_value(ckb_jsonrpc_types::Script::from(asset.clone()))?;
        let asset_dep = serde_json::to_value(ckb_jsonrpc_types::OutPoint::from(node.code_points["asset"].clone()))?;
        let rpc = Client::builder().no_proxy().timeout(Duration::from_secs(5)).build()?;
        let [maker_peer, trader_peer] = [
            Peer::start(self, node, &rpc, maker.key, &script, &asset_dep)?,
            Peer::start(self, node, &rpc, trader.key, &script, &asset_dep)?,
        ];
        let maker_info = maker_peer.call("node_info", vec![])?;
        let trader_info = trader_peer.call("node_info", vec![])?;
        for (info, key) in [(&maker_info, maker.key), (&trader_info, trader.key)] {
            let lock = serde_json::to_value(ckb_jsonrpc_types::Script::from(node.owner(key)))?;
            ensure!(
                info["default_funding_lock_script"] == lock && info["chain_hash"] == node.genesis,
                "Fiber wallet or chain differs"
            );
        }
        trader_peer.call("connect_peer", vec![json!({"address":maker_info["addresses"][0]})])?;
        for _ in 0..80 {
            if trader_peer.call("node_info", vec![])?["peers_count"] == "0x1" {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let a = trader_peer.open(node, &maker_info["pubkey"], Value::Null, 1000 * CKB)?;
        let b = maker_peer.open(node, &trader_info["pubkey"], script.clone(), 20_000)?;
        let predecessors = pool.points.clone();
        let state = pool.state;
        pool.observe(node, &predecessors, state, 0)?;
        let tip = node.node.rpc("get_tip_header", vec![])?["hash"].clone();
        let quote = swap_exact_in(state, Direction::AForB, CKB, 990)?;
        let reference = json!({
            "reserve_shannons":state.reserve_a, "reserve_token_units":state.reserve_b, "total_lp":state.total_lp,
            "fee_bps":state.fee_bps, "token":script,
            "confirmed_pool":{"tip":tip,"out_points":predecessors.iter().cloned().map(ckb_jsonrpc_types::OutPoint::from).collect::<Vec<_>>()}
        });
        let reference_path = node.run_dir.join("fiber-reference.json");
        fs::write(&reference_path, serde_json::to_vec_pretty(&reference)?)?;
        let report = Command::new(&self.rfq)
            .args([
                "--trader-rpc",
                &trader_peer.endpoint,
                "--maker-rpc",
                &maker_peer.endpoint,
                "--ckb-rpc",
                &node.node.rpc_url,
                "--input-shannons",
                "100000000",
                "--minimum-token-units",
                "990",
                "--trades",
                &FILLS.to_string(),
            ])
            .arg("--reference")
            .arg(&reference_path)
            .output()?;
        fs::write(node.run_dir.join("fiber-rfq.log"), &report.stderr)?;
        ensure!(report.status.success(), "Fiber RFQ failed: {}", String::from_utf8_lossy(&report.stderr));
        fs::write(node.run_dir.join("fiber-rfq-report.json"), &report.stdout)?;
        let rfq: Value = serde_json::from_slice(&report.stdout)?;
        ensure!(
            rfq["genesis"] == node.genesis
                && rfq["tip"] == tip
                && rfq["confirmed_pool"] == reference["confirmed_pool"]
                && rfq["debit_shannons"] == json!(quote.amount_in)
                && rfq["credit_token_units"] == json!(quote.amount_out),
            "Fiber RFQ report differs from the confirmed pool quote"
        );
        let samples = rfq["samples"].as_array().context("Fiber RFQ samples missing")?;
        ensure!(samples.len() == FILLS as usize, "Fiber RFQ fill count differs");
        let before = number(&rfq["starting"]["maker"][1])?;
        let closing_balances = &samples.last().context("missing Fiber RFQ conclusion")?["balances"]["maker"];
        let after = number(&closing_balances[1])?;
        let sold = quote.amount_out * u128::from(FILLS);
        ensure!(before.checked_sub(after) == Some(sold), "maker's token inventory does not reconcile");
        let received = quote.amount_in * u128::from(FILLS);
        ensure!(
            number(&closing_balances[0])?.checked_sub(number(&rfq["starting"]["maker"][0])?) == Some(received),
            "maker's CKB inventory does not reconcile"
        );

        let owner = node.owner(maker.key);
        let native_close = maker_peer.close(node, &a, owner.clone(), Value::Null)?;
        let token_close = maker_peer.close(node, &b, owner, script)?;
        let fresh = protocol::deploy_and_fund(node, &[], [(maker.key, 1)])?;
        maker.funding = fresh.into_iter().next().context("maker fee funding missing")?.funding;
        let (before_rebalance_a, before_rebalance_b) = (native_close.0, token_close.0);
        maker.a = before_rebalance_a.clone();
        maker.b = before_rebalance_b.clone();
        let wallet_ckb = native_pool::wallet_principal(node, &maker.a)?;
        let token_capacity = node.live[&maker.b].0.capacity();
        ensure!(protocol::value(node, &maker.b)? == after, "the token closure did not return the maker's settled inventory");
        pool.observe(node, &predecessors, state, 0)?;
        let purchase = swap_exact_out(pool.state, Direction::AForB, sold, wallet_ckb)?;
        native_pool::trade(
            node,
            &programs,
            &mut pool,
            &mut maker,
            Direction::AForB,
            AmountMode::ExactOutput { output: sold, maximum_input: purchase.amount_in },
            Some("fiber-maker-inventory-rebalance"),
        )?;
        ensure!(
            protocol::value(node, &maker.b)? == before
                && native_pool::wallet_principal(node, &maker.a)? == wallet_ckb - purchase.amount_in
                && node.live[&maker.b].0.capacity() == token_capacity
                && pool.state == purchase.next,
            "wallet and pool reserves do not match the maker's rebalance"
        );
        node.records.push(json!({"case":"fiber-rfq-inventory-reconciled","status":"matched",
            "fiber_revision":FIBER_REVISION,"fiber_binary_hash":super::file_hash(&self.binary)?,
            "rfq_binary_hash":super::file_hash(&self.rfq)?,"rfq":rfq,"closures":[native_close.1,token_close.1],
            "sold_token_units":sold,"received_shannons":received,
            "rebalance_shannons":purchase.amount_in,"wallet_before":[prefixed(before_rebalance_a.as_slice()),prefixed(before_rebalance_b.as_slice())],
            "wallet_after":[prefixed(maker.a.as_slice()),prefixed(maker.b.as_slice())],
            "pool_after":pool.points.iter().map(|p| prefixed(p.as_slice())).collect::<Vec<_>>(),
            "pool_after_amounts":[pool.state.reserve_a,pool.state.reserve_b],
            "maker_token_wallet_capacity_shannons":u64::from(token_capacity),
            "token_inventory_before":before,"token_inventory_after":protocol::value(node,&maker.b)?}));
        Ok(())
    }
}

fn number(value: &Value) -> Result<u128> {
    Ok(u128::from(value.as_u64().context("missing fixture quantity")?))
}

struct Peer<'a> {
    rpc: &'a Client,
    endpoint: String,
    child: Child,
}

impl<'a> Peer<'a> {
    fn start(runtime: &Runtime, node: &Backend, rpc: &'a Client, key: u8, asset: &Value, dep: &Value) -> Result<Self> {
        let dir = node.run_dir.join(format!("fiber-peer-{key}"));
        fs::create_dir_all(dir.join("ckb"))?;
        fs::write(dir.join("ckb/key"), hex::encode([key; 32]))?;
        let rpc_socket = TcpListener::bind(("127.0.0.1", 0))?;
        let p2p_socket = TcpListener::bind(("127.0.0.1", 0))?;
        let rpc_address = rpc_socket.local_addr()?;
        let address = format!("/ip4/127.0.0.1/tcp/{}", p2p_socket.local_addr()?.port());
        let spec = node.node.ckb_dir.join("specs/integration.toml");
        let config = json!({
            "fiber":{"chain":spec, "listening_addr":address, "announced_addrs":[address], "announce_private_addr":true},
            "rpc":{"listening_addr":rpc_address.to_string(),"enabled_modules":["channel","payment","info","invoice","peer"]},
            "ckb":{"rpc_url":node.node.rpc_url,"tx_tracing_polling_interval_ms":300,
                "udt_whitelist":[{"name":"finance_asset","script":asset,"auto_accept_amount":1000,
                "cell_deps":[{"cell_dep":{"out_point":dep,"dep_type":"code"}}]}]},
            "services":["fiber","rpc","ckb"]
        });
        fs::write(dir.join("config.yml"), serde_json::to_vec_pretty(&config)?)?;
        let log = File::create(dir.join("fiber.log"))?;
        drop((rpc_socket, p2p_socket));
        let child = Command::new(&runtime.binary)
            .arg("-d")
            .arg(&dir)
            .env("FIBER_SECRET_KEY_PASSWORD", "private-finance-fixture")
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log))
            .spawn()?;
        let mut peer = Self { rpc, endpoint: format!("http://{rpc_address}"), child };
        for _ in 0..80 {
            if peer.call("node_info", vec![]).is_ok() {
                return Ok(peer);
            }
            ensure!(peer.child.try_wait()?.is_none(), "Fiber peer exited; see {}", dir.join("fiber.log").display());
            thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("Fiber peer RPC did not become ready");
    }

    fn call(&self, method: &str, params: Vec<Value>) -> Result<Value> {
        let response = self
            .rpc
            .post(&self.endpoint)
            .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
            .send()?
            .error_for_status()?
            .json::<Value>()?;
        ensure!(response.get("error").is_none(), "Fiber {method}: {}", response["error"]);
        response.get("result").cloned().context("Fiber reply omitted result")
    }

    fn wait_channel(&self, node: &Backend, select: impl Fn(&Value) -> bool) -> Result<Value> {
        for _ in 0..100 {
            let reply = self.call("list_channels", vec![json!({"include_closed":true})])?;
            let channels = reply["channels"].as_array().context("Fiber reply omitted channels")?;
            if let Some(channel) = channels.iter().find(|channel| select(channel)) {
                return Ok(channel.clone());
            }
            node.node.generate_block()?;
            thread::sleep(Duration::from_millis(100));
        }
        anyhow::bail!("Fiber channel did not reach the expected state");
    }

    fn open(&self, node: &Backend, peer: &Value, asset: Value, amount: u128) -> Result<Value> {
        let mut request = json!({"pubkey":peer,"funding_amount":format!("0x{amount:x}"),"public":false});
        if !asset.is_null() {
            request["funding_udt_type_script"] = asset.clone();
        }
        self.call("open_channel", vec![request])?;
        self.wait_channel(node, |channel| {
            channel["funding_udt_type_script"] == asset && channel["state"]["state_name"] == "ChannelReady"
        })
    }

    fn close(&self, node: &mut Backend, opened: &Value, owner: packed::Script, asset: Value) -> Result<(packed::OutPoint, Value)> {
        let lock = serde_json::to_value(ckb_jsonrpc_types::Script::from(owner))?;
        let identity = &opened["channel_id"];
        self.call("shutdown_channel", vec![json!({"channel_id":identity,"force":false,"close_script":lock,"fee_rate":"0x3e8"})])?;
        let closed =
            self.wait_channel(node, |channel| channel["channel_id"] == *identity && channel["state"]["state_name"] == "Closed")?;
        ensure!(
            closed["state"]["state_flags"].as_str().is_some_and(|flags| flags.eq_ignore_ascii_case("COOPERATIVE")),
            "Fiber closed without mutual settlement"
        );
        let hash = closed["shutdown_transaction_hash"].as_str().context("Fiber closure hash missing")?;
        let commitment = node.mine_until(hash)?;
        let transaction = node.node.rpc("get_transaction", vec![json!(hash)])?["transaction"].clone();
        let inputs = transaction["inputs"].as_array().context("Fiber closing inputs missing")?;
        let input: ckb_jsonrpc_types::OutPoint =
            serde_json::from_value(inputs.first().context("Fiber closure has no input")?["previous_output"].clone())?;
        ensure!(
            inputs.len() == 1 && opened["channel_outpoint"] == prefixed(packed::OutPoint::from(input).as_slice()),
            "Fiber closure does not spend its original funding OutPoint"
        );
        let outputs = transaction["outputs"].as_array().context("Fiber closing outputs missing")?;
        let mut matches = outputs.iter().enumerate().filter(|(_, output)| output["lock"] == lock && output["type"] == asset);
        let (index, _) = matches.next().context("Fiber closure has no maker wallet output")?;
        ensure!(matches.next().is_none(), "Fiber closure has ambiguous maker wallet outputs");
        let wallet = point(&json!({"tx_hash":hash,"index":index}))?;
        node.refresh(&wallet)?;
        let maker_out_point = prefixed(wallet.as_slice());
        Ok((
            wallet,
            json!({"channel":identity,"closed":closed,"transaction":transaction,"commitment":commitment,
            "maker_out_point":maker_out_point}),
        ))
    }
}

impl Drop for Peer<'_> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
