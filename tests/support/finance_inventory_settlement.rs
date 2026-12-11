//! Signed swaps with enforcing asset Types and a pool-bound custody Lock.

use super::*;
use ckb_testtool::ckb_types::core::Capacity;
use finance_inventory_hooks::{book_for_inventory, book_for_rate, digest, quote_payload, receipt_payload};

#[path = "finance_inventory_deferred.rs"]
mod deferred;
#[path = "finance_inventory_governed.rs"]
mod governed;
#[path = "../../examples/finance_client/inventory_deployment.rs"]
mod inventory_deployment;
#[path = "finance_inventory_liquidity.rs"]
mod liquidity;
use inventory_deployment::{write_controller, DeploymentCode, LiquidityDeployment, QuoteDelivery};

const TRADER: u8 = 0x61;
const AUTHORITY: u8 = 0x65;
const RATE: u64 = 300;
const PRIOR_SOLD: u64 = 10;
const INITIAL_EXTENSION: u128 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Delivery {
    Direct,
    Child,
    Receipt,
}

fn delivery(route: Delivery, program: &Program, dependency_index: u64) -> QuoteDelivery {
    let code = digest(program.code());
    match route {
        Delivery::Direct => QuoteDelivery::Direct,
        Delivery::Child => QuoteDelivery::Child { code, dependency_index },
        Delivery::Receipt => QuoteDelivery::Receipt { code },
    }
}

fn compile_controller(
    root: &Path,
    custody: &Program,
    asset: &Program,
    hook: &Program,
    route: Delivery,
    adjustment: Option<&Program>,
) -> Program {
    let package = root.join("inventory-settlement-parent");
    let deployment = DeploymentCode {
        custody: digest(custody.code()),
        asset: digest(asset.code()),
        signer: owner_lock(TRADER).code_hash().as_slice().try_into().unwrap(),
    };
    let liquidity = adjustment.map(|program| LiquidityDeployment {
        owner: owner_lock(TRADER).calc_script_hash().as_slice().try_into().unwrap(),
        delivery: delivery(route, program, 4),
    });
    write_controller(&package, deployment, delivery(route, hook, 3), liquidity).unwrap();
    Program::compile(&package, "inventory-settlement-parent", true)
}

fn cumulative(sold: u64) -> u64 {
    (0..sold).map(|unit| 2 + unit).sum()
}

fn model(prior: u64, request: [u64; 5]) -> Option<[u64; 10]> {
    model_inventory(100, prior, request)
}

fn model_inventory(inventory: u64, prior: u64, request: [u64; 5]) -> Option<[u64; 10]> {
    let [mode, specified, limit, charge, rebate] = request;
    let buy = matches!(mode, 1 | 10);
    let exact_input = matches!(mode, 1 | 2);
    let (cap, wanted) = if exact_input { (specified, limit) } else { (limit, specified) };
    let possible = if buy { inventory - prior } else { prior };
    (1..=possible)
        .filter_map(|units| {
            let sold = if buy { prior + units } else { prior - units };
            let reserve = cumulative(sold);
            let (net, output) = if buy { (reserve - cumulative(prior), units) } else { (units, cumulative(prior) - reserve) };
            let gross = (net * 10_000).div_ceil(10_000 - RATE);
            let debit = gross + charge;
            if (debit > cap) || (exact_input && output < wanted) || (!exact_input && output != wanted) {
                return None;
            }
            let fee = gross - net;
            let protocol = fee / 4;
            Some([sold, reserve, inventory - sold, net, output, debit, rebate, fee - protocol, protocol, cap - debit])
        })
        .next_back()
}

struct Fixture {
    ledger: Ledger,
    controller: Program,
    hook: Program,
    adjustment: Option<Program>,
    asset: Program,
    custody: Program,
    rebate: Option<Program>,
    pool: packed::Script,
    spare_a: packed::OutPoint,
    spare_b: packed::OutPoint,
    points: Vec<packed::OutPoint>,
}

impl Fixture {
    fn new(root: &Path, route: Delivery, liquidity: bool) -> Self {
        Self::build(root, route, liquidity, None, None)
    }

