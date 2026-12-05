#[path = "../examples/finance_client/cell_index.rs"]
mod cell_index;
#[path = "../examples/finance_client/cell_index_checkpoint.rs"]
mod cell_index_checkpoint;
#[path = "../examples/finance_client/cell_index_rpc.rs"]
mod cell_index_rpc;

use cell_index::{BlockRef, CellIndex, Filter, IndexError};
use ckb_types::{
    bytes::Bytes,
    core::{BlockBuilder, BlockView, EpochNumberWithFraction, HeaderBuilder, TransactionBuilder, TransactionView},
    packed,
    prelude::*,
};

const CODE: [u8; 32] = [4; 32];

fn output(lock: u8, identity: u8, hash_type: u8) -> packed::CellOutput {
    let lock = packed::Script::new_builder().code_hash([lock; 32].pack()).args(Bytes::from(vec![lock; 20]).pack()).build();
    let script =
        packed::Script::new_builder().code_hash(CODE.pack()).hash_type(hash_type).args(Bytes::from(vec![identity; 32]).pack()).build();
    packed::CellOutput::new_builder().capacity(100_000_000_000u64).lock(lock).type_(Some(script).pack()).build()
}

fn tx(inputs: &[packed::OutPoint], outputs: Vec<(packed::CellOutput, u8)>) -> TransactionView {
    let inputs = inputs.iter().map(|point| packed::CellInput::new_builder().previous_output(point.clone()).build());
    let data = outputs.iter().map(|(_, marker)| Bytes::from(vec![*marker]).pack()).collect::<Vec<_>>();
    TransactionBuilder::default().inputs(inputs).outputs(outputs.into_iter().map(|(output, _)| output)).outputs_data(data).build()
}

fn block(parent: Option<&BlockView>, nonce: u128, txs: Vec<TransactionView>) -> BlockView {
    let height = parent.map_or(0, |block| block.number() + 1);
    let parent_hash = parent.map_or_else(packed::Byte32::default, BlockView::hash);
    let header = HeaderBuilder::default()
        .number(height)
        .parent_hash(parent_hash)
        .epoch(EpochNumberWithFraction::new(0, height, 10))
        .nonce(nonce)
        .build();
    BlockBuilder::default().header(header).transactions(txs).build()
}

fn reference(block: &BlockView) -> BlockRef {
    BlockRef { hash: block.hash().unpack(), height: block.number() }
}

#[test]
fn reorg_discards_orphan_successors_and_matches_a_clean_block_replay() {
    let initial_tx = tx(&[], vec![(output(1, 5, 4), 1), (output(1, 6, 4), 2), (output(1, 7, 1), 3)]);
    let first = packed::OutPoint::new(initial_tx.hash(), 0);
    let unchanged = packed::OutPoint::new(initial_tx.hash(), 1);
    let excluded = packed::OutPoint::new(initial_tx.hash(), 2);
    let genesis = block(None, 0, vec![initial_tx]);
    let genesis_ref = reference(&genesis);
    let a_tx1 = tx(std::slice::from_ref(&first), vec![(output(1, 5, 4), 8)]);
    let a_mid = packed::OutPoint::new(a_tx1.hash(), 0);
    let a_tx2 = tx(std::slice::from_ref(&a_mid), vec![(output(1, 5, 4), 9)]);
    let orphan = packed::OutPoint::new(a_tx2.hash(), 0);
    let branch_a = block(Some(&genesis), 1, vec![a_tx1, a_tx2]);
    let b_tx = tx(std::slice::from_ref(&first), vec![(output(1, 5, 4), 10)]);
    let b_out = packed::OutPoint::new(b_tx.hash(), 0);
    let branch_b = block(Some(&genesis), 2, vec![b_tx]);

    let filters = vec![Filter::TypeCode { code_hash: CODE, hash_type: 4 }];
    let mut index = CellIndex::new(genesis_ref.hash, filters.clone(), 3).unwrap();
    assert_eq!(index.genesis(), genesis_ref.hash);
    index.apply(&genesis).unwrap();
    assert!(index.get(&excluded).is_none());
    index.apply(&branch_a).unwrap();
    assert!(index.get(&first).is_none() && index.get(&a_mid).is_none());
    assert_eq!(index.get(&orphan).unwrap().created_in, reference(&branch_a));

    assert_eq!(index.apply(&branch_b), Err(IndexError::BlockDoesNotExtendTip));
    let directory = tempfile::tempdir().unwrap();
    let checkpoint = directory.path().join("index.cache");
    index.save_checkpoint(&checkpoint).unwrap();
    drop(index);
    let mut index = CellIndex::load_checkpoint(&checkpoint, genesis_ref.hash, filters.clone(), 3).unwrap();
    index.rollback_to(genesis_ref).unwrap();
    assert_eq!(index.get(&first).unwrap().created_in, genesis_ref);
    assert!(index.get(&orphan).is_none() && index.get(&a_mid).is_none());
    index.apply(&branch_b).unwrap();
    assert_eq!(index.get(&b_out).unwrap().data.as_ref(), &[10]);
    assert!(index.get(&unchanged).is_some());

    let mut rebuilt = CellIndex::new(genesis_ref.hash, filters, 3).unwrap();
    rebuilt.apply(&genesis).unwrap();
    rebuilt.apply(&branch_b).unwrap();
    assert_eq!(rebuilt.cells().collect::<Vec<_>>(), index.cells().collect::<Vec<_>>());
    assert_eq!(rebuilt.tip(), index.tip());
}

