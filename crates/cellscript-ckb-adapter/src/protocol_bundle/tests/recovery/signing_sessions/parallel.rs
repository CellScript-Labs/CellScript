// SPDX-License-Identifier: MIT
use super::*;

#[test]
fn independent_replies_commit_together_across_waves_and_reframe_the_next_message() {
    let (tx, prep) = prepared_with_width(Some(b"unchanged"), 224);
    let mut writers: Vec<_> = (0..4).map(writer).collect();
    // Writer one shrinks, writer two grows. Neither covers the other's
    // bytes. Only the final reader is allowed to see both completed seals.
    writers[1].seal.placeholder = 80;
    writers[2].seal.offset = 144;
    writers[2].seal.placeholder = 16;
    writers[2].after.insert(0);
    writers[3].seal.offset = 160;
    packed_plan(&mut writers[3]).reads =
        vec![Read::Seal { writer: 1, frame: Frame::Raw }, Read::Seal { writer: 2, frame: Frame::Raw }];
    let start = || Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    let mut serial = start();
    let [first, second]: [Request; 2] = serial.ready().unwrap().try_into().unwrap();
    let first = sign(first);
    let second = sign(second);
    serial.submit(first.clone()).unwrap();
    let third = sign(serial.ready().unwrap().remove(1));
    serial.submit(second.clone()).unwrap();
    serial.submit(third.clone()).unwrap();
    let last = sign(serial.ready().unwrap().remove(0));
    serial.submit(last.clone()).unwrap();
    let expected = serial.finish().unwrap();

    let mut live = start();
    // A real request that would become ready partway through this batch
    // must not pass as a response to the initial candidate.
    assert!(live.submit_parallel(vec![first.clone(), third.clone()]).is_err());
    assert_eq!(live.checkpoint().unwrap(), start().checkpoint().unwrap());
    live.submit_parallel(vec![first.clone()]).unwrap();
    let saved = live.checkpoint().unwrap();
    let mut live = start().resume(&saved.bytes, &saved.commitment).unwrap();
    let schedule = live.schedule().unwrap();
    assert_eq!((schedule.steps[1].wave, schedule.steps[2].wave), (0, 1));
    let positions = schedule.placements;
    let initial = positions[0].unsigned_packed_offset;
    assert_eq!(positions[0].seal_hash, Some(hash_hex(&first.seal)));
    assert!(positions[1..].iter().all(|p| p.seal_hash.is_none()));
    assert_eq!(positions[2].length, 16);
    assert_eq!(positions[3].packed_offset, initial + 160);
    let mut invalid = third.clone();
    invalid.seal = second.seal.clone();
    let mut stale = third.clone();
    stale.request.predecessors.clear();
    let mut short = third.clone();
    short.seal.pop();
    for batch in [
        vec![],
        vec![second.clone(), second.clone()],
        vec![second.clone(), first],
        vec![second.clone(), stale],
        vec![second.clone(), short],
        vec![second.clone(), invalid],
        vec![second.clone(), last.clone()],
    ] {
        assert!(live.submit_parallel(batch).is_err());
        assert_eq!(live.checkpoint().unwrap(), saved);
        assert_eq!(live.schedule().unwrap().placements, positions);
        assert_eq!(live.responses().len(), 1);
    }
    live.submit_parallel(vec![third.clone(), second.clone()]).unwrap();
    // The preceding edits shrink by 16 and grow by 48 in the same
    // dispatch. Even the unanswered writer moves by the net 32 bytes.
    let after = live.schedule().unwrap().placements;
    for (i, (original, current)) in [(0, 0), (64, 64), (144, 128), (160, 192)].into_iter().enumerate() {
        let p = &after[i];
        assert_eq!((p.writer, p.reservation.offset, p.payload_offset), (i, original, current));
        assert_eq!((p.unsigned_packed_offset, p.packed_offset), (initial + original, initial + current));
        assert_eq!(p.length, 64);
        assert_eq!(p.seal_hash.is_some(), i != 3);
    }
    let saved = live.checkpoint().unwrap();
    let mut restored = start().resume(&saved.bytes, &saved.commitment).unwrap();
    assert_eq!(restored.schedule().unwrap().placements, after);
    assert_eq!(restored.responses()[1..], [third, second]);
    assert_eq!(restored.ready().unwrap().as_slice(), std::slice::from_ref(&last.request));
    restored.submit_parallel(vec![last]).unwrap();
    let placements = restored.schedule().unwrap().placements;
    let actual = restored.finish().unwrap();
    for (p, receipt) in placements.iter().zip(&actual.receipt().approvals) {
        assert_eq!(p.reservation, receipt.reservation);
        assert_eq!((p.payload_offset, p.packed_offset, p.length), (receipt.payload_offset, receipt.packed_offset, receipt.length));
        assert_eq!(p.seal_hash.as_ref(), Some(&receipt.seal_hash));
    }
    assert_eq!(actual.receipt(), expected.receipt());
    assert_eq!(actual.transaction().data().as_slice(), expected.transaction().data().as_slice());
}
