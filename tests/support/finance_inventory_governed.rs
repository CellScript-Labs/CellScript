//! Governed updates still consume the authentic inventory custody group.

use super::*;

#[path = "../../examples/finance_client/inventory_permissions.rs"]
mod inventory_permissions;
use inventory_permissions::PermissionUpdate;

const AFTER_SWAP: u64 = 1 << 7;
const AFTER_SWAP_RETURN: u64 = 1 << 11;
const AFTER_ADD: u64 = 1 << 3;
const AFTER_ADD_RETURN: u64 = 1 << 12;
const CEILING: u64 = AFTER_SWAP | AFTER_SWAP_RETURN | AFTER_ADD | AFTER_ADD_RETURN;
const REVOKED: u64 = AFTER_SWAP | AFTER_ADD | AFTER_ADD_RETURN;

impl Fixture {
    fn prepare_permissions(&self, next: u64, ceiling: u64) -> anyhow::Result<PermissionUpdate> {
        PermissionUpdate::prepare(
            &self.controller.metadata,
            &self.ledger.live[&self.points[0]].1,
            &self.ledger.live[&self.points[11]].1,
            next,
            ceiling,
        )
    }

    fn update_permissions(&self, update: &PermissionUpdate, sponsor: &packed::OutPoint, revision: u64) -> TransactionView {
        let mut inputs = self.points[..12].to_vec();
        inputs.push(sponsor.clone());
        let mut outputs = inputs.iter().map(|point| self.ledger.live[point].clone()).collect::<Vec<_>>();
        outputs[0].1 = update.book.clone().into();
        outputs[11].1 = update.configuration.clone().into();
        let mut args = update.witness_args();
        args[2] = Arg::U64(revision);
        self.ledger.build(&inputs, outputs, 12, vec![self.controller.witness(&args)])
    }

    fn commit_permissions(&mut self, tx: &TransactionView, update: &PermissionUpdate, label: &str) -> (u64, usize) {
        let positions = self.points[..12].iter().map(|point| self.ledger.live[point].clone()).collect::<Vec<_>>();
        let authority = self.points[12].clone();
        let next = self.ledger.commit(tx, label);
        for (slot, (cell, prior_data)) in positions.iter().enumerate() {
            let successor = &self.ledger.live[&next[slot]];
            assert_eq!(&successor.0, cell);
            let expected = match slot {
                0 => update.book.as_slice(),
                11 => update.configuration.as_slice(),
                _ => prior_data.as_ref(),
            };
            assert_eq!(successor.1.as_ref(), expected);
        }
        assert!(self.ledger.live.contains_key(&authority));
        self.points = next[..12].to_vec();
        self.points.extend([authority, next[12].clone()]);
        let cost = self.ledger.records.last().unwrap()["transaction_cycles"].as_u64().unwrap();
        let bytes = tx.data().as_slice().len();
        assert!(cost <= 5_000_000 && bytes <= 8192);
        (cost, bytes)
    }
}

fn governance(root: &Path, route: Delivery) -> [(u64, usize); 2] {
    let mut fixture = Fixture::build(root, route, true, None, Some(CEILING));
    let owner = fixture.points[13].clone();
    let authority = fixture.points[12].clone();
    let revoke = fixture.prepare_permissions(REVOKED, CEILING).unwrap();
    assert_eq!((revoke.prior_permissions, revoke.prior_revision), (CEILING, 0));
    assert!(fixture.prepare_permissions(CEILING, CEILING).is_err(), "no-op should be rejected at the SDK boundary");
    assert!(fixture.prepare_permissions(AFTER_SWAP_RETURN, CEILING).is_err(), "orphan return must be rejected at the SDK boundary");
    let parent = ["Inputs[0].Type"];
    let tx = fixture.update_permissions(&revoke, &owner, 0);
    let bad_signer = fixture.update_permissions(&revoke, &authority, 0);
    fixture.ledger.reject(&bad_signer, &parent, "fee-authority-cannot-update-grants");

    let mut output_data = tx.outputs_data().into_iter().collect::<Vec<_>>();
    let mut configuration = output_data[11].raw_data().to_vec();
    configuration[112..120].copy_from_slice(&5u64.to_le_bytes());
    output_data[11] = Bytes::from(configuration).pack();
    let changed_cap = tx.as_advanced_builder().set_outputs_data(output_data).build();
    fixture.ledger.reject(&changed_cap, &parent, "cannot-update-rebate-cap-with-permissions");
    let substituted = fixture.substitute_principal(&tx);
    fixture.ledger.reject(&substituted, &parent, "cannot-replace-a-vault-with-an-identical-nonsibling-cell");
    let diverted = fixture.redirect(&tx, 1, 3);
    fixture.ledger.reject(&diverted, &parent, "cannot-change-principal-with-permissions");
    let first = fixture.commit_permissions(&tx, &revoke, "governor-revokes-only-the-after-swap-return");
    assert_eq!((revoke.permissions, revoke.next_revision), (REVOKED, 1));

    let restore = fixture.prepare_permissions(CEILING, CEILING).unwrap();
    let too_wide = CEILING | (1 << 6) | (1 << 10);
    assert!(fixture.prepare_permissions(too_wide, CEILING).is_err());
    let bad_grant = fixture.prepare_permissions(too_wide, too_wide).unwrap();
    let stale = fixture.update_permissions(&restore, &fixture.points[13], 0);
    fixture.ledger.reject(&stale, &parent, "stale-revision-cannot-authorize-a-current-update");
    let excessive = fixture.update_permissions(&bad_grant, &fixture.points[13], 1);
    fixture.ledger.reject(&excessive, &parent, "a-valid-callback-and-return-pair-can-exceed-the-deployment-ceiling");
    let tx = fixture.update_permissions(&restore, &fixture.points[13], 1);
    let second = fixture.commit_permissions(&tx, &restore, "governor-restores-the-after-swap-return");
    assert_eq!((restore.permissions, restore.next_revision), (CEILING, 2));
    let route = if route == Delivery::Child { "child" } else { "receipt" };
    let archive =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(format!("inventory-governed-{route}"));
    fixture.ledger.archive(
        &archive,
        &[&fixture.controller, &fixture.asset, &fixture.custody, &fixture.hook, fixture.adjustment.as_ref().unwrap()],
    );
    [first, second]
}

#[test]
fn signed_inventory_permission_updates_preserve_custody_across_hook_routes() {
    let temporary = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let root = temporary.path().join("finance");
    for package in
        ["inventory-hook", "inventory-curve", "inventory-settlement", "inventory-share", "deferred-rebate", "asset", "layouts"]
    {
        copy_package(&examples.join("finance").join(package), &root.join(package));
    }
    copy_package(&examples.join("finance_math"), &temporary.path().join("finance_math"));
    let child = governance(&root, Delivery::Child);
    let receipt = governance(&root, Delivery::Receipt);
    println!("inventory permission revocation and restoration (cycles, bytes): child={child:?}, receipt={receipt:?}");
}
