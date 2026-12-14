// SPDX-License-Identifier: MIT
//! Disposable integration node shared by registry deployment and signed wallet tests.

// Devnet always_success lock (deployed with hash_type: "data" in integration template)
pub(crate) const ALWAYS_SUCCESS_CODE_HASH: &str = "0x28e83a1277d48add8e72fadaa9248559e1b632bab2bd60b27955ebc4c03800a5";
pub(crate) const ALWAYS_SUCCESS_HASH_TYPE: &str = "data";

// ── Devnet lifecycle helpers ──

pub(crate) struct CkbDevnet {
    _ckb_dir: tempfile::TempDir,
    pub(crate) rpc_url: String,
    ckb_pid: std::process::Child,
}

impl CkbDevnet {
    /// Launch a CKB integration devnet from the parent `ckb` repository.
    pub(crate) fn launch() -> Self {
        let ckb_repo = Self::find_ckb_repo();
        let ckb_bin = Self::resolve_ckb_bin(&ckb_repo);
        // The two tests can launch concurrently. Keep both reservations
        // until this node's configuration is complete.
        let rpc = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let p2p = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let rpc_port = rpc.local_addr().unwrap().port();
        let p2p_port = p2p.local_addr().unwrap().port();
        let rpc_url = format!("http://127.0.0.1:{}", rpc_port);

        // Copy template into temp dir
        let ckb_dir = tempfile::tempdir().unwrap();
        let template = ckb_repo.join("test/template");
        Self::copy_dir_recursive(&template, ckb_dir.path());

        // Patch ports in ckb.toml
        Self::patch_ckb_toml(ckb_dir.path(), rpc_port, p2p_port);

        // Start CKB node (log to file for diagnostics)
        let ckb_log_path = ckb_dir.path().join("ckb.log");
        let ckb_log_file = std::fs::File::create(&ckb_log_path).expect("create ckb.log");
        drop((rpc, p2p));
        let ckb_pid = std::process::Command::new(&ckb_bin)
            .args(["-C", &ckb_dir.path().to_string_lossy(), "run", "--ba-advanced"])
            .stdout(ckb_log_file.try_clone().expect("clone stdout"))
            .stderr(ckb_log_file)
            .spawn()
            .expect("failed to start ckb");

        let mut node = Self { _ckb_dir: ckb_dir, rpc_url, ckb_pid };
        // Wait for RPC to become ready
        let mut ready = false;
        for _ in 0..120 {
            let body = serde_json::json!({
                "id": 1,
                "jsonrpc": "2.0",
                "method": "get_tip_header",
                "params": serde_json::Value::Array(vec![]),
            });
            if let Ok(output) = std::process::Command::new("curl")
                .args(["-s", "-H", "Content-Type: application/json", "-d", &body.to_string(), &node.rpc_url])
                .output()
                && let Ok(response) = serde_json::from_slice::<serde_json::Value>(&output.stdout)
                && response.get("result").is_some()
                && response.get("error").is_none()
            {
                ready = true;
                break;
            }
            if let Ok(Some(status)) = node.ckb_pid.try_wait() {
                let log_content = std::fs::read_to_string(&ckb_log_path).unwrap_or_default();
                panic!(
                    "CKB process exited before RPC became ready: {:?}\nLog:\n{}",
                    status,
                    &log_content[log_content.len().saturating_sub(2000)..]
                );
            }
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
        assert!(ready, "CKB RPC did not become ready at {}\nCheck ckb.log in temp dir", node.rpc_url);

        for _ in 0..8 {
            node.generate_block();
        }
        node
    }

    pub(crate) fn find_ckb_repo() -> std::path::PathBuf {
        let repo_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let parent = repo_root.parent().unwrap();
        let candidate = std::env::var_os("CELLSCRIPT_CKB_REPO").map(std::path::PathBuf::from).unwrap_or_else(|| parent.join("ckb"));
        if candidate.is_dir() && candidate.join("test/template/ckb.toml").exists() {
            return candidate;
        }
        panic!("CKB repo not found at {}. Clone ckb to ../ckb first.", candidate.display());
    }

    pub(crate) fn resolve_ckb_bin(ckb_repo: &std::path::Path) -> std::path::PathBuf {
        if let Some(bin) = std::env::var_os("CKB_BIN") {
            return bin.into();
        }
        for candidate in [ckb_repo.join("target/debug/ckb"), ckb_repo.join("target/release/ckb")] {
            if candidate.exists() {
                return candidate;
            }
        }
        panic!("No ckb binary found in {}; run `cargo build --bin ckb` in the ckb repo.", ckb_repo.display());
    }

    fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) {
        std::fs::create_dir_all(dst).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let src_path = entry.path();
            let dst_path = dst.join(entry.file_name());
            if src_path.is_dir() {
                Self::copy_dir_recursive(&src_path, &dst_path);
            } else {
                std::fs::copy(&src_path, &dst_path).unwrap();
            }
        }
    }

    fn patch_ckb_toml(ckb_dir: &std::path::Path, rpc_port: u16, p2p_port: u16) {
        let toml_path = ckb_dir.join("ckb.toml");
        let content = std::fs::read_to_string(&toml_path).unwrap();
        // Patch RPC port
        let re_rpc = regex::Regex::new(r#"listen_address = "127\.0\.0\.1:\d+""#).unwrap();
        let content = re_rpc.replace(&content, &format!("listen_address = \"127.0.0.1:{}\"", rpc_port)).to_string();
        // Patch P2P port
        let re_p2p = regex::Regex::new(r#"listen_addresses = \["/ip4/0\.0\.0\.0/tcp/\d+"\]"#).unwrap();
        let content = re_p2p.replace(&content, &format!("listen_addresses = [\"/ip4/127.0.0.1/tcp/{}\"]", p2p_port)).to_string();
        std::fs::write(&toml_path, content).unwrap();
    }

    // ── RPC helpers ──

    fn rpc(&self, method: &str, params: serde_json::Value) -> serde_json::Value {
        let body = serde_json::json!({
            "id": 42,
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        // A deployment can exceed the platform limit for a single argument.
        let mut curl = std::process::Command::new("curl")
            .args(["-s", "-H", "Content-Type: application/json", "--data-binary", "@-", &self.rpc_url])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("start curl");
        serde_json::to_writer(curl.stdin.take().unwrap(), &body).unwrap();
        let output = curl.wait_with_output().expect("curl failed");
        assert!(output.status.success(), "RPC {method}: {}", output.status);
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| {
            panic!("RPC {} returned non-JSON: {}", method, String::from_utf8_lossy(&output.stdout));
        });
        if let Some(error) = response.get("error") {
            panic!("RPC {} returned error: {}", method, error);
        }
        response["result"].clone()
    }

    pub(crate) fn generate_block(&self) -> serde_json::Value {
        self.rpc("generate_block", serde_json::json!([]))
    }

    pub(crate) fn tip_block_number(&self) -> u64 {
        let result = self.rpc("get_tip_block_number", serde_json::json!([]));
        let hex_str = result.as_str().unwrap();
        u64::from_str_radix(hex_str.trim_start_matches("0x"), 16).unwrap()
    }

    fn send_transaction(&self, tx: &serde_json::Value) -> String {
        let result = self.rpc("send_test_transaction", serde_json::json!([tx, "passthrough"]));
        result.as_str().unwrap().to_string()
    }

    fn get_transaction(&self, tx_hash: &str) -> serde_json::Value {
        self.rpc("get_transaction", serde_json::json!([tx_hash]))
    }

    pub(crate) fn get_live_cell(&self, tx_hash: &str, index: u32) -> serde_json::Value {
        self.rpc("get_live_cell", serde_json::json!([{ "tx_hash": tx_hash, "index": format!("0x{:x}", index) }, true]))
    }

    /// Submit a transaction and wait for it to be committed by generating blocks.
    pub(crate) fn submit_and_commit(&self, tx: &serde_json::Value, label: &str) -> String {
        let tx_hash = self.send_transaction(tx);
        self.mine_until_committed(&tx_hash, label);
        tx_hash
    }

    pub(crate) fn mine_until_committed(&self, tx_hash: &str, label: &str) {
        for _ in 0..64 {
            let status = self.get_transaction(tx_hash);
            let tx_status = status["tx_status"]["status"].as_str().unwrap_or("unknown");
            if tx_status == "committed" {
                return;
            }
            if tx_status == "rejected" {
                panic!("{} was rejected: {}", label, status["tx_status"]);
            }
            self.generate_block();
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        panic!("{} was not committed after 64 blocks", label);
    }

    /// Collect enough capacity for deploying `artifact_size` bytes.
    /// Generates blocks, collects cellbase outputs, then merges them into a single
    /// cell via a consolidation transaction. Returns (tx_hash, index, capacity_hex)
    /// of the merged cell.
    pub(crate) fn collect_capacity(&self, artifact_size: usize) -> (String, u32, String) {
        // Each CKB byte costs 100M shannons. Occupied capacity for the code cell is roughly:
        // (header_size + artifact_size + 8) * 100M where header ≈ 93 bytes
        let needed_shannons = (93 + artifact_size + 8) as u64 * 100_000_000;
        // Add margin for change cell and fees
        let target_shannons = needed_shannons + 200_000_000_000; // extra 2,000 CKB

        let mut inputs: Vec<serde_json::Value> = Vec::new();
        let mut total_capacity: u64 = 0;

        // Generate blocks and collect cellbase outputs until we have enough
        for _ in 0..100 {
            if total_capacity >= target_shannons {
                break;
            }
            let block_hash = self.generate_block().as_str().unwrap().to_string();
            let block = self.rpc("get_block", serde_json::json!([block_hash]));
            let cellbase = &block["transactions"][0];
            let cb_tx_hash = cellbase["hash"].as_str().unwrap().to_string();
            let outputs = cellbase["outputs"].as_array().unwrap();
            for (index, output) in outputs.iter().enumerate() {
                let cap_hex = output["capacity"].as_str().unwrap();
                let cap = u64::from_str_radix(cap_hex.trim_start_matches("0x"), 16).unwrap();
                if cap > 0 {
                    // Wait for it to be live
                    for _ in 0..20 {
                        let live = self.get_live_cell(&cb_tx_hash, index as u32);
                        if live["status"].as_str() == Some("live") {
                            inputs.push(serde_json::json!({
                                "previous_output": { "tx_hash": cb_tx_hash, "index": format!("0x{:x}", index) },
                                "since": "0x0",
                            }));
                            total_capacity += cap;
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                }
            }
        }

        assert!(total_capacity >= target_shannons, "insufficient cellbase capacity after 100 blocks");
        if inputs.len() == 1 {
            // Only one input, return it directly
            let first = &inputs[0];
            let tx_hash = first["previous_output"]["tx_hash"].as_str().unwrap().to_string();
            let index = u32::from_str_radix(first["previous_output"]["index"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
            let live = self.get_live_cell(&tx_hash, index);
            let cap = live["cell"]["output"]["capacity"].as_str().unwrap().to_string();
            return (tx_hash, index, cap);
        }

        // Merge all inputs into a single output via a consolidation transaction
        let change_capacity = total_capacity - 1_000; // small fee
        let merge_tx = serde_json::json!({
            "version": "0x0",
            "cell_deps": [self.always_success_dep()],
            "header_deps": [],
            "inputs": inputs,
            "outputs": [{
                "capacity": format!("0x{:x}", change_capacity),
                "lock": { "code_hash": ALWAYS_SUCCESS_CODE_HASH, "hash_type": ALWAYS_SUCCESS_HASH_TYPE, "args": "0x" },
            }],
            "outputs_data": ["0x"],
            "witnesses": vec!["0x"; inputs.len()],
        });

        let tx_hash = self.submit_and_commit(&merge_tx, "capacity consolidation");
        let live = self.get_live_cell(&tx_hash, 0);
        assert_eq!(live["status"].as_str(), Some("live"));
        let cap = live["cell"]["output"]["capacity"].as_str().unwrap().to_string();
        (tx_hash, 0, cap)
    }

    /// Get the always_success system cell dep (genesis cellbase output index 5).
    pub(crate) fn always_success_dep(&self) -> serde_json::Value {
        let genesis = self.rpc("get_block_by_number", serde_json::json!(["0x0"]));
        let genesis_cellbase_hash = genesis["transactions"][0]["hash"].as_str().unwrap();
        cell_dep(genesis_cellbase_hash, 5, "code")
    }
}

impl Drop for CkbDevnet {
    fn drop(&mut self) {
        let _ = self.ckb_pid.kill();
        let _ = self.ckb_pid.wait();
    }
}

// ── CKB transaction building helpers (JSON) ──

fn out_point(tx_hash: &str, index: u32) -> serde_json::Value {
    serde_json::json!({ "tx_hash": tx_hash, "index": format!("0x{:x}", index) })
}

fn cell_dep(tx_hash: &str, index: u32, dep_type: &str) -> serde_json::Value {
    serde_json::json!({ "out_point": out_point(tx_hash, index), "dep_type": dep_type })
}
