//! CKB RPC bridge for the read-only finance Cell index.

use super::cell_index::{BlockRef, CellIndex, SyncError};
use ckb_sdk::rpc::{CkbRpcClient, RpcError};
use ckb_types::H256;

pub fn sync_node_tip(index: &mut CellIndex, client: &CkbRpcClient, fetch_limit: usize) -> Result<BlockRef, SyncError<RpcError>> {
    let tip = client.get_tip_header().map_err(SyncError::Fetch)?;
    let selected = BlockRef { hash: tip.hash.into(), height: tip.inner.number.value() };
    index.sync_to(selected, fetch_limit, |hash| client.get_block(H256::from(hash)).map(|block| block.map(Into::into)))?;
    Ok(selected)
}
