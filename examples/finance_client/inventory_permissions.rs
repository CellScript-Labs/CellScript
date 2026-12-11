//! Build the policy-only successor data and witness for an inventory book.

use anyhow::{ensure, Context, Result};
use cellscript::{
    fixed_cell_builder::{encode_fixed_cell_data, fixed_cell_contracts},
    CompileMetadata, EntryWitnessArg,
};

pub const UPDATE_MODE: u64 = 30;

pub struct PermissionUpdate {
    pub prior_permissions: u64,
    pub permissions: u64,
    pub prior_revision: u64,
    pub next_revision: u64,
    pub book: Vec<u8>,
    pub configuration: Vec<u8>,
}

impl PermissionUpdate {
    pub fn prepare(metadata: &CompileMetadata, book: &[u8], config: &[u8], permissions: u64, ceiling: u64) -> Result<Self> {
        let contracts = fixed_cell_contracts(metadata)?;
        let mut book = contracts.get("InventoryBook").context("missing inventory book codec")?.decode_fields(book)?;
        let mut config = contracts.get("InventoryConfig").context("missing inventory configuration codec")?.decode_fields(config)?;
        let prior_permissions = u64::from_le_bytes(book_word(&config, "permissions")?);
        let prior_revision = u64::from_le_bytes(book_word(&book, "revision")?);
        let next_revision = prior_revision.checked_add(1).context("inventory book revision is exhausted")?;
        ensure!(permissions != prior_permissions, "inventory permissions are already active");
        ensure!(permissions & !ceiling == 0, "inventory permissions exceed the deployment ceiling");
        for (callback, grant) in [(1 << 6, 1 << 10), (1 << 7, 1 << 11), (1 << 3, 1 << 12), (1 << 5, 1 << 13)] {
            ensure!(permissions & grant == 0 || permissions & callback != 0, "inventory result permission needs its callback");
        }
        let revision_bytes = next_revision.to_le_bytes();
        let permission_bytes = permissions.to_le_bytes();
        book.insert("revision", &revision_bytes);
        config.insert("permissions", &permission_bytes);
        let book = encode_fixed_cell_data(metadata, "InventoryBook", &book.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())?;
        let configuration =
            encode_fixed_cell_data(metadata, "InventoryConfig", &config.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())?;
        Ok(Self { prior_permissions, permissions, prior_revision, next_revision, book, configuration })
    }

    pub fn witness_args(&self) -> Vec<EntryWitnessArg> {
        let mut args =
            [UPDATE_MODE, self.permissions, self.prior_revision, 0, 0, 0, 0].into_iter().map(EntryWitnessArg::U64).collect::<Vec<_>>();
        args.push(EntryWitnessArg::Hash([0; 32]));
        args
    }
}

fn book_word(fields: &std::collections::BTreeMap<&str, &[u8]>, name: &str) -> Result<[u8; 8]> {
    let bytes = *fields.get(name).with_context(|| format!("missing inventory {name}"))?;
    bytes.try_into().with_context(|| format!("wrong inventory {name} width"))
}
