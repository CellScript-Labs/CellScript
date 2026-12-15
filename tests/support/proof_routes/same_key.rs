// SPDX-License-Identifier: MIT
//! Keep the raw transaction, proof request, public key, domains, hash sites,
//! seal widths and number of approvals constant across the two decisions.
use super::*;

pub(super) fn proof(request: Request, route: u8) -> Response {
    assert_eq!(request.writer, 0);
    let digest = request.message.digest().unwrap();
    let secp = Secp256k1::new();
    let key = secret(SINGLE).keypair(&secp);
    // Deterministic test vectors only. The signer controls this bit. No
    // randomness or threshold reduction is inferred from its distribution.
    for seed in 0..=u8::MAX {
        let sig = secp.sign_schnorr_with_aux_rand(&digest, &key, &[seed; 32]);
        let seal = [x(SINGLE).as_slice(), &sig[..]].concat();
        if Packet::SameKey.branch(&seal).unwrap() == route {
            return Response { request, seal };
        }
    }
    panic!("missing test proof for route {route}")
}

fn signed(id: u8, digest: [u8; 32]) -> Vec<u8> {
    let secp = Secp256k1::new();
    let signature = secp.sign_schnorr_no_aux_rand(&digest, &secret(id).keypair(&secp));
    secp.verify_schnorr(&signature, &digest, &public(id).x_only_public_key().0).unwrap();
    [x(id).as_slice(), &signature[..]].concat()
}

/// A valid proof and a mathematically valid approval by the other signer.
/// Recompute every later signature so a stale cosignature or wallet cannot
/// account for rejection. Keep the original transaction and first proof.
pub(super) fn wrong_approvers(left: &TransactionView, right: &TransactionView) -> [TransactionView; 2] {
    assert_eq!(left.hash(), right.hash());
    let a = extra_lock(left);
    let b = extra_lock(right);
    assert_eq!((a.len(), b.len()), (288, 288));
    assert_eq!(&a[..32], &b[..32]);
    assert_eq!(&a[..32], &x(SINGLE));
    assert_eq!((a[32] & 1, b[32] & 1), (0, 1));
    assert_eq!(&a[96..128], &x(APPROVER));
    assert_eq!(&b[96..128], &x(ALTERNATE));
    assert_ne!(policy_digest(left, b"approve-v1", &[&a[..96]]), policy_digest(right, b"approve-v1", &[&b[..96]]));
    [(left, ALTERNATE), (right, APPROVER)].map(|(tx, other)| {
        let lock = extra_lock(tx);
        let first = &lock[..96];
        let wrong = signed(other, policy_digest(tx, b"approve-v1", &[first]));
        let final_seal = signed(COSIGNER, policy_digest(tx, b"extra-v1", &[first, &wrong]));
        let payload = Bytes::from([first, &wrong, &final_seal].concat());
        let witness = packed::WitnessArgs::new_builder().lock(Some(payload).pack()).build();
        let changed = tx.as_advanced_builder().set_witnesses(vec![tx.witnesses().get(0).unwrap(), witness.as_bytes().pack()]).build();
        let wallet = Bytes::from(wallet_seal(wallet_digest(&changed)));
        let head = packed::WitnessArgs::from_slice(&tx.witnesses().get(0).unwrap().raw_data()).unwrap();
        let approved = head.as_builder().lock(Some(wallet).pack()).build();
        changed.as_advanced_builder().set_witnesses(vec![approved.as_bytes().pack(), changed.witnesses().get(1).unwrap()]).build()
    })
}
