// SPDX-License-Identifier: MIT
use super::*;
use crate::signing::{Stage, WriterStage, CHECKPOINT_PROFILE};
use cellscript_artifact_checker::domain_hash_bytes;

#[test]
fn checkpoint_tracks_parallel_and_blocked_writers_without_granting_final_approval() {
    use WriterStage::{Accepted, Ready, Waiting};
    let (tx, prep) = prepared(None);
    let mut writers = vec![writer(0), writer(1), writer(2)];
    writers[2].after.extend([0, 1]);
    let denied = TestPolicy { reject_final: true };
    let start = || Session::new(&denied, &prep, &tx, writers.clone()).unwrap();
    let mut live = start();
    let mut earlier: Option<crate::signing::Checkpoint> = None;
    for (stage, states, index) in [
        (Stage::Unsigned, [Ready, Ready, Waiting], Some(1)),
        (Stage::PartiallyAuthorized, [Ready, Accepted, Waiting], Some(0)),
        (Stage::PartiallyAuthorized, [Accepted, Accepted, Ready], Some(2)),
        (Stage::AwaitingFinalVerification, [Accepted; 3], None),
    ] {
        let progress = live.progress().unwrap();
        assert_eq!(progress.stage, stage);
        assert_eq!(progress.writers, states);
        let current = live.checkpoint().unwrap();
        if let Some(prior) = earlier {
            assert!(start().resume(&prior.bytes, &current.commitment).is_err());
            assert!(start().resume(&current.bytes, &prior.commitment).is_err());
        }
        let restored = start().resume(&current.bytes, &current.commitment).unwrap();
        assert_eq!(restored.checkpoint().unwrap(), current);
        assert_eq!(restored.progress().unwrap(), progress);
        assert_eq!(restored.responses(), live.responses());
        assert_eq!(restored.candidate().data().as_slice(), live.candidate().data().as_slice());
        if let Some(index) = index {
            live.submit(sign(live.ready().unwrap().into_iter().find(|r| r.writer == index).unwrap())).unwrap();
            earlier = Some(current);
        } else {
            assert!(restored.finish().is_err());
            earlier = None;
        }
    }
}

#[test]
fn checkpoint_replays_only_current_ordered_requests_even_with_a_matching_file_hash() {
    let (tx, prep) = prepared(None);
    let mut writers = vec![writer(0), writer(1), writer(2)];
    writers[1].after.insert(0);
    let start = || Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    let mut live = start();
    for _ in 0..2 {
        live.submit(sign(live.ready().unwrap().remove(0))).unwrap();
    }
    let saved = live.checkpoint().unwrap();
    let reject = |bytes: &[u8]| {
        let expected = domain_hash_bytes(CHECKPOINT_PROFILE, bytes);
        assert!(start().resume(bytes, &expected).is_err());
    };
    reject(&serde_json::to_vec(live.responses()).unwrap());
    reject(&[saved.bytes.as_slice(), b" "].concat());
    reject(&vec![0; 5 * 1024 * 1024]);
    for case in 0..11 {
        let mut value: Value = serde_json::from_slice(&saved.bytes).unwrap();
        assert_eq!(serde_json::to_vec(&value).unwrap(), saved.bytes);
        match case {
            0 => value["stage"] = "verified".into(),
            1 => value["candidate"] = hash_hex(tx.data().as_slice()).into(),
            2 => value["session"] = hash_hex(b"another session").into(),
            3 => value["profile"] = "other".into(),
            4 => value["approvals"][0]["request"] = hash_hex(b"new request").into(),
            5 => value["approvals"][1]["seal"] = value["approvals"][0]["seal"].clone(),
            6 => value["approvals"][1] = value["approvals"][0].clone(),
            7 => value["approvals"].as_array_mut().unwrap().swap(0, 1),
            8 => value["approvals"][0]["seal"] = "00".repeat(65537).into(),
            9 => value["approvals"][0]["writer"] = 10.into(),
            _ => value["approvals"].as_array_mut().unwrap().truncate(1),
        }
        reject(&serde_json::to_vec(&value).unwrap());
    }
    assert!(live.resume(&saved.bytes, &saved.commitment).is_err());
}
