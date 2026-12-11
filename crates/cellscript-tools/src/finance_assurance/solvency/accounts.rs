//! Independent balance sheet for the admitted node campaign Cell formats.

use super::*;
use serde::Serialize;

type Hash = packed::Byte32;
type Balances = BTreeMap<Hash, u128>;
const SHANNONS: u128 = 100_000_000;

pub(super) struct Programs(BTreeMap<Hash, String>);

impl Programs {
    pub(super) fn read(report: &Value) -> Result<Self> {
        let entries = report["protocol_elf_hashes"].as_object().context("missing deployed ELF inventory")?;
        let mut names = BTreeMap::new();
        for name in entries.keys() {
            let hash = Hash::from_slice(&hex_field(&report["protocol_elf_hashes"], name)?)?;
            ensure!(names.insert(hash, name.clone()).is_none(), "ambiguous deployed code identity");
        }
        ensure!(names.values().any(|name| name == "asset"), "campaign lacks an enforced asset Type");
        Ok(Self(names))
    }

    pub(super) fn role(&self, script: &packed::Script) -> Option<&str> {
        (script.hash_type().as_slice() == [4]).then_some(())?;
        self.0.get(&script.code_hash()).map(|name| match name.as_str() {
            "concentrated-migration-export-pool" | "concentrated-migration-import-pool" => "concentrated-pool",
            "concentrated-migration-export-position" | "concentrated-migration-import-position" => "concentrated-position",
            "migration-export" | "migration-import" => "pool",
            role => role,
        })
    }
}

fn hash(data: &[u8], at: usize) -> Result<Hash> {
    Ok(Hash::from_slice(data.get(at..at + 32).context("missing accounting identity")?)?)
}

fn amount(data: &[u8], at: usize) -> Result<u128> {
    let amount = reserve_amount(data.get(at..).context("missing accounting amount")?)?;
    ensure!(amount <= MAX_AMOUNT, "amount exceeds the campaign domain");
    Ok(amount)
}

pub(super) fn capacity(cell: &Cell) -> u128 {
    u128::from(u64::from(cell.0.capacity()))
}

pub(super) fn occupied(cell: &Cell) -> Result<u128> {
    let script_bytes = |script: &packed::Script| 33 + script.args().raw_data().len();
    let bytes = 8 + script_bytes(&cell.0.lock()) + cell.0.type_().to_opt().as_ref().map_or(0, script_bytes) + cell.1.len();
    let occupied = bytes as u128 * SHANNONS;
    ensure!(occupied <= capacity(cell), "live Cell exceeds its occupied capacity");
    Ok(occupied)
}

fn add(map: &mut Balances, key: Hash, credit: u128) -> Result<()> {
    let existing = map.entry(key).or_default();
    *existing = existing.checked_add(credit).context("accounting aggregate overflow")?;
    Ok(())
}

pub(super) fn asset_amount(cell: &Cell) -> Result<u128> {
    ensure!(matches!(cell.1.len(), 16 | 112), "unknown fungible asset layout");
    amount(&cell.1, 0)
}

pub(super) fn issue(accounts: &mut Balances, programs: &Programs, inputs: &[Cell], outputs: &[Cell]) -> Result<()> {
    let inventory = |cells: &[Cell]| -> Result<BTreeMap<packed::Script, u128>> {
        let mut balances = BTreeMap::<_, u128>::new();
        for cell in cells {
            if let Some(ty) = cell.0.type_().to_opt().filter(|ty| programs.role(ty) == Some("asset")) {
                let total = balances.entry(ty).or_default();
                *total = total.checked_add(asset_amount(cell)?).context("asset aggregate overflow")?;
            }
        }
        Ok(balances)
    };
    let old = inventory(inputs)?;
    let new = inventory(outputs)?;
    for (asset, total) in &old {
        ensure!(Some(total) == new.get(asset), "spent fungible asset changed total quantity");
    }
    for (asset, minted) in new.iter().filter(|(asset, _)| !old.contains_key(*asset)) {
        let issuer = inputs.first().context("asset origin lacks an issuer input")?.0.lock().calc_script_hash();
        ensure!(*minted > 0 && asset.args().raw_data().as_ref() == issuer.as_slice(), "fungible issuance lacks the exact issuer Lock");
        ensure!(accounts.insert(asset.calc_script_hash(), *minted).is_none(), "asset issued twice in a single-origin campaign");
    }
    Ok(())
}

