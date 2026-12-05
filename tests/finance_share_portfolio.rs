#[path = "../examples/finance_client/cell_index.rs"]
#[allow(dead_code)]
mod cell_index;
#[path = "../examples/finance_client/cell_index_rpc.rs"]
#[allow(dead_code)]
mod cell_index_rpc;
#[path = "../examples/finance_client/share_portfolio.rs"]
#[allow(dead_code)]
mod share_portfolio;

use cell_index::BlockRef;
use cellscript::ckb_blake2b256;
use ckb_types::{
    bytes::Bytes,
    core::{BlockBuilder, BlockView, EpochNumberWithFraction, HeaderBuilder, TransactionBuilder, TransactionView},
    packed,
    prelude::*,
};
use share_portfolio::{Continuity, ShareError, SharePortfolio, ShareScope, ShareSubscription};

const POOL: [u8; 32] = [7; 32];
const CONTROLLER: [u8; 32] = [8; 32];

fn script(code: u8, args: Vec<u8>) -> packed::Script {
    packed::Script::new_builder().code_hash([code; 32].pack()).hash_type(4u8).args(Bytes::from(args).pack()).build()
}

fn share_type() -> packed::Script {
    script(5, ckb_blake2b256(&[POOL, CONTROLLER].concat()).to_vec())
}

fn transaction(input: Option<packed::OutPoint>, holder: &packed::Script, amount: u128, pool: [u8; 32]) -> TransactionView {
    let inputs = input.into_iter().map(|point| packed::CellInput::new_builder().previous_output(point).build());
    let output = packed::CellOutput::new_builder().lock(holder.clone()).type_(Some(share_type()).pack()).build();
    let data = [amount.to_le_bytes().as_slice(), &pool, &CONTROLLER].concat();
    TransactionBuilder::default().inputs(inputs).output(output).output_data(Bytes::from(data).pack()).build()
}

fn block(parent: Option<&BlockView>, nonce: u128, tx: TransactionView) -> BlockView {
    let height = parent.map_or(0, |block| block.number() + 1);
    let header = HeaderBuilder::default()
        .number(height)
        .parent_hash(parent.map_or_else(packed::Byte32::default, BlockView::hash))
        .epoch(EpochNumberWithFraction::new(0, height, 10))
        .nonce(nonce)
        .build();
    BlockBuilder::default().header(header).transaction(tx).build()
}

fn reference(block: &BlockView) -> BlockRef {
    BlockRef { hash: block.hash().unpack(), height: block.number() }
}

fn observe(portfolio: &mut SharePortfolio, selected: &BlockView, available: &[&BlockView]) {
    portfolio
        .sync_to(reference(selected), 8, |hash| {
            Ok::<_, ()>(available.iter().find(|block| reference(block).hash == hash).map(|block| (*block).clone()))
        })
        .unwrap();
}

#[test]
fn a_reincluded_outpoint_retains_its_amount_and_reports_new_creation_coordinates() {
    let alice = script(1, vec![1]);
    let bob = script(2, vec![2]);
    let opening = transaction(None, &alice, 12_345, POOL);
    let first = packed::OutPoint::new(opening.hash(), 0);
    let genesis = block(None, 0, opening);
    let transfer = transaction(Some(first.clone()), &bob, 12_345, POOL);
    let first_branch = block(Some(&genesis), 1, transfer.clone());
    let second_branch = block(Some(&genesis), 2, transfer);
    let mut book = SharePortfolio::new(
        ShareScope { network: reference(&genesis).hash, pool_type_hash: POOL, controller_code: CONTROLLER, share_type: share_type() },
        3,
    )
    .unwrap();
    let mut a = ShareSubscription::new(alice);
    let mut b = ShareSubscription::new(bob);
    observe(&mut book, &genesis, &[&genesis]);
    assert_eq!(a.update(&book).unwrap().total, 12_345);
    assert_eq!(b.update(&book).unwrap().total, 0);
    observe(&mut book, &first_branch, &[&first_branch]);
    let former = a.update(&book).unwrap();
    let next = b.update(&book).unwrap();
    assert_eq!(former.total, 0);
    assert_eq!(former.removed[0].out_point, first);
    assert_eq!(next.total, 12_345);
    assert_eq!(next.continuity, Continuity::Descendant);
    observe(&mut book, &second_branch, &[&second_branch]);
    let relocated = b.update(&book).unwrap();
    assert_eq!(relocated.continuity, Continuity::PreviousTipUnavailable);
    assert_eq!(relocated.removed[0].created_in, reference(&first_branch));
    assert_eq!(relocated.added[0].created_in, reference(&second_branch));
    assert_eq!(relocated.added[0].out_point, relocated.removed[0].out_point);
    let duplicate = b.update(&book).unwrap();
    assert_eq!(duplicate.continuity, Continuity::SameTip);
    assert!(duplicate.added.is_empty() && duplicate.removed.is_empty());
}

#[test]
fn rejects_a_wrong_share_profile_without_delivering_a_partial_update() {
    let owner = script(1, vec![]);
    let opening = transaction(None, &owner, 5000, POOL);
    let invalid = transaction(Some(packed::OutPoint::new(opening.hash(), 0)), &owner, 5000, [9; 32]);
    let genesis = block(None, 0, opening);
    let invalid_block = block(Some(&genesis), 1, invalid);
    let mut portfolio = SharePortfolio::new(
        ShareScope { network: reference(&genesis).hash, pool_type_hash: POOL, controller_code: CONTROLLER, share_type: share_type() },
        2,
    )
    .unwrap();
    let mut subscription = ShareSubscription::new(owner);
    observe(&mut portfolio, &genesis, &[&genesis]);
    let initial = subscription.update(&portfolio).unwrap();
    observe(&mut portfolio, &invalid_block, &[&invalid_block]);
    assert!(matches!(subscription.update(&portfolio), Err(ShareError::InvalidShare(_))));
    observe(&mut portfolio, &genesis, &[]);
    let restored = subscription.update(&portfolio).unwrap();
    assert_eq!(restored.previous_tip, Some(initial.tip));
    assert_eq!(restored.total, initial.total);
    assert!(restored.added.is_empty() && restored.removed.is_empty());
}
