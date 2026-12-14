
struct BatchOperationWire has fixed, serializable {
    kind: u64, owner: u64, selector: u64, recipient: u64,
    amount: u64, bound: u64, price_limit: u128, closing_tick: u64,
    steps: u64, gross: u64, payout: u64,
}
struct MultiBatchOperationWire has fixed, serializable {
    operation: BatchOperationWire, pool: u64,
}
const BASE: u64 = encoded_size::<BatchOperationWire>();
const EXTENDED: u64 = encoded_size::<MultiBatchOperationWire>();
