// SPDX-License-Identifier: MIT
use super::*;
use crate::signing::{MessageBounds, WriterStage, SESSION_PROFILE};

#[test]
fn repeated_seals_include_local_bytes_and_each_frame_before_dispatch() {
    let (tx, prep) = prepared(None);
    let mut writers = vec![writer(0), writer(1), writer(2)];
    writers[0].seal.maximum = 32761;
    let second = packed_plan(&mut writers[1]);
    second.suffix.push(3);
    second.mode = Mode::Direct {};
    second.reads = vec![Read::Seal { writer: 0, frame: Frame::U64Le }, Read::Seal { writer: 0, frame: Frame::U32Le }];
    writers[2].after.insert(1);

    let start = || Session::new(&POLICY, &prep, &tx, writers.clone()).unwrap();
    let mut session = start();
    let initial = session.schedule().unwrap();
    assert_eq!(initial.profile, SESSION_PROFILE);
    assert_eq!(initial.steps.iter().map(|s| s.wave).collect::<Vec<_>>(), [0, 1, 2]);
    assert_eq!(initial.steps[1].input_bytes, MessageBounds { minimum: 142, maximum: 65536 });
    assert_eq!(initial.steps[1].predecessors, BTreeSet::from([0]));
    assert_eq!(initial.steps[2].predecessors, BTreeSet::from([1]));
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    let saved = session.checkpoint().unwrap();
    let mut resumed = start().resume(&saved.bytes, &saved.commitment).unwrap();
    assert_eq!(session.schedule().unwrap(), resumed.schedule().unwrap());
    assert_eq!(resumed.progress().unwrap().writers, [WriterStage::Accepted, WriterStage::Ready, WriterStage::Waiting]);
    let request = resumed.ready().unwrap().remove(0);
    assert!(matches!(&request.message, SigningMessage::Direct { bytes } if bytes.len() == 142));
    resumed.submit(sign(request)).unwrap();
    resumed.submit(sign(resumed.ready().unwrap().remove(0))).unwrap();
    resumed.finish().unwrap();

    packed_plan(&mut writers[1]).suffix.push(4);
    let error = Session::new(&POLICY, &prep, &tx, writers.clone()).err().unwrap();
    assert!(format!("{error:#}").contains("direct signing message exceeds byte limit"));
    packed_plan(&mut writers[1]).mode = Mode::Blake2b256 { personalization: vec![] };
    let hashed = Session::new(&POLICY, &prep, &tx, writers).unwrap();
    assert_eq!(hashed.schedule().unwrap().steps[1].input_bytes.maximum, 65537);
}

#[test]
fn placeholder_is_not_a_possible_signature_width_when_shrink_is_mandatory() {
    let (tx, prep) = prepared_with_width(None, 2113);
    let mut writers = vec![writer(0), writer(1)];
    writers[0].seal.placeholder = 2049;
    writers[1].seal.offset = 2049;
    let second = packed_plan(&mut writers[1]);
    second.mode = Mode::Direct {};
    second.reads = vec![Read::Seal { writer: 0, frame: Frame::Raw }; 32];
    let mut session = Session::new(&POLICY, &prep, &tx, writers).unwrap();
    assert_eq!(session.schedule().unwrap().steps[1].input_bytes, MessageBounds { minimum: 2049, maximum: 2049 });
    session.submit(sign(session.ready().unwrap().remove(0))).unwrap();
    let request = session.ready().unwrap().remove(0);
    assert!(matches!(&request.message, SigningMessage::Direct { bytes } if bytes.len() == 2049));
    session.submit(sign(request)).unwrap();
    session.finish().unwrap();
}
