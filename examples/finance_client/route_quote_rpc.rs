//! Read-only freshness observation for the exact inputs of a route quote.

use super::{cell_index::BlockRef, route_search::ChainSnapshot};
use cellscript_ckb_adapter::ProtocolBundleLiveCellObservation;
use ckb_sdk::rpc::{CkbRpcClient, RpcError};
use ckb_types::packed::{CellOutput, OutPoint};

#[derive(Debug, Eq, PartialEq)]
pub enum QuoteFreshness {
    Current,
    WrongNetwork,
    TipChanged(BlockRef),
    InputUnavailable(OutPoint),
    InputChanged(OutPoint),
}

pub fn observe_freshness(
    client: &CkbRpcClient,
    origin: ChainSnapshot,
    inputs: &[ProtocolBundleLiveCellObservation],
) -> Result<QuoteFreshness, RpcError> {
    if !client.get_block_hash(0u64.into())?.is_some_and(|genesis| genesis.as_bytes() == origin.genesis) {
        return Ok(QuoteFreshness::WrongNetwork);
    }
    let expected = BlockRef { hash: origin.tip, height: origin.height };
    let tip = observed_tip(client)?;
    if tip != expected {
        return Ok(QuoteFreshness::TipChanged(tip));
    }
    let mut result = QuoteFreshness::Current;
    for input in inputs {
        let response = client.get_live_cell_with_include_tx_pool(input.out_point.clone().into(), true, true)?;
        let Some(cell) = response.cell.filter(|_| response.status == "live") else {
            result = QuoteFreshness::InputUnavailable(input.out_point.clone());
            break;
        };
        if CellOutput::from(cell.output) != input.output || cell.data.is_none_or(|data| data.content.into_bytes() != input.data) {
            result = QuoteFreshness::InputChanged(input.out_point.clone());
            break;
        }
    }
    let tip = observed_tip(client)?;
    Ok(if tip == expected { result } else { QuoteFreshness::TipChanged(tip) })
}

fn observed_tip(client: &CkbRpcClient) -> Result<BlockRef, RpcError> {
    let tip = client.get_tip_header()?;
    Ok(BlockRef { hash: tip.hash.into(), height: tip.inner.number.value() })
}