#[test]
fn rejected_block_preserves_the_previous_live_set_and_tip() {
    let initial = tx(&[], vec![(output(1, 5, 4), 1)]);
    let point = packed::OutPoint::new(initial.hash(), 0);
    let genesis = block(None, 0, vec![initial]);
    let genesis_ref = reference(&genesis);
    let replacement = tx(std::slice::from_ref(&point), vec![(output(1, 5, 4), 2)]);
    let replacement_point = packed::OutPoint::new(replacement.hash(), 0);
    let bad = tx(std::slice::from_ref(&point), vec![(output(1, 5, 4), 3)]);
    let conflicting = block(Some(&genesis), 1, vec![replacement, bad]);

    let script = output(1, 5, 4).type_().to_opt().unwrap().calc_script_hash().unpack();
    let mut index = CellIndex::new(genesis_ref.hash, vec![Filter::TypeHash(script)], 1).unwrap();
    assert_eq!(index.apply(&conflicting), Err(IndexError::UnexpectedGenesis));
    index.apply(&genesis).unwrap();
    let old = index.get(&point).unwrap().clone();
    assert_eq!(index.apply(&conflicting), Err(IndexError::DuplicateInput));
    assert_eq!(index.tip(), Some(genesis_ref));
    assert_eq!(index.get(&point), Some(&old));
    assert!(index.get(&replacement_point).is_none());
    assert!(index.rollback_to(BlockRef { hash: [0; 32], height: 0 }).is_err());
    assert_eq!(index.cells().count(), 1);
}