#[derive(Default)]
struct RangeBalance<'a> {
    data: &'a [u8],
    tick: u64,
    active: u128,
    position_fees: [u128; 2],
    open_liquidity: u128,
    owed: [u128; 2],
}

#[derive(Default, Serialize, PartialEq, Eq)]
struct CapacityAccounts {
    occupied_shannons: u128,
    native_claim_backing_shannons: u128,
    native_pool_principal_shannons: u128,
    other_unoccupied_shannons: u128,
}

#[derive(Serialize)]
struct VaultAccount {
    asset_type_hash: Option<String>,
    supply: u128,
    revision: u64,
}

#[derive(Serialize)]
struct PoolAccount {
    asset_type_hash: String,
    principal: u128,
    position_fees: u128,
    protocol_fees: u128,
    extension_fees: u128,
    claim_backing: u128,
    idle_surplus: u128,
}

impl PoolAccount {
    fn read(data: &[u8], side: usize) -> Result<Self> {
        let value = |offset| amount(data, offset + 16 * side);
        Ok(Self {
            asset_type_hash: hex0x(hash(data, side * 32)?.as_slice()),
            principal: value(272)?,
            position_fees: value(304)?,
            protocol_fees: value(336)?,
            extension_fees: value(368)?,
            claim_backing: value(400)?,
            idle_surplus: value(464)?,
        })
    }

    fn total(&self) -> u128 {
        self.principal + self.position_fees + self.protocol_fees + self.extension_fees + self.claim_backing + self.idle_surplus
    }
}

#[derive(Serialize)]
struct ProtocolTreasury {
    vault_type_hash: String,
    policy_type_hash: String,
    beneficiary_lock_hash: String,
    balances: [u128; 2],
    revision: u64,
}

#[derive(Serialize)]
struct PositionAccount {
    pool_type_hash: String,
    owner_lock_hash: String,
    range: [u64; 2],
    liquidity: u128,
    crystallized_fees: [u128; 2],
}

#[derive(Default, Serialize)]
pub(super) struct Snapshot {
    pub(super) capacity_shannons: u128,
    pub(super) occupied_shannons: u128,
    native_claim_backing_shannons: u128,
    native_pool_principal_shannons: u128,
    other_unoccupied_shannons: u128,
    capacity_by_lock: BTreeMap<String, CapacityAccounts>,
    pub(super) assets: BTreeMap<String, u128>,
    wallet_assets: BTreeMap<String, BTreeMap<String, u128>>,
    claim_holders: BTreeMap<String, BTreeMap<String, u128>>,
    claim_vaults: BTreeMap<String, VaultAccount>,
    pool_accounts: BTreeMap<String, [PoolAccount; 2]>,
    extension_accounts: BTreeMap<String, [u128; 2]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    protocol_treasuries: BTreeMap<String, ProtocolTreasury>,
    positions: BTreeMap<String, PositionAccount>,
    legacy_pool_reserves: BTreeMap<String, [u128; 2]>,
    share_supply: BTreeMap<String, u128>,
}

struct Reserves<'a> {
    programs: &'a Programs,
    live: &'a Live,
    allocated: BTreeSet<packed::OutPoint>,
}

