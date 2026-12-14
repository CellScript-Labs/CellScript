// SPDX-License-Identifier: MIT
use super::*;

fn part(frame: Frame, offset: u32, length: u32) -> Part {
    Part { frame, span: Span { offset, length } }
}

fn direct(parts: Vec<Part>) -> SigningTranscript {
    SigningTranscript { mode: Mode::Direct {}, parts, prefix: vec![], suffix: vec![] }
}

#[test]
fn projected_widths_keep_each_frame_and_do_not_admit_the_placeholder() {
    let mut input = direct(vec![part(Frame::U64Le, 0, 32768), part(Frame::U32Le, 0, 32768)]);
    input.prefix.push(1);
    input.suffix.push(2);
    assert_eq!(input.projected_input_bytes(&[32761, 32761]).unwrap(), MAX_DIRECT_BYTES);
    assert!(input.projected_input_bytes(&[32762, 32761]).is_err());
    assert!(input.projected_input_bytes(&[1]).is_err());
    assert!(input.projected_input_bytes(&[1, 2, 3]).is_err());
    assert!(input.input_bytes().is_err());
    assert!(input.evaluate(&vec![0; 32768]).is_err());
    input.parts[0].span.offset = u32::MAX;
    assert!(input.projected_input_bytes(&[0, 0]).is_err());
}

#[test]
fn frame_and_domain_identity_survive_equal_bytes() {
    let framed = direct(vec![part(Frame::U32Le, 4, 1)]);
    let raw = direct(vec![part(Frame::Raw, 0, 5)]);
    let bytes = [1, 0, 0, 0, 42];
    assert_eq!(framed.evaluate(&bytes).unwrap(), raw.evaluate(&bytes).unwrap());
    assert_ne!(framed.descriptor_hash().unwrap(), raw.descriptor_hash().unwrap());
    let blake = |domain: &[u8]| SigningTranscript { mode: Mode::Blake2b256 { personalization: domain.to_vec() }, ..framed.clone() };
    let short = blake(b"demo");
    let padded = blake(b"demo\0");
    assert!(short.packed().unwrap().is_none());
    assert_eq!(short.evaluate(&bytes).unwrap(), padded.evaluate(&bytes).unwrap());
    assert_ne!(short.descriptor_hash().unwrap(), padded.descriptor_hash().unwrap());
    assert!(blake(&[0; 17]).evaluate(&bytes).is_err());
    assert_ne!(short.descriptor_hash().unwrap(), framed.descriptor_hash().unwrap());
}

#[test]
fn direct_limit_counts_every_frame_repeat_and_empty_read() {
    let bytes = vec![9; 32764];
    let mut exact = direct(vec![part(Frame::Raw, 0, 32764), part(Frame::U64Le, 32764, 0), part(Frame::Raw, 0, 32764)]);
    let SigningMessage::Direct { bytes: out } = exact.evaluate(&bytes).unwrap() else { panic!() };
    assert_eq!(out.len(), MAX_DIRECT_BYTES);
    assert_eq!(out, [bytes.as_slice(), &[0; 8], bytes.as_slice()].concat());
    exact.suffix.push(1);
    assert!(exact.descriptor_hash().is_err());
    assert!(exact.evaluate(&bytes).is_err());
    exact.mode = Mode::Blake2b256 { personalization: vec![] };
    assert!(exact.evaluate(&bytes).unwrap().digest().is_ok());
    for parts in [vec![part(Frame::Raw, u32::MAX, 1)], vec![part(Frame::Raw, 1, 0)], vec![part(Frame::Raw, 0, 0); MAX_SPANS + 1]] {
        assert!(direct(parts).evaluate(&[]).is_err());
    }
}

#[test]
fn direct_mode_and_unknown_framing_have_no_implicit_defaults() {
    for input in [r#"{"kind":"direct","personalization":[]}"#, r#"{"kind":"blake2b256"}"#, r#"{"kind":"digest"}"#] {
        assert!(serde_json::from_str::<Mode>(input).is_err());
    }
    let mut wire = serde_json::to_value(direct(vec![part(Frame::Raw, 0, 0)])).unwrap();
    wire["parts"][0]["frame"] = "u16-le".into();
    assert!(serde_json::from_value::<SigningTranscript>(wire).is_err());
}
