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
| 17 | direct | 4959 / 5353 | 5856 | 2360 | 5068 / 5462 | 5824 | 2384 |
| 17 | wrapped | 6357 / 6754 | 6016 | 2440 | 6440 / 6834 | 6016 | 2560 |
| 33 | flat | 6482 / 6902 | 5904 | 2224 | 6539 / 6964 | 5904 | 2312 |
| 33 | direct | 5743 / 6517 | 6016 | 2392 | 5850 / 6624 | 5952 | 2408 |
| 33 | wrapped | 8291 / 9068 | 6240 | 2464 | 8374 / 9148 | 6240 | 2584 |
| 66 | flat | 8878 / 9694 | 6192 | 2304 | 8935 / 9756 | 6192 | 2392 |
| 66 | direct | 7369 / 8924 | 6368 | 2472 | 7472 / 9027 | 6240 | 2472 |
| 66 | wrapped | 12289 / 13847 | 6720 | 2528 | 12372 / 13927 | 6720 | 2648 |

All 18 builds agreed on two success and two refusal exits. The successful
cases also ran with a stepped observer. It compared execution cycles and
checked the complete returned bytes at retained call sites before the
caller projected the payload. An accepted value has tag one, repeated
`x` bytes and a final `z`. The empty encoding is all zeroes. Each of the
three direct forms saved cycles relative to the flat control. They used
more stack and a larger ELF. The record wrapper added work on both paths.
These small fixtures do not establish a cost bound for a protocol.

## Two concentrated liquidity quotes

The same VM fixture compiles the [finance library](../../../examples/finance/concentrated-math/src/lib.cell)
in two temporary packages. The second replaces only the `QuantityQuote`
declaration and its constructors with `Rejected` and `Accepted(u128)`.
Both callers keep the price live across a second call to `range_liquidity`.
The ranges span 0.75 to 1.25 in Q32 at a price of 1. Each row uses the same
amount for both assets. A dash means rejection. Zero is a valid payload.

| Tick | Amount | Price in Q32 | Liquidity | Record cycles | Enum cycles |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 0 | 0 | 2,851,554,886 | 0 | 18,548 | 18,968 |
| 4,096 | 1 | 4,294,967,296 | 4 | 16,451 | 16,871 |
| 8,192 | 1,000,000,000,001 | 6,469,012,454 | – | 9,045 | 9,292 |
| 8,193 | 0 | – | 0 | 16,033 | 16,283 |
| Maximum u64 | Maximum u128 | – | – | 6,536 | 6,613 |

The table uses standard optimization. The enum caller and provider together
used 5,552 ELF bytes and 6,720 peak stack bytes, up 120 and 16 respectively.
With optimizations off, the enum added 48 ELF bytes and 48 peak stack
bytes. In both modes four deliberately wrong expectations failed. The
observer checked both 17-byte returns at retained calls, including the
inactive payload and the distinction between zero and rejection.
This comparison leaves the deployed encoding and finance sources unchanged.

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