impl<'a> Reserves<'a> {
    fn take(
        &mut self,
        parent: &packed::OutPoint,
        offset: u32,
        owner: &packed::CellOutput,
        domain: &Hash,
        asset: &Hash,
        expected: u128,
    ) -> Result<&'a Cell> {
        let slot = u32::from(parent.index()).checked_add(offset).context("reserve sibling outside OutPoint range")?;
        let point = packed::OutPoint::new(parent.tx_hash(), slot);
        let cell = self.live.get(&point).context("missing live reserve sibling")?;
        if *asset == Hash::default() {
            ensure!(
                cell.0.type_().is_none() && capacity(cell) - occupied(cell)? == expected,
                "native reserve does not equal its declared principal"
            );
        } else {
            let ty = cell.0.type_().to_opt().context("missing reserve asset Type")?;
            ensure!(
                self.programs.role(&ty) == Some("asset") && ty.calc_script_hash() == *asset && asset_amount(cell)? == expected,
                "physical reserve does not equal its own declared accounts"
            );
        }
        let lock = cell.0.lock();
        let data = &cell.1;
        ensure!(
            self.programs.role(&lock) == Some("reserve")
                && data.len() == 112
                && amount(data, 0)? == expected
                && hash(data, 16)? == *domain
                && hash(data, 48)? == owner.lock().calc_script_hash()
                && hash(data, 80)? == *asset
                && lock.args().raw_data().as_ref() == ckb_blake2b256(&data[16..])?,
            "reserve custody points outside its own parent, asset or controller"
        );
        ensure!(self.allocated.insert(point), "one physical reserve backs two accounts");
        Ok(cell)
    }
}

fn read_fee_vault<'a>(
    reserves: &mut Reserves<'_>,
    point: &packed::OutPoint,
    cell: &'a Cell,
    ty: &packed::Script,
    id: &Hash,
    network: &[u8],
) -> Result<(&'a [u8], ProtocolTreasury)> {
    let data = &cell.1;
    let lock = cell.0.lock();
    ensure!(
        data.len() == 336
            && ty.args().raw_data().as_ref() == &data[..32]
            && &data[64..96] == network
            && reserves.programs.role(&lock) == Some("concentrated-state-lock")
            && lock.args().raw_data().as_ref() == id.as_slice(),
        "invalid protocol treasury domain, identity or controller"
    );
    let balances = [amount(data, 304)?, amount(data, 320)?];
    for (side, balance) in balances.into_iter().enumerate() {
        let reserve = reserves.take(point, 1 + side as u32, &cell.0, id, &hash(data, 96 + 32 * side)?, balance)?;
        ensure!(reserve.0.lock().code_hash().as_slice() == &data[192..224], "treasury reserve code differs from the recorded code");
    }
    Ok((
        data,
        ProtocolTreasury {
            vault_type_hash: hex0x(id.as_slice()),
            policy_type_hash: hex0x(&data[32..64]),
            beneficiary_lock_hash: hex0x(&data[160..192]),
            balances,
            revision: word(data, 296)?,
        },
    ))
}

fn owner_amount(ledger: &mut BTreeMap<String, BTreeMap<String, u128>>, identity: &Hash, cell: &Cell, value: u128) -> Result<()> {
    let owner = hex0x(cell.0.lock().calc_script_hash().as_slice());
    let entry = ledger.entry(hex0x(identity.as_slice())).or_default().entry(owner).or_default();
    *entry = entry.checked_add(value).context("owner balance overflow")?;
    Ok(())
}

