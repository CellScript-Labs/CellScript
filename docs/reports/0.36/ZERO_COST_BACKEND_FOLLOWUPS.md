# Backend follow-ups after abstraction convergence

## Induction storage and scaled array addresses

The 32-round aligned composition used 107,736 CKB-VM cycles with shared
helper lowering and 105,524 cycles with the explicit counterpart at
`cdb9bd6f7`. The execution trace attributes the difference principally to
loop branches, stack loads and stores, and scaled addressing.

A separate reassembly experiment kept the cursor in a register and saved 835
cycles and 12 bytes against its matched reassembly baseline. Retaining a stack
mirror saved 385 cycles and four bytes. The audited mirror experiment rejected
register clobbers, intervening aliases and control flow that bypassed setup.
The full transformation needs an independent proof of the actual address
envelope of the witness loads. A packed, padded sample read the half-open
interval `[-1, 23)` relative to a 16-byte element. Initialising a resident
constant limit before the loop added one cycle on first-iteration overflow
relative to promoting only the cursor.

Extension to ordinary `for`, `continue`, and collection-owning loop bodies
requires coverage of their separate comparison blocks and additional cursor
uses.

## Baseline storage and collection costs

The [matched comparison](ZERO_COST_ABSTRACTION_EVIDENCE.md) measures substantial
absolute differences in entry frame size and bounded collection execution.
Potential backend work includes smaller leaf frames and reuse of checked
collection storage state. Compare these against the explicit CellScript lane,
with independent verification of bounds, allocation failures, lexical loans
and retirement order.
