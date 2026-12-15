# Fixed payload enum results on 0.40

[Issue 121](https://github.com/CellScript-Labs/CellScript/issues/121)
covers pure helpers called from another package. A 16-byte payload
requires 17 bytes once its tag is included. The caller owns the output
storage above the two-register limit. A second invocation must preserve
a live earlier result. The ABI in `enum_layouts` for these values is
`fixed-bytes-pointer-v1+caller-owned-return-v1`. The existing fixed result
record describes the hidden argument, copy ranges and caller storage.
No new source syntax is required.

## Linked measurements

The [VM fixture](../../../tests/zero_cost_abstractions/sum_results.rs)
resolves a producer and a consumer separately for each representation.
The producer returns a flag and fixed bytes, a direct enum, or the same
enum inside a record. The consumer calls twice, then checks both results.
The two cycle counts in each column are for empty then populated first
results. The second result is always empty. Stack and ELF sizes are bytes.

| Width | Shape | Standard cycles | Stack | ELF | Optimizations off cycles | Stack | ELF |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 17 | flat | 5322 / 5550 | 5776 | 2192 | 5379 / 5612 | 5776 | 2280 |
| 17 | direct | 4489 / 4883 | 5792 | 2240 | 4612 / 5006 | 5760 | 2288 |
| 17 | wrapped | 5887 / 6284 | 5952 | 2320 | 5984 / 6378 | 5952 | 2464 |
| 33 | flat | 6482 / 6902 | 5904 | 2224 | 6539 / 6964 | 5904 | 2312 |
| 33 | direct | 4889 / 5663 | 5920 | 2272 | 5010 / 5784 | 5856 | 2312 |
| 33 | wrapped | 7437 / 8214 | 6144 | 2344 | 7534 / 8308 | 6144 | 2488 |
| 66 | flat | 8878 / 9694 | 6192 | 2304 | 8935 / 9756 | 6192 | 2392 |
| 66 | direct | 5723 / 7278 | 6192 | 2352 | 5840 / 7395 | 6064 | 2376 |
| 66 | wrapped | 10643 / 12201 | 6544 | 2408 | 10740 / 12295 | 6544 | 2552 |

All 18 builds agreed on two success and two refusal exits. The successful
cases also ran with a stepped observer. It compared execution cycles and
checked the complete returned bytes at retained call sites before the
caller projected the payload. An accepted value has tag one, repeated
`x` bytes and a final `z`. The empty encoding is all zeroes. Each of the
three direct forms saved cycles relative to the flat control. With standard
optimization they used 48 more ELF bytes and 16, 16 and 0 more stack bytes
respectively. The record wrapper added work on both paths.
These small fixtures do not establish a cost bound for a protocol.

## Two concentrated liquidity quotes

The same VM fixture compiles the [finance library](../../../examples/finance/concentrated-math/src/lib.cell)
in two temporary packages. The second replaces only the `QuantityQuote`
declaration and its constructors with `Rejected` and `Accepted(u128)`.
Both callers keep the price live across a second call to `range_liquidity`.
The ranges span 0.75 to 1.25 in Q32 at a price of 1. Each row uses the same
amount for both assets. A dash means rejection. Zero is a valid payload.

| Tick | Amount | Price in Q32 | Liquidity | Record cycles | Enum at `8accde34` | Enum now |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 0 | 2,851,554,886 | 0 | 18,548 | 18,968 | 18,498 |
| 4,096 | 1 | 4,294,967,296 | 4 | 16,451 | 16,871 | 16,401 |
| 8,192 | 1,000,000,000,001 | 6,469,012,454 | – | 9,045 | 9,292 | 8,822 |
| 8,193 | 0 | – | 0 | 16,033 | 16,283 | 15,813 |
| Maximum u64 | Maximum u128 | – | – | 6,536 | 6,613 | 6,143 |

For a wide enum without linear payloads, the compiler now projects bound
fields only in the selected arm and skips wildcard fields. Literal and
nested patterns still test their fields. Both calls retain the full
caller-owned encoding. This saves 470 cycles on each row with standard
optimization. The enum ELF shrank from 5,552 to 5,432 bytes, matching the
record. Peak stack fell from 6,720 to 6,656 bytes against 6,704 for the
record. The test compares cycles and peak stack with the record on each row.

With optimizations off, the enum used 6,336 ELF bytes and 6,400 peak stack
bytes against 6,384 and 6,416 for the record. In both modes four
deliberately wrong expectations failed. The
observer checked both 17-byte returns at retained calls, including the
inactive payload and the distinction between zero and rejection.
This comparison leaves the deployed encoding and finance sources unchanged.

## Inlined binding

The local `require let` fixture accepts zero and the maximum `u128`, checks
a high-word mismatch and preserves error 91 on rejection. Standard
optimization leaves no fixed-result calls. Both successful inputs cost
4,652 cycles for the enum and 4,703 for the record. On the maximum input,
the enum uses a 208-byte frame and 5,584 peak stack bytes against 256
and 5,632 for the record. This fixture already inlined at `8accde34`.
With optimizations disabled each caller retains one call. A separate
fixture checks a literal discriminator, a wildcard fallback and a rejected
variant in both modes.

## Inlined Nervina Lock

The [native Lock replay](https://github.com/CellScript-Labs/cellscript-nervina-dex/tree/6184c4cc5134c4950974abaaa3f529d608230866/research/native-quantity-v17)
uses the [b6cbf49a compiler](https://github.com/CellScript-Labs/CellScript/commit/b6cbf49a0b373e8ba456c7d795afbe568fd09426).
The original helper compares the token amount itself. Both alternatives
return the amount and move that comparison into the caller. All three
inline completely. Each passed 14 cases and refused 21 with matching
numeric exits, packed transaction digests, resolved inputs, Script hashes
and syscall counts. The two assurance modes produced identical ELFs per
form. The table gives totals across the 35 cases in one mode.

| Form | Group cycles | Peak stack bytes | Lock frame bytes | ELF bytes |
| --- | ---: | ---: | ---: | ---: |
| Original boolean | 225,110 | 3,152 | 1,808 | 5,584 |
| Flat record | 237,359 | 3,760 | 2,416 | 6,208 |
| Direct enum | 225,061 | 3,152 | 1,808 | 5,576 |

The enum matched the boolean stack on every path and never exceeded
the record in cycles. Seven paths cost one cycle more than the boolean.
The [case deltas](https://github.com/CellScript-Labs/cellscript-nervina-dex/blob/6184c4cc5134c4950974abaaa3f529d608230866/research/native-quantity-v17/summary.json)
measure a source refactor on fixed inputs. They cannot attribute a
48-byte reduction to a particular compiler change. The [translation
rebuild](TRANSLATION_REPLAY.md#compiler-rebuild-and-targeted-replays)
keeps the unmodified application as a separate control.

## Ordered decoder errors

An inlined helper can return one of two distinct constant statuses or
the bytes from one runtime call. If the caller first excludes the first
status and then binds the successful variant, the compiler can use the
two original comparisons as the success predicates. The payload read
stays on the path where both checks passed. Its arguments, source location
and runtime failure remain attached to that read.

The [IR pass](../../../src/ir/enum_dispatch/guarded_results.rs) checks
the three incoming paths, the status and payload types, all uses of the
temporary result and the two enforcement claims. The error mapping must
follow the producer order. An extra consumer, identical statuses or a
different first mapping keeps the original dispatch. Whole-module effect
inference must agree after the rewrite. A retained call still transports
the canonical tagged bytes.

The [witness tests](../../../tests/structured_witness_views.rs) use a
two-byte prefix, a 32-byte payload and the success tag first. The direct
and optimized ELFs match. They check a change to the last byte, both
length failures and a read that extends one byte past the witness. The
same exits hold with branch fusion disabled and with all optional
optimizations disabled.

The [Perun control](https://github.com/CellScript-Labs/cellscript-perun/tree/def16a795c9cbc63ede5a590c43c55b8e59c4c94/research/checked-bytes-v17)
uses a canonical Lock Script and the error tag first. A separate trial
returns `FixedBytes32` directly, classifies total size at most 53 as
empty, rejects any other size except 85 and reads the exact argument on
success. The protocol maps the two failures to 19 and 13 before looking
for a matching input. This profile assumes a valid Script header. Keep
the general checked reader for data that can have a malformed header.

| Perun Funds, 13 transactions | Group cycles | Instructions | ECALLs | Peak stack bytes | ELF bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Direct enum on `4fefc88c` | 67,798 | 13,566 | 66 | 880 | 2,920 |
| Manual and existing size checks | 53,526 | 7,210 | 66 | 544 | 2,464 |
| Direct enum with guard forwarding | 53,526 | 7,210 | 66 | 544 | 2,464 |

Two runs matched every exit, trace and ELF byte across the last two
rows. The ELF SHA-256 is
`9c6cfb7e31268a8bb199854dc80b8dc4e1570cd77a0bcd89f282551d5ba67a30`.
The earlier `Read32.result` experiment still measures a separate record
wrapper. These measurements do not cover that wrapper or a deployed
program.

## Independent checks

The [mutation suite](../../../tests/artifact_checker/committed_aggregates.rs)
changes tag order, payload offsets, widths, the catalog, typed operation
order and buffer ownership. It also changes the actual machine instruction
for the copy length on each return, rebinding the artifact and sidecars.
The checker rejects a read before the defining call and a copy extending
one byte past the result. The VM observations test the returned contents
on the selected inputs. The structural checker does not prove arbitrary
business computations.

Run from the compiler root.

```sh
cargo test --locked -p cellscript --lib payload_enum
cargo test --locked -p cellscript --test artifact_checker --test zero_cost_abstractions sum_results -- --nocapture
cargo test --locked -p cellscript --test value_return_abi
```