    fn build(root: &Path, route: Delivery, liquidity: bool, defer_permissions: Option<u64>, governed_ceiling: Option<u64>) -> Self {
        let custody = Program::compile_entry(&root.join("inventory-settlement"), "inventory-custody", false, "hold");
        let asset = Program::compile(&root.join("asset"), "inventory-asset", true);
        let rebate = defer_permissions.map(|_| Program::compile(&root.join("deferred-rebate"), "deferred-rebate", false));
        let entry = match (rebate.is_some(), governed_ceiling.is_some(), route) {
            (true, _, Delivery::Receipt) => "deferred_receipt",
            (true, _, _) => "deferred_child",
            (_, true, Delivery::Receipt) => "return_receipt",
            (_, true, _) => "return_child",
            (_, _, Delivery::Receipt) => "receipt",
            (_, _, _) => "child",
        };
        let hook = Program::compile_entry(&root.join("inventory-hook"), "inventory-hook", true, entry);
        let adjustment = liquidity.then(|| {
            Program::compile_entry(
                &root.join("inventory-hook"),
                "inventory-adjustment",
                true,
                match (governed_ceiling.is_some(), route) {
                    (true, Delivery::Receipt) => "return_adjustment_receipt",
                    (true, _) => "return_adjustment_child",
                    (false, Delivery::Receipt) => "adjustment_receipt",
                    (false, _) => "adjustment_child",
                },
            )
        });
        let controller = if let Some(rebate) = &rebate {
            let package = root.join("inventory-deferred-parent");
            let deploy = DeploymentCode {
                custody: digest(custody.code()),
                asset: digest(asset.code()),
                signer: owner_lock(TRADER).code_hash().unpack(),
            };
            inventory_deployment::write_deferred_controller(&package, deploy, delivery(route, &hook, 3), digest(rebate.code()))
                .unwrap();
            Program::compile(&package, "inventory-deferred-parent", true)
        } else if let Some(ceiling) = governed_ceiling {
            let package = root.join("inventory-governed-parent");
            let governor = owner_lock(TRADER).calc_script_hash().unpack();
            let deploy = DeploymentCode {
                custody: digest(custody.code()),
                asset: digest(asset.code()),
                signer: owner_lock(TRADER).code_hash().unpack(),
            };
            let liquidity = LiquidityDeployment { owner: governor, delivery: delivery(route, adjustment.as_ref().unwrap(), 4) };
            let policy = inventory_deployment::PermissionPolicy { governor, ceiling };
            inventory_deployment::write_governed_controller(&package, deploy, delivery(route, &hook, 3), liquidity, policy).unwrap();
            Program::compile(&package, "inventory-governed-parent", true)
        } else {
            compile_controller(root, &custody, &asset, &hook, route, adjustment.as_ref())
        };
        let mut programs = vec![&controller, &asset, &custody];
        if route != Delivery::Direct {
            programs.push(&hook);
            programs.extend(adjustment.iter());
        }
        programs.extend(rebate.iter());
        let mut ledger = Ledger::new(&programs, &[TRADER, 0x62, AUTHORITY, 0x71, 0x72]);
        let (a, a_points) = issue(&mut ledger, &asset, 0x71);
        let (b, b_points) = issue(&mut ledger, &asset, 0x72);
        let assets = [a, b];
        let funding = ledger.seed_funding(TRADER, 41);
        let first = packed::CellInput::new_builder().previous_output(funding.clone()).build();
        let pool = controller.script(&digest(&[first.as_slice(), &0u64.to_le_bytes()].concat()));
        let lock = custody.script(pool.calc_script_hash().as_slice());
        let vault = |asset_index: usize, balance| cell(lock.clone(), Some(assets[asset_index].clone()), amount(&asset, balance));
        let config = controller.data(
            "InventoryConfig",
            &[
                ("asset_a", assets[0].calc_script_hash().as_slice().to_vec()),
                ("asset_b", assets[1].calc_script_hash().as_slice().to_vec()),
                ("authority", owner_lock(AUTHORITY).calc_script_hash().as_slice().to_vec()),
                ("permissions", governed_ceiling.or(defer_permissions).unwrap_or(3).to_le_bytes().to_vec()),
                ("maximum_charge", 8u64.to_le_bytes().to_vec()),
                ("maximum_rebate", 4u64.to_le_bytes().to_vec()),
            ],
        );
        let a_reserve = cumulative(PRIOR_SOLD) as u128;
        let b_reserve = (100 - PRIOR_SOLD) as u128;
        let order_words = if rebate.is_some() {
            8
        } else if governed_ceiling.is_some() {
            7
        } else {
            5
        };
        let mut args = vec![Arg::U64(0); order_words];
        args.push(Arg::Hash([0; 32]));
        let genesis = ledger.build(
            &[funding, a_points[0].clone(), b_points[0].clone()],
            vec![
                cell(lock.clone(), Some(pool.clone()), book_for_rate(&controller, PRIOR_SOLD, 0, RATE)),
                vault(0, a_reserve),
                vault(1, b_reserve),
                token(&asset, &assets[0], TRADER, value(&ledger, &a_points[0]) - a_reserve - INITIAL_EXTENSION),
                token(&asset, &assets[1], TRADER, value(&ledger, &b_points[0]) - b_reserve - INITIAL_EXTENSION),
                vault(0, 0),
                vault(1, 0),
                vault(0, 0),
                vault(1, 0),
                vault(0, INITIAL_EXTENSION),
                vault(1, INITIAL_EXTENSION),
                cell(lock, None, config),
                cell(owner_lock(AUTHORITY), None, vec![]),
            ],
            12,
            vec![controller.witness(&args)],
        );
        let mut points = ledger.commit(&genesis, "genesis-funds-inventory-principal-and-extension-vaults");
        points.push(ledger.seed_funding(TRADER, 42));
        Self {
            ledger,
            controller,
            hook,
            adjustment,
            asset,
            custody,
            rebate,
            pool,
            spare_a: a_points[1].clone(),
            spare_b: b_points[1].clone(),
            points,
        }
    }

