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

The reference reserves remain fixed throughout this latency measurement.

## Confirmed pool and maker inventory

The `fiber-rfq-rebalance` lane starts a private CKB 0.210.0 node from
commit `2592ddf0502cd4adfe886db893cccc866db3c60f`. It installs the
pinned Fiber development contracts in the genesis slots used by the
two Fiber peers. The existing finance SDK deploys the native pool
contracts, issues the exact token used by the token channel, and
initializes the pool with 500 CKB and 500,000 token units. The RFQ
reference binds the pool state, native reserve and token reserve
OutPoints to the selected CKB tip. The runner checks those three Cells
before and after the off-chain fills.

In each assurance mode, four fills sold 995 token units apiece for
1 CKB per fill. Cooperative closure delivered the settled Maker
balances to their existing wallet Lock. The rebalance spent those two
closing outputs and the original pool Cells in a signed exact-output
swap. It bought back 3,980 token units, restoring the Maker's token
inventory from 16,020 to 20,000. The pool ended with 504.02400703 CKB
and 496,020 token units.

The Maker received 4 CKB across the four fills and paid 4.02400703 CKB
to replenish the inventory. For these fixed-tip quotes, the difference
was 0.02400703 CKB before the rebalance fixture's 1 CKB network fee and
the closing fees. The quote measures the marginal trade from one pool
state. Replenishing the aggregate inventory moves further along the
pool curve. The SDK carries the actual token wallet Cell capacity
forward into its rebalance output. The Maker's closing token Cell
carried 180.99999233 CKB.

| Assurance | Rebalance cycles | Transaction bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Developer | 3,005,328 | 2,438 | 313 |
| Architect | 3,007,103 | 2,438 | 313 |
| Fixture ceiling | 5,000,000 | 8,192 | 1,024 |

The two runs used matching deployed ELFs. An independent balance
calculation decoded the signed pool and wallet Cells and matched the
reserves, capacity preservation, and exact-output input amount in each
run. Both Developer frozen-source bundle reports reproduced, and
standalone production verification checked all five deployed Architect
ELFs. The ordinary native-pool lane also passed on its CKB 0.207.0 pin.

A paired rerun on CellScript `7dff15783da85e7d642bf5ae498538161875013d`
reconciled the same four fills, the 3,980-unit replenishment and the
402,400,703-shannon input from the signed Cells. Its Developer and
Architect rebalance transactions used the closing wallet OutPoints from
their respective Fiber peers. Each signed transaction occupied 2,438
bytes, with 313 witness bytes. All five deployed ELFs matched byte for
byte. Developer measured 3,024,131 cycles and Architect measured 2,995,769.

| Evidence SHA-256 | Developer | Architect |
| --- | --- | --- |
| Node report | `36bd20675bcd3a0e950b9118ac9f251440e366c467eac0da7c16dcfce4de6f6c` | `913987b8d4064a152b134cede72407d69d3541c7ce4052d8cb861094251aff93` |
| RFQ report | `d0e0767c7f8d087c3435edb344150b08eecdd75280f75bab2b15b9442d4c6db3` | `5461c7d53439ae6bcc07f9d5f3d03bd8bbabdc62266bb7f6de32790064445789` |

Place the pinned Fiber checkout at `$FIBER_RUNTIME/fiber` and the
verified FNN binary at `$FIBER_RUNTIME/bin/fnn`. Build the RFQ example
and install its binary at `$FIBER_RUNTIME/bin/finance_rfq`. Use fresh
run directories for the two assurance modes.

```bash
cargo build --locked -p cellscript-fiber-adapter --example finance_rfq
cp target/debug/examples/finance_rfq "$FIBER_RUNTIME/bin/finance_rfq"
for assurance in compiled independent; do
  cargo run --locked -p cellscript-ckb-sdk-builder-example --example finance_node -- \
    --lane fiber-rfq-rebalance --fiber-runtime "$FIBER_RUNTIME" \
    --ckb-repo "$CKB_0210_CHECKOUT" --ckb-bin "$CKB_0210_BINARY" --cellc "$CELLC" \
    --artifact-assurance "$assurance" --run-dir "target/fiber-rebalance-$assurance" || exit
done
```

## Integration choice and capital limits