pub(super) fn snapshot(programs: &Programs, live: &Live, issued: &Balances, network: &[u8]) -> Result<Snapshot> {
    let mut sheet = Snapshot::default();
    let mut reserves = Reserves { programs, live, allocated: BTreeSet::new() };
    let mut assets = BTreeMap::new();
    let mut claims = BTreeMap::new();
    let mut vaults = BTreeMap::new();
    let mut actual_shares = BTreeMap::new();
    let mut declared_shares = BTreeMap::new();
    let mut range = BTreeMap::<Hash, RangeBalance<'_>>::new();
    let mut fee_vaults = BTreeMap::new();
    let mut fee_policies = BTreeMap::new();
    let mut positions = BTreeMap::new();
    let mut custody = BTreeSet::new();
    for (point, cell) in live {
        let occupied = occupied(cell)?;
        let total = capacity(cell);
        sheet.occupied_shannons += occupied;
        sheet.capacity_shannons += total;
        let lock = cell.0.lock();
        let capacity = sheet.capacity_by_lock.entry(hex0x(lock.calc_script_hash().as_slice())).or_default();
        capacity.occupied_shannons += occupied;
        capacity.other_unoccupied_shannons += total - occupied;
        let lock_role = programs.role(&lock);
        if lock_role == Some("reserve") {
            custody.insert(point.clone());
        }
        let ty = cell.0.type_().to_opt();
        if lock_role == Some("reserve") && ty.is_none() {
            let principal = total - occupied;
            sheet.native_pool_principal_shannons += principal;
            capacity.native_pool_principal_shannons += principal;
            capacity.other_unoccupied_shannons -= principal;
        }
        let kind = ty.as_ref().and_then(|ty| programs.role(ty));
        let data = &cell.1;
        let Some(ty) = ty else { continue };
        let id = ty.calc_script_hash();
        let label = hex0x(id.as_slice());
        match kind {
            Some("asset") => {
                let value = asset_amount(cell)?;
                add(&mut assets, id.clone(), value)?;
                if data.len() == 16 {
                    owner_amount(&mut sheet.wallet_assets, &id, cell, value)?;
                }
            }
            Some("claims") if data.len() == 16 => {
                let vault = Hash::from_slice(&ty.args().raw_data()).context("invalid Claim vault identity")?;
                let ticket = amount(data, 0)?;
                ensure!(ticket > 0, "zero-amount Claim ticket");
                add(&mut claims, vault.clone(), ticket)?;
                owner_amount(&mut sheet.claim_holders, &vault, cell, ticket)?;
            }
            Some("claims") => {
                ensure!(data.len() == 88 && &data[..32] == network, "invalid Claim vault domain or layout");
                let asset = hash(data, 32)?;
                let supply = amount(data, 64)?;
                if asset == Hash::default() {
                    ensure!(total - occupied == supply, "native Claim supply differs from its own backing");
                    sheet.native_claim_backing_shannons += supply;
                    capacity.native_claim_backing_shannons += supply;
                    capacity.other_unoccupied_shannons -= supply;
                } else {
                    reserves.take(point, 1, &cell.0, &id, &asset, supply)?;
                }
                ensure!(vaults.insert(id, supply).is_none(), "duplicate live Claim vault");
                sheet.claim_vaults.insert(
                    label,
                    VaultAccount {
                        asset_type_hash: (asset != Hash::default()).then(|| hex0x(asset.as_slice())),
                        supply,
                        revision: word(data, 80)?,
                    },
                );
            }
            Some("concentrated-pool") => {
                ensure!(data.len() == 504 && &data[64..96] == network, "invalid concentrated pool domain or layout");
                let accounts = [PoolAccount::read(data, 0)?, PoolAccount::read(data, 1)?];
                for (side, account) in accounts.iter().enumerate() {
                    reserves.take(point, 1 + side as u32, &cell.0, &id, &hash(data, 32 * side)?, account.total())?;
                }
                let state = RangeBalance {
                    data,
                    tick: word(data, 216)?,
                    active: amount(data, 224)?,
                    position_fees: [accounts[0].position_fees, accounts[1].position_fees],
                    ..RangeBalance::default()
                };
                ensure!(range.insert(id, state).is_none(), "duplicate concentrated pool state");
                sheet.pool_accounts.insert(label, accounts);
            }
            Some("concentrated-position") => {
                ensure!(data.len() == 176 && hash(data, 32)? == cell.0.lock().calc_script_hash(), "invalid Position owner or layout");
                ensure!(positions.insert(id, data.as_slice()).is_none(), "duplicate live Position Type");
            }
            Some("concentrated-fee-policy") => {
                ensure!(fee_policies.insert(id, data.as_slice()).is_none(), "duplicate live fee policy");
            }
            Some("concentrated-fee-vault") => {
                let treasury = read_fee_vault(&mut reserves, point, cell, &ty, &id, network)?;
                ensure!(fee_vaults.insert(hash(data, 0)?, treasury).is_none(), "multiple live treasuries name the same pool");
            }
            Some("concentrated-extension") => {
                ensure!(
                    data.len() == 280 && &data[32..64] == network && &data[..32] == ty.args().raw_data().as_ref(),
                    "invalid extension vault domain or layout"
                );
                let balances = [amount(data, 248)?, amount(data, 264)?];
                for (side, balance) in balances.into_iter().enumerate() {
                    reserves.take(point, 1 + side as u32, &cell.0, &id, &hash(data, 64 + 32 * side)?, balance)?;
                }
                ensure!(sheet.extension_accounts.insert(label, balances).is_none(), "duplicate live extension vault");
            }
            Some("lp") => {
                ensure!(data.len() == 80, "unknown LP share layout");
                add(&mut actual_shares, id, amount(data, 0)?)?;
            }
            _ if lock_role == Some("pool") => {
                ensure!(data.len() == 264 && &data[160..192] == network, "invalid constant-product pool domain or layout");
                let balances = [amount(data, 208)?, amount(data, 224)?];
                for (side, balance) in balances.into_iter().enumerate() {
                    reserves.take(point, 1 + side as u32, &cell.0, &id, &hash(data, 32 + 32 * side)?, balance)?;
                }
                ensure!(declared_shares.insert(hash(data, 96)?, amount(data, 240)?).is_none(), "duplicate LP pool supply");
                ensure!(sheet.legacy_pool_reserves.insert(label, balances).is_none(), "duplicate live constant-product pool");
            }
            _ => {}
        }
    }
    for (identity, pool) in &range {
        if word(pool.data, 168)? == 3 {
            let (vault, treasury) = fee_vaults.remove(identity).context("external-treasury pool lacks its live vault")?;
            let policy = fee_policies.get(&hash(pool.data, 128)?).context("external treasury lacks its live fee policy")?;
            ensure!(
                vault[96..160] == pool.data[..64]
                    && vault[32..64] == pool.data[128..160]
                    && word(vault, 288)? == word(pool.data, 176)?
                    && policy.len() == 96
                    && &policy[..32] == network
                    && vault[160..192] == policy[64..96]
                    && amount(pool.data, 336)? == 0
                    && amount(pool.data, 352)? == 0,
                "external treasury differs from its pool, policy or beneficiary, or fees are counted in both"
            );
            sheet.protocol_treasuries.insert(hex0x(identity.as_slice()), treasury);
        }
    }
    ensure!(fee_vaults.is_empty(), "external treasury lacks its own live pool");
    for (identity, position) in positions {
        let pool_identity = hash(position, 0)?;
        let pool = range.get_mut(&pool_identity).context("live Position has no live pool")?;
        let lower = word(position, 64)?;
        let upper = word(position, 72)?;
        ensure!(lower < upper, "empty Position range");
        let liquidity = amount(position, 80)?;
        let fees = [amount(position, 128)?, amount(position, 144)?];
        if (lower..upper).contains(&pool.tick) {
            pool.open_liquidity += liquidity;
        }
        for (owed, fee) in pool.owed.iter_mut().zip(fees) {
            *owed += fee;
        }
        sheet.positions.insert(
            hex0x(identity.as_slice()),
            PositionAccount {
                pool_type_hash: hex0x(pool_identity.as_slice()),
                owner_lock_hash: hex0x(&position[32..64]),
                range: [lower, upper],
                liquidity,
                crystallized_fees: fees,
            },
        );
    }
    ensure!(assets == *issued, "live fungible assets do not equal cumulative authorized issuance");
    ensure!(custody == reserves.allocated, "live reserve is missing its owning balance sheet");
    ensure!(range.values().all(|pool| pool.active == pool.open_liquidity), "active liquidity differs from live Position ranges");
    ensure!(
        range.values().all(|pool| (0..2).all(|side| pool.owed[side] <= pool.position_fees[side])),
        "crystallized Position fees exceed their own pool allocation"
    );
    ensure!(claims.iter().all(|(key, supply)| vaults.get(key) == Some(supply)), "Claim tickets lack their own vault backing");
    ensure!(
        vaults.iter().all(|(key, supply)| claims.get(key).copied().unwrap_or(0) == *supply),
        "vault supply differs from live tickets"
    );
    ensure!(actual_shares == declared_shares, "live LP shares do not reconcile with their own pool");
    sheet.assets = assets.into_iter().map(|(id, total)| (hex0x(id.as_slice()), total)).collect();
    sheet.share_supply = actual_shares.into_iter().map(|(id, total)| (hex0x(id.as_slice()), total)).collect();
    sheet.other_unoccupied_shannons =
        sheet.capacity_shannons - sheet.occupied_shannons - sheet.native_claim_backing_shannons - sheet.native_pool_principal_shannons;
    Ok(sheet)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_reserve_requires_physical_principal() -> Result<()> {
        let code = Hash::from_slice(&[1; 32])?;
        let programs = Programs(BTreeMap::from([(code.clone(), "reserve".to_owned())]));
        let origin = Hash::from_slice(&[2; 32])?;
        let owner = packed::CellOutput::default();
        let asset = Hash::default();
        let mut data = 100u128.to_le_bytes().to_vec();
        data.extend(origin.as_slice());
        data.extend(owner.lock().calc_script_hash().as_slice());
        data.extend(asset.as_slice());
        let args = ckb_types::bytes::Bytes::copy_from_slice(&ckb_blake2b256(&data[16..])?);
        let lock = packed::Script::new_builder().code_hash(code).hash_type(4u8).args(args.pack()).build();
        let storage = (8 + 33 + 32 + data.len()) as u64 * SHANNONS as u64;
        let reserve = |principal| packed::CellOutput::new_builder().lock(lock.clone()).capacity(storage + principal).build();
        let parent = packed::OutPoint::new(origin.clone(), 0);
        let child = packed::OutPoint::new(origin.clone(), 1);
        let mut live = Live::new();
        live.insert(child.clone(), (reserve(100), data.clone()));
        let check = |live: &Live| {
            Reserves { programs: &programs, live, allocated: Default::default() }
                .take(&parent, 1, &owner, &origin, &asset, 100)
                .map(|_| ())
        };
        check(&live)?;
        live.insert(child, (reserve(99), data));
        assert!(check(&live).is_err_and(|error| error.to_string().contains("native reserve does not equal")));
        Ok(())
    }

    #[test]
    fn protocol_vault_cannot_count_a_sibling_from_another_vault() -> Result<()> {
        let [asset_code, reserve_code, state_code, vault_code] = [1, 2, 3, 4].map(|id| Hash::from_slice(&[id; 32]).unwrap());
        let programs = Programs(BTreeMap::from([
            (asset_code.clone(), "asset".to_owned()),
            (reserve_code.clone(), "reserve".to_owned()),
            (state_code.clone(), "concentrated-state-lock".to_owned()),
            (vault_code.clone(), "concentrated-fee-vault".to_owned()),
        ]));
        let script = |code: &Hash, args: &[u8]| {
            packed::Script::new_builder()
                .code_hash(code.clone())
                .hash_type(4u8)
                .args(ckb_types::bytes::Bytes::copy_from_slice(args).pack())
                .build()
        };
        let pool = [5; 32];
        let network = [6; 32];
        let ty = script(&vault_code, &pool);
        let identity = ty.calc_script_hash();
        let lock = script(&state_code, identity.as_slice());
        let [a, b] = [7, 8].map(|id| script(&asset_code, &[id; 32]));
        let output = |lock: packed::Script, ty: packed::Script| {
            packed::CellOutput::new_builder().capacity(1_000 * SHANNONS as u64).lock(lock).type_(Some(ty).pack()).build()
        };
        let mut data = vec![0; 336];
        data[..32].copy_from_slice(&pool);
        data[64..96].copy_from_slice(&network);
        data[96..128].copy_from_slice(a.calc_script_hash().as_slice());
        data[128..160].copy_from_slice(b.calc_script_hash().as_slice());
        data[192..224].copy_from_slice(reserve_code.as_slice());
        data[304..320].copy_from_slice(&2u128.to_le_bytes());
        data[320..336].copy_from_slice(&4u128.to_le_bytes());
        let vault = (output(lock.clone(), ty.clone()), data);
        let reserve = |asset: &packed::Script, balance: u128, parent: &[u8]| -> Result<Cell> {
            let data =
                [balance.to_le_bytes().as_slice(), parent, lock.calc_script_hash().as_slice(), asset.calc_script_hash().as_slice()]
                    .concat();
            let lock = script(&reserve_code, &ckb_blake2b256(&data[16..])?);
            Ok((output(lock, asset.clone()), data))
        };
        let origin = Hash::from_slice(&[9; 32])?;
        let point = |index| packed::OutPoint::new(origin.clone(), index);
        let mut live =
            Live::from([(point(1), reserve(&a, 2, identity.as_slice())?), (point(2), reserve(&b, 4, identity.as_slice())?)]);
        let check = |live: &Live| {
            let mut reserves = Reserves { programs: &programs, live, allocated: Default::default() };
            read_fee_vault(&mut reserves, &point(0), &vault, &ty, &identity, &network).map(|(_, treasury)| treasury.balances)
        };
        assert_eq!(check(&live)?, [2, 4]);

        live.insert(point(2), reserve(&b, 4, &[10; 32])?);
        assert!(check(&live).is_err_and(|error| error.to_string().contains("reserve custody points outside")));
        Ok(())
    }

    #[test]
    fn equal_native_totals_cannot_cover_a_different_vault() -> Result<()> {
        let code = Hash::from_slice(&[1; 32])?;
        let programs = Programs(BTreeMap::from([(code.clone(), "claims".to_owned())]));
        let origin = Hash::from_slice(&[2; 32])?;
        let network = [3; 32];
        let script = |args: &[u8]| {
            packed::Script::new_builder()
                .code_hash(code.clone())
                .hash_type(4u8)
                .args(ckb_types::bytes::Bytes::copy_from_slice(args).pack())
                .build()
        };
        let cell = |ty: packed::Script, data: Vec<u8>, principal: u64| -> Cell {
            let storage = 8 + 33 + 33 + ty.args().raw_data().len() + data.len();
            let output = packed::CellOutput::new_builder()
                .capacity(storage as u64 * SHANNONS as u64 + principal)
                .type_(Some(ty).pack())
                .build();
            (output, data)
        };
        let build = |tickets: [u128; 2]| -> Live {
            let mut live = Live::new();
            for (index, ticket) in tickets.into_iter().enumerate() {
                let vault = script(&[index as u8; 32]);
                let claim = script(vault.calc_script_hash().as_slice());
                let mut data = network.to_vec();
                data.extend_from_slice(&[0; 32]);
                data.extend_from_slice(&100u128.to_le_bytes());
                data.extend_from_slice(&0u64.to_le_bytes());
                live.insert(packed::OutPoint::new(origin.clone(), 2 * index as u32), cell(vault, data, 100));
                live.insert(
                    packed::OutPoint::new(origin.clone(), 2 * index as u32 + 1),
                    cell(claim, ticket.to_le_bytes().to_vec(), 0),
                );
            }
            live
        };
        let valid = snapshot(&programs, &build([100, 100]), &Balances::new(), &network)?;
        assert_eq!(valid.native_claim_backing_shannons, 200);
        let invalid = snapshot(&programs, &build([80, 120]), &Balances::new(), &network);
        assert!(invalid.is_err_and(|error| error.to_string().contains("Claim tickets lack their own vault backing")));
        Ok(())
    }
}