#[test]
fn rollback_stops_at_the_retained_anchor() {
    let initial = tx(&[], vec![(output(1, 5, 4), 1)]);
    let first = packed::OutPoint::new(initial.hash(), 0);
    let genesis = block(None, 0, vec![initial]);
    let first_tx = tx(&[first], vec![(output(1, 5, 4), 2)]);
    let mid = packed::OutPoint::new(first_tx.hash(), 0);
    let a = block(Some(&genesis), 1, vec![first_tx]);
    let b = block(Some(&a), 2, vec![tx(std::slice::from_ref(&mid), vec![(output(1, 5, 4), 3)])]);
    let lock = output(1, 5, 4).lock().calc_script_hash().unpack();
    let filters = vec![Filter::LockHash(lock)];
    let mut index = CellIndex::new(reference(&genesis).hash, filters.clone(), 1).unwrap();
    for block in [&genesis, &a, &b] {
        index.apply(block).unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let checkpoint = directory.path().join("index.cache");
    index.save_checkpoint(&checkpoint).unwrap();
    drop(index);
    let mut index = CellIndex::load_checkpoint(&checkpoint, reference(&genesis).hash, filters.clone(), 1).unwrap();
    assert_eq!(index.rollback_to(reference(&genesis)), Err(IndexError::UnknownAncestor));
    assert_eq!(index.tip(), Some(reference(&b)));
    index.rollback_to(reference(&a)).unwrap();
    assert_eq!(index.tip(), Some(reference(&a)));
    assert_eq!(index.get(&mid).unwrap().data.as_ref(), &[2]);
    index.save_checkpoint(&checkpoint).unwrap();
    let at_floor = CellIndex::load_checkpoint(&checkpoint, reference(&genesis).hash, filters, 1).unwrap();
    assert_eq!(at_floor.tip(), Some(reference(&a)));
    assert_eq!(at_floor.cells().collect::<Vec<_>>(), index.cells().collect::<Vec<_>>());
}

#[test]
fn checkpoint_rejects_different_scope_corrupt_bytes_and_inconsistent_journal() {
    use std::fs;

    let initial = tx(&[], vec![(output(1, 5, 4), 9)]);
    let block = block(None, 0, vec![initial]);
    let genesis = reference(&block).hash;
    let filters = vec![Filter::TypeCode { code_hash: CODE, hash_type: 4 }, Filter::LockHash([3; 32])];
    let mut index = CellIndex::new(genesis, filters.clone(), 4).unwrap();
    index.apply(&block).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let checkpoint = directory.path().join("index.cache");
    index.save_checkpoint(&checkpoint).unwrap();
    let bytes = fs::read(&checkpoint).unwrap();

    let reordered = vec![filters[1], filters[0], filters[0]];
    CellIndex::load_checkpoint(&checkpoint, genesis, reordered, 4).unwrap().save_checkpoint(&checkpoint).unwrap();
    assert_eq!(fs::read(&checkpoint).unwrap(), bytes);
    for (host, scope, depth) in [([42; 32], filters.clone(), 4), (genesis, vec![filters[1]], 4), (genesis, filters.clone(), 3)] {
        let error = CellIndex::load_checkpoint(&checkpoint, host, scope, depth).err().unwrap();
        assert!(error.to_string().contains("scope mismatch"));
    }

    let mut changed = bytes.clone();
    *changed.last_mut().unwrap() ^= 1;
    fs::write(&checkpoint, changed).unwrap();
    let open = || CellIndex::load_checkpoint(&checkpoint, genesis, filters.clone(), 4);
    assert!(open().err().unwrap().to_string().contains("checksum mismatch"));
    fs::write(&checkpoint, &bytes[..12]).unwrap();
    assert!(open().err().unwrap().to_string().contains("truncated"));

    // The live set and rollback entries must agree even when the checksum matches.
    let digest_start = bytes.iter().position(|&byte| byte == b'\n').unwrap() + 1;
    let payload_start = digest_start + 32;
    let mut payload: serde_json::Value = serde_json::from_slice(&bytes[payload_start..]).unwrap();
    payload["live"] = serde_json::json!([]);
    let payload = serde_json::to_vec(&payload).unwrap();
    let digest = cellscript::ckb_blake2b256(&payload);
    fs::write(&checkpoint, [&bytes[..digest_start], &digest, &payload].concat()).unwrap();
    assert!(open().err().unwrap().to_string().contains("checkpoint undo"));
}

#[test]
fn branch_sync_is_atomic_when_fetch_or_replay_cannot_finish() {
    use cell_index::SyncError;
    let initial = tx(&[], vec![(output(1, 5, 4), 1)]);
    let first = packed::OutPoint::new(initial.hash(), 0);
    let genesis = block(None, 0, vec![initial]);
    let published_tx = tx(std::slice::from_ref(&first), vec![(output(1, 5, 4), 2)]);
    let live = packed::OutPoint::new(published_tx.hash(), 0);
    let published = block(Some(&genesis), 1, vec![published_tx]);
    let competing = block(Some(&genesis), 2, vec![tx(std::slice::from_ref(&first), vec![(output(1, 5, 4), 3)])]);
    let conflicting = tx(&[first.clone(), first], vec![(output(1, 5, 4), 4)]);
    let malformed = block(Some(&competing), 3, vec![conflicting]);
    let filters = vec![Filter::TypeCode { code_hash: CODE, hash_type: 4 }];
    let mut index = CellIndex::new(reference(&genesis).hash, filters, 4).unwrap();
    index.apply(&genesis).unwrap();
    index.apply(&published).unwrap();

    let source = |hash| Ok::<_, ()>([&competing, &malformed].into_iter().find(|block| reference(block).hash == hash).cloned());
    assert_eq!(index.sync_to(reference(&malformed), 1, source), Err(SyncError::FetchLimit));
    assert_eq!(index.sync_to(reference(&malformed), 2, source), Err(SyncError::Index(IndexError::DuplicateInput)));
    assert_eq!(index.tip(), Some(reference(&published)));
    assert_eq!(index.get(&live).unwrap().data.as_ref(), &[2]);
    assert_eq!(index.cells().count(), 1);

    let missing = |_: [u8; 32]| Ok::<Option<BlockView>, ()>(None);
    assert_eq!(index.sync_to(reference(&competing), 1, missing), Err(SyncError::MissingBlock(reference(&competing))));
    assert_eq!(index.tip(), Some(reference(&published)));
}

#[test]
fn ckb_rpc_bridge_pins_the_selected_tip_and_replaces_an_orphan_branch() {
    use ckb_sdk::rpc::CkbRpcClient;
    use ckb_testtool::ckb_jsonrpc_types::{BlockView as JsonBlock, HeaderView as JsonHeader};
    use serde_json::{json, Value};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    let initial = tx(&[], vec![(output(1, 5, 4), 1)]);
    let first = packed::OutPoint::new(initial.hash(), 0);
    let genesis = block(None, 0, vec![initial]);
    let a_tx = tx(std::slice::from_ref(&first), vec![(output(1, 5, 4), 2)]);
    let a_point = packed::OutPoint::new(a_tx.hash(), 0);
    let branch_a = block(Some(&genesis), 1, vec![a_tx]);
    let b_tx = tx(&[first], vec![(output(1, 5, 4), 3)]);
    let b_point = packed::OutPoint::new(b_tx.hash(), 0);
    let branch_b = block(Some(&genesis), 2, vec![b_tx]);

    let replies = [
        ("get_tip_header", None, json!(JsonHeader::from(branch_a.header()))),
        ("get_block", Some(reference(&branch_a).hash), json!(JsonBlock::from(branch_a.clone()))),
        ("get_block", Some(reference(&genesis).hash), json!(JsonBlock::from(genesis.clone()))),
        ("get_tip_header", None, json!(JsonHeader::from(branch_b.header()))),
        ("get_block", Some(reference(&branch_b).hash), json!(JsonBlock::from(branch_b.clone()))),
    ];
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = CkbRpcClient::new(&format!("http://{}", listener.local_addr().unwrap()));
    let server = thread::spawn(move || {
        for (method, hash, response) in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            let mut length = None;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0, "incomplete RPC request");
                let header = line.trim();
                if header.is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = Some(value.trim().parse::<usize>().unwrap());
                }
            }
            let mut body = vec![0; length.unwrap()];
            reader.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap();
            assert_eq!(request["method"], method);
            if let Some(hash) = hash {
                assert_eq!(request["params"][0], format!("0x{}", hex::encode(hash)));
            }
            let payload = serde_json::to_vec(&json!({ "jsonrpc": "2.0", "id": request["id"], "result": response })).unwrap();
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                payload.len()
            )
            .unwrap();
            stream.write_all(&payload).unwrap();
        }
    });

    let filter = Filter::TypeCode { code_hash: CODE, hash_type: 4 };
    let mut index = CellIndex::new(reference(&genesis).hash, vec![filter], 4).unwrap();
    assert_eq!(cell_index_rpc::sync_node_tip(&mut index, &client, 2).unwrap(), reference(&branch_a));
    assert!(index.get(&a_point).is_some());
    assert_eq!(cell_index_rpc::sync_node_tip(&mut index, &client, 1).unwrap(), reference(&branch_b));
    assert!(index.get(&a_point).is_none());
    assert_eq!(index.get(&b_point).unwrap().data.as_ref(), &[3]);
    server.join().unwrap();
}