Use the direct RFQ flow for a trader and maker with recurring demand.
The maker prices from a confirmed AMM state and sizes the response against
usable channel balances. The trader and maker retain their own wallet and
channel keys. An off-chain matcher can select a maker and deliver the quote.
The two participants still create and settle their respective invoices.
The measured driver performs both roles through separate loopback RPC
endpoints and completes each quote before starting the next.
[Fiber hold invoices](https://www.fiber.world/docs/concept/payments/hold-invoice) · [RFQ example](../../../crates/cellscript-fiber-adapter/examples/finance_rfq.rs)

A Fiber channel carries CKB or one UDT identified by its Type Script.
One payment and its invoice name one asset. The two-asset RFQ therefore
pairs two invoices across the two directional balances. Upstream's
Cross-Chain Hub covers compatible Fiber and Bitcoin Lightning payments
using a configured wrapped BTC UDT. The CKB-native quote uses the trade
asset's exact Type Script and runs within Fiber. New channels in the
pinned v0.10.1 release use V2 messaging between compatible peers.
[Pinned channel RPC](https://github.com/nervosnetwork/fiber/blob/v0.10.1/crates/fiber-lib/src/rpc/README.md#method-open_channel) · [Fiber invoice fields](https://www.fiber.world/docs/concept/payments/invoice-guide) · [Cross-Chain Hub](https://www.fiber.world/docs/res/cross-chain-htlc) · [Fiber v0.10.1](https://github.com/nervosnetwork/fiber/releases/tag/v0.10.1)

For repeated quotes of the same size, a balance-only ceiling is the
smaller of the trader's outbound CKB divided by the quote debit and the
maker's outbound UDT divided by the quote credit, with both divisions
rounded down. Use the spendable directional balances after pending
payments and applicable reserves and fees. Through a routed payment,
each hop needs capacity in its payment direction. Multi-part payments
can combine existing directional capacity. A circular rebalance moves
capacity between channels carrying the same asset.
[Fiber liquidity documentation](https://www.fiber.world/docs/concept/liquidity/overview)

| Measured fixture | Balance-only CKB ceiling | Balance-only UDT ceiling | Completed fills | Maker's initial outbound UDT used |
| --- | ---: | ---: | ---: | ---: |
| Direct latency run | 1,968 | 15 | 12 | 79.0% |
| RFQ from a confirmed pool | 900 | 20 | 4 | 19.9% |

The ceilings come from the starting balances in the recorded samples.
They describe fixed-price inventory capacity. Concurrent quotes and
routed throughput remain unmeasured. The direct sample amortized funding
and closing transactions across 12 fills. Its token channel also
committed 362 CKB of capacity alongside the token inventory. After the
confirmed-pool run, the maker recovered inventory into a wallet by
closing its channels and buying 3,980 units on chain. Restocking cost
1.02400703 CKB more than the fills returned, including the fixture's
rebalance fee and excluding closure fees. Bringing the replenished
inventory back into Fiber requires channel funding. A quote intended to
cover the full round trip needs to account for cumulative price impact,
funding and settlement fees, and the time that capacity remains committed.

## Paired regression

The RFQ and inventory lane was rerun on CellScript
`0d669073223797d8f7bd6b16405a4151f75c1b9f` with the same Fiber and
CKB 0.210.0 pins. Both modes sold 3,980 token units and spent
402,400,703 shannons to restore the maker's original 20,000 units.
Each signed rebalance consumed the closure OutPoints produced by its
own run. The independent ledger reconciled both sets of closure Cells,
pool reserves, wallet outputs and resource ceilings. Both Developer
bundles replayed exactly. All five deployed Architect ELFs matched the
Developer bytes and passed standalone production and source verification.

| Assurance | Rebalance cycles | Signed bytes | Witness bytes |
| --- | ---: | ---: | ---: |
| Developer | 2,992,563 | 2,438 | 313 |
| Architect | 2,991,033 | 2,438 | 313 |

| Report SHA-256 | Developer | Architect |
| --- | --- | --- |
| Node | `73546cb115d5e1dac99feb723ac02aba96b9449fbeb6755bfc3f1c23337f7f8c` | `0e32f6c0bd29d15d5ea54d979c932861bf83f7f5b1e757bf99a6c96136dc3176` |
| RFQ | `1aa2e577708e7dc2c92c558d3ee10adfb5e2698fcf34c75a0ff5a66204738404` | `6c92d958793cefeb73a3a04a792ea57ba9d77934b5f8846b102f530f0022617d` |

The same lane exercised the standalone native pool Recipe on
`d00ab83f76e8ea3c65cd7162dfbabc8ecaf7784f`. In each mode the
Recipe rebuilt the signed rebalance from the actual closure outputs.
The independent ledger again matched the 3,980-unit restock and
402,400,703-shannon pool debit. Both frozen Developer bundles and all
five deployed Architect ELFs verified. The settlement used 3,017,794
Developer cycles and 2,978,971 Architect cycles, with 2,438 signed
bytes and 313 witness bytes in both modes. The Node report SHA-256
digests were
`c3233417b2f476408e67eced5296d25f910e10cdc9403200d23b4308ec9d885c`
for Developer and
`e1b7a31b95539c8f43bcb9be1c904345319e54c0b28976b0cf3605702c258078`
for Architect.