    fn swap(&self, route: Delivery, request: [u64; 5], fields: [u64; 10]) -> TransactionView {
        let mut args = request.into_iter().map(Arg::U64).collect::<Vec<_>>();
        let quote = quote_payload(fields);
        args.push(Arg::Hash(digest(&quote)));
        let entry = self.controller.witness(&args);
        let mut witnesses = vec![packed::WitnessArgs::default().as_bytes().pack(); self.points.len()];
        for index in [0, 3, 12] {
            witnesses[index] = entry.clone();
        }
        let mut outputs = self.swap_outputs(request, fields);
        if route == Delivery::Receipt {
            let data = receipt_payload(&self.hook, &self.ledger, &self.pool, &self.points[0], &outputs[0].1, &entry, &quote);
            let (output, bytes) = cell(owner_lock(TRADER), Some(self.hook.script(self.pool.calc_script_hash().as_slice())), data);
            let occupied = output.occupied_capacity(Capacity::bytes(bytes.len()).unwrap()).unwrap();
            outputs.push((output.as_builder().capacity(occupied.as_u64()).build(), bytes));
        }
        self.ledger.build(&self.points, outputs, 13, witnesses)
    }

    fn swap_outputs(&self, request: [u64; 5], fields: [u64; 10]) -> Vec<Cell> {
        let mut outputs = self.points.iter().map(|pt| self.ledger.live[pt].clone()).collect::<Vec<_>>();
        let inventory = u64::from_le_bytes(outputs[0].1[..8].try_into().unwrap());
        let revision = u64::from_le_bytes(outputs[0].1[64..72].try_into().unwrap());
        let successor = book_for_inventory(&self.controller, inventory, fields[0], revision + 1, RATE);
        outputs[0].1 = Bytes::copy_from_slice(&successor);
        let sold = usize::from(!matches!(request[0], 1 | 10));
        let bought = 1 - sold;
        let old = |index| value(&self.ledger, &self.points[index]);
        for (index, balance) in [
            (1, fields[1] as u128),
            (2, fields[2] as u128),
            (3 + sold, old(3 + sold) + request[4] as u128 - fields[5] as u128),
            (3 + bought, old(3 + bought) + fields[4] as u128),
            (5 + sold, old(5 + sold) + fields[7] as u128),
            (7 + sold, old(7 + sold) + fields[8] as u128),
            (9 + sold, (old(9 + sold) + request[3] as u128).saturating_sub(request[4] as u128)),
        ] {
            outputs[index].1 = Bytes::from(amount(&self.asset, balance));
        }
        outputs
    }

