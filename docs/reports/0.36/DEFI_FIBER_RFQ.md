# Fiber RFQ with a CellScript finance asset

The first integration uses a direct quote between a trader and a maker.
They open two Fiber channels between their own nodes, one for native
CKB and one for the exact Type Script used by the CellScript finance
asset. The maker computes the offered amount with the existing
constant-product SDK quote. The two counterparties then use the released
Fiber hold-invoice operations to settle each side of that quote.
[Fiber hold invoices](https://www.fiber.world/docs/concept/payments/hold-invoice) · [CellScript quote implementation](../../../examples/finance_client/quote.rs)

| Approach | Fit for the first integration |
| --- | --- |
| RFQ and market making | A separately funded maker can quote the trader directly. Both channel balances bound the number and size of fills. The maker ties each quote to the amounts they can deliver from existing inventory. |
| Cross-asset exchange | Fiber invoices describe one asset each. The fixture pairs a native invoice and a token invoice, with one payment hash across the two distinct senders. Fiber's Cross-Chain Hub serves its Fiber and Lightning workflow. |
| Off-chain matching | A matcher can select a counterparty and pass through the two amounts. The first fixture has two peers and a single outstanding quote. |
| Channel liquidity management | The experiment uses the release's ordinary channel funding, payment and shutdown operations. Both counterparties provide CKB for channel funding, including the token channel. Liquidity can move between the peers as the channel balances change. |
| On-chain AMM inventory rebalancing | The existing native pool builder can trade from wallet Cells. A channel close returns the settled balance to the corresponding wallet, where it becomes available to that builder. The fixture treats this as a separate on-chain operation. |

[Fiber v0.10.1](https://github.com/nervosnetwork/fiber/releases/tag/v0.10.1) · [Fiber invoice assets](https://www.fiber.world/docs/concept/payments/invoice-guide) · [CellScript native pool](../../../examples/ckb-sdk-builder/README.md#native-ckb-pool-custody)

The trader holds the preimage until their token invoice is received.
They settle that invoice first. The maker reads the preimage returned by
their completed outgoing payment and uses it to settle the CKB invoice.
Each node retains its own channel and wallet keys. The development driver
calls the two independent loopback RPC endpoints to exercise both roles.
It also cancels one held CKB invoice and verifies the restored channel
balances before measuring fills. The fixture observes this successful
exchange sequence and the early cancellation. Closing a channel or
unwinding an interrupted exchange has its own timing and capacity costs.

## Reproduction

Use a private CKB development chain and two Fiber nodes. The measured
configuration uses Fiber commit `d9b6bbd74faf5b168244e3ddea5b6762a04e0a71`
and CKB 0.210.0 at `2592ddf`. The x86-64 Linux portable archives have
SHA-256 `a60206ba5f7056ba939cb889c9468f9892f9279c4e735ff3cdd555a692586bd7`
for Fiber and
`f7ea14476229883153eaef2f96aa3ae9e67c6f7254fe642aa06014cc6333d017`
for CKB.
[Fiber development fixture](https://github.com/nervosnetwork/fiber/blob/v0.10.1/docs/dev/README.md) · [CKB v0.210.0](https://github.com/nervosnetwork/ckb/releases/tag/v0.210.0)

Use the upstream development chain specification with the accepted
`asset.elf` from a CellScript finance node run in the fixture's
`simple_udt` contract slot. Initialize only this UDT with the fixture's
issuer, minting 1,000,000,000,000 units and transferring 100,000,000,000
to each peer. Set the initializer's RPC URL to the private CKB node. The
test opens a private CKB channel funded by the trader with 20,000 CKB and
a private token channel funded by the maker with 25,000,000,000 token
units. Supply the exact token Script from the token channel in the
reference JSON. The reference needs `reserve_shannons`,
`reserve_token_units`, `total_lp`, `fee_bps` and the `token` object with
`code_hash`, `hash_type` and `args`.
[Finance node artifact generation](../../../examples/ckb-sdk-builder/README.md#concentrated-pool-node-fixture)

```bash
cargo run --locked -p cellscript-fiber-adapter --example finance_rfq -- \
  --trader-rpc "$TRADER_FIBER_RPC" --maker-rpc "$MAKER_FIBER_RPC" \
  --ckb-rpc "$FIBER_DEV_CKB_RPC" --reference reference.json \
  --input-shannons 1000000000 --minimum-token-units 990000000 --trades 12
```

The command exercises the two already funded nodes and prints JSON.
It records each outgoing payment hash, settlement duration, routing
fees, and balances visible from both sides of both channels. Capture
the exact RPC ports of the disposable nodes before running it.

## Local node results

The deployed finance asset ELF has SHA-256
`6052380772698d57fe1ed530e48a2fde8783e3b98f25da090aa4e8917370176f`.
CKB committed issuance, wallet transfers and both channel deposits. All
12 RFQs then settled at the same CKB tip. Each traded 1,000,000,000
shannons for 995,896,767 token units, using reference reserves of
900,000,000,000 units per asset and a 30 basis point pool fee. Both
Fiber nodes reported zero routing fees on the direct channels. The
median settlement time was 264.9 ms and the maximum was 265.7 ms in this
sequential loopback sample. The timer starts with the first payment
submission and ends with the second outgoing payment confirmed. Funding
confirmation, invoice construction and channel closure have separate
costs.

| Channel balance | Trader before | Trader after | Maker before | Maker after |
| --- | ---: | ---: | ---: | ---: |
| CKB, shannons | 1,968,000,000,000 | 1,956,000,000,000 | 22,000,000,000 | 34,000,000,000 |
| Token, base units | 9,871,580,343 | 21,822,341,547 | 15,128,419,657 | 3,177,658,453 |

The RFQ report has SHA-256
`137a692d7f4abcf8da6dd2bb64359898475842a62d999b7d04b895a9e4b0af91`.

The two cooperative closures spent the original funding OutPoints and
confirmed at blocks 222 and 233. Both transactions paid their outputs to
the respective peer wallet Locks. The token close returned exactly
21,822,341,547 units to the trader and 3,177,658,453 to the maker.
The token channel locked 362 CKB alongside its 25,000,000,000 token
units, with 181 CKB contributed by each side.
The on-chain fees were 528 shannons for the CKB channel and 767 for
the token channel. The closure report, including the signed transactions,
has SHA-256
`933ef11c28956cb076c584c34aa6130072a513976972652a0b881a7caab2a4f7`.

The reference reserves remain fixed throughout the latency measurement.
The next integration acceptance case needs a confirmed native pool on
the same chain, a quote tied to its live reserve Cells and a maker
rebalance using the existing native pool builder. Its acceptance
criterion is agreement between wallet proceeds, authenticated pool
successors and the before-and-after channel inventory.
