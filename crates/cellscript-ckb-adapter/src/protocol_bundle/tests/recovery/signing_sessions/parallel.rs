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
        assert_eq!(live.responses().len(), 1);
    }
    live.submit_parallel(vec![third.clone(), second.clone()]).unwrap();
    let saved = live.checkpoint().unwrap();
    let mut restored = start().resume(&saved.bytes, &saved.commitment).unwrap();
    assert_eq!(restored.responses()[1..], [third, second]);
    assert_eq!(restored.ready().unwrap(), [last.request.clone()]);
    restored.submit_parallel(vec![last]).unwrap();
    let actual = restored.finish().unwrap();
    assert_eq!(actual.receipt(), expected.receipt());
    assert_eq!(actual.transaction().data().as_slice(), expected.transaction().data().as_slice());
}