    fn redirect(&self, tx: &TransactionView, from: usize, to: usize) -> TransactionView {
        let mut outputs = tx.outputs_data().into_iter().map(|value| value.raw_data().to_vec()).collect::<Vec<_>>();
        let amount_at = |index: usize| u128::from_le_bytes(outputs[index][..16].try_into().unwrap());
        let [first, second] = [amount_at(from), amount_at(to)];
        outputs[from] = amount(&self.asset, first - 1);
        outputs[to] = amount(&self.asset, second + 1);
        self.ledger.authorize(
            &tx.as_advanced_builder().set_outputs_data(outputs.into_iter().map(|item| Bytes::from(item).pack()).collect()).build(),
        )
    }

    fn underfunded_rebate(&self, route: Delivery) -> TransactionView {
        let request = [2, 4, 30, 0, 3];
        let tx = self.swap(route, request, model(PRIOR_SOLD, request).unwrap());
        let mut outputs = tx.outputs_data().into_iter().map(|item| item.raw_data().to_vec()).collect::<Vec<_>>();
        let balance = u128::from_le_bytes(outputs[4][..16].try_into().unwrap());
        outputs[4] = amount(&self.asset, balance - (request[4] as u128 - INITIAL_EXTENSION));
        self.ledger.authorize(
            &tx.as_advanced_builder().set_outputs_data(outputs.into_iter().map(|item| Bytes::from(item).pack()).collect()).build(),
        )
    }

    fn substitute_principal(&mut self, tx: &TransactionView) -> TransactionView {
        let decoy = self.ledger.live[&self.points[1]].clone();
        let prior = value(&self.ledger, &self.points[1]);
        let spare = &self.ledger.live[&self.spare_a];
        let asset = spare.0.type_().to_opt().unwrap();
        let remainder = value(&self.ledger, &self.spare_a) - prior;
        let funding = self.ledger.seed_funding(0x62, 43);
        let create = self.ledger.build(
            &[self.spare_a.clone(), funding],
            vec![decoy, token(&self.asset, &asset, 0x62, remainder), cell(owner_lock(0x62), None, vec![])],
            2,
            vec![],
        );
        let alternative = self.ledger.commit(&create, "create-same-lock-same-balance-decoy-vault");
        let mut inputs = tx.inputs().into_iter().collect::<Vec<_>>();
        inputs[1] = inputs[1].clone().as_builder().previous_output(alternative[0].clone()).build();
        self.ledger.authorize(&tx.as_advanced_builder().set_inputs(inputs).build())
    }
}

fn run(route: Delivery) -> Vec<(u64, usize)> {
    let temporary = tempfile::tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let root = temporary.path().join("finance");
    for name in ["inventory-hook", "inventory-curve", "inventory-settlement", "inventory-share", "deferred-rebate", "asset", "layouts"]
    {
        copy_package(&examples.join("finance").join(name), &root.join(name));
    }
    copy_package(&examples.join("finance_math"), &temporary.path().join("finance_math"));
    let mut fixture = Fixture::new(&root, route, false);
    let mut measurements = Vec::new();
    let mut accepted_buy = None;
    for request in [[1, 28, 2, 0, 0], [2, 4, 30, 0, 1], [10, 10, 180, 8, 0], [11, 30, 4, 0, 0]] {
        let fields = model(PRIOR_SOLD, request).unwrap();
        let tx = fixture.swap(route, request, fields);
        assert_eq!(tx.inputs().len(), 14);
        assert_eq!(tx.outputs().len(), if route == Delivery::Receipt { 15 } else { 14 });
        let cycles = fixture.ledger.accept_candidate(&tx, &format!("live-inventory-{route:?}-mode-{}", request[0]));
        measurements.push((cycles, tx.data().as_slice().len()));
        let bought = if matches!(request[0], 1 | 10) { 1 } else { 0 };
        let wrong_payout = fixture.redirect(&tx, 1 + bought, 3 + bought);
        fixture.ledger.reject(&wrong_payout, &["Inputs[0].Type"], "extra-payout-diverts-principal");
        if request[0] == 1 {
            let decoy = fixture.substitute_principal(&tx);
            fixture.ledger.reject(&decoy, &["Inputs[0].Type"], "substituted-reserve-lacks-sibling-lineage");
        }
        if request[0] == 2 {
            let unpaid = fixture.underfunded_rebate(route);
            fixture.ledger.reject(&unpaid, &["Inputs[0].Type"], "requested-rebate-exceeds-vault-balance");
        }
        if request[0] == 10 {
            assert!(fields[8] > 0);
            let wrong_split = fixture.redirect(&tx, 7, 5);
            let missing_charge = fixture.redirect(&tx, 9, 3);
            fixture.ledger.reject(&wrong_split, &["Inputs[0].Type"], "fees-credited-to-the-wrong-vault");
            fixture.ledger.reject(&missing_charge, &["Inputs[0].Type"], "charge-omitted-from-extension-balance");
            let mut witnesses = tx.witnesses().into_iter().collect::<Vec<_>>();
            witnesses[12] = packed::WitnessArgs::default().as_bytes().pack();
            let unbound_authority = fixture.ledger.authorize(&tx.as_advanced_builder().set_witnesses(witnesses).build());
            fixture.ledger.reject(&unbound_authority, &["Inputs[0].Type"], "extension-authority-did-not-sign-this-intent");
            let capped = fixture.swap(route, [10, 10, fields[5] - 1, 8, 0], fields);
            // Either Type can run first. Both check the signed amount limit.
            fixture.ledger.reject(&capped, &["Inputs[0].Type", "Outputs[14].Type"], "actual-upfront-debit-exceeds-signed-cap");
            accepted_buy = Some(tx);
        }
    }
    let mut points = fixture.ledger.commit(&accepted_buy.unwrap(), "commit-live-buy-and-fee-credits");
    points.truncate(14);
    fixture.points = points;
    let request = [11, 165, 11, 0, 0];
    let quote = model(20, request).unwrap();
    assert_eq!(quote[0], PRIOR_SOLD);
    let returned = fixture.swap(route, request, quote);
    let points = fixture.ledger.commit(&returned, "sell-from-the-authenticated-successor");
    let balances = [1, 2, 5, 6, 7, 8, 9, 10].map(|slot| value(&fixture.ledger, &points[slot]));
    assert_eq!(balances, [65, 90, 5, 1, 1, 0, 10, INITIAL_EXTENSION]);
    let archive = match route {
        Delivery::Direct => "inventory-live-direct",
        Delivery::Child => "inventory-live-child",
        Delivery::Receipt => "inventory-live-receipt",
    };
    let mut programs = vec![&fixture.controller, &fixture.asset, &fixture.custody];
    if route != Delivery::Direct {
        programs.push(&fixture.hook);
    }
    fixture.ledger.archive(&Path::new(env!("CARGO_MANIFEST_DIR")).join("target/finance-protocol-evidence").join(archive), &programs);
    measurements
}

#[test]
fn signed_inventory_swaps_settle_real_reserves_across_both_hook_routes() {
    let direct = run(Delivery::Direct);
    let child = run(Delivery::Child);
    let receipt = run(Delivery::Receipt);
    println!("live inventory modes 1, 2, 10, 11 (cycles, bytes): direct={direct:?} child={child:?} receipt={receipt:?}");
}
