# CellScript Linear Ownership

**Status**: production semantics for the current CellScript CKB profile.

CellScript treats cell-backed resources as linear values. A linear value cannot
be copied, silently dropped, or used after it has been consumed, destroyed,
moved into an input/output transition, or consumed by a stdlib lifecycle
pattern such as transfer, claim, or settle.

## Compile-Time Rules

The type checker enforces:

- values are unavailable after `consume`, `destroy`, or a stdlib lifecycle
  pattern that consumes the value
- both branches of `if` and `match` must leave linear values in compatible
  ownership states
- loops cannot hide linear state changes that would make ownership depend on
  runtime iteration count
- a linear value cannot be stored in an ordinary local aggregate and then escape
  the checked ownership path
- references rooted in linear values cannot outlive the root value

`consume binding;` is a Unit statement. The compiler records the end of
ownership with an unspecified business disposition, then accounts for it on
every path that succeeds. Before such a path ends, the consumed type must:

- continue into an output of its type: a declared output of that type, a
  returned Cell, or a `create`, `fresh`, `pool` or `replace` the path performs;
- be converted into an output of another type the path produces. The input
  must declare `burn` and supply a value to an output field, directly or via
  an immutable binding. Each consumed input needs its own connection to a
  field. Every successful `if` or `match` arm of a field expression must
  supply that input. Using it only in a condition or in a discarded block
  statement leaves the output unaccounted for. For example,
  `if choice { before.amount } else { 0 }` cannot justify converting
  `before`. This check alone does not establish arithmetic conservation.
- be retired by an explicit type-wide absence proof: `destroy_singleton_type`
  or `retire`, which take the place of `consume`; a value is disposed of once,
  so `consume` followed by such a proof is rejected as a double disposition.

The absence proof states that the path has no output of the type. A path that
declares, returns or creates an output of that type contradicts the proof and
is rejected: the value continues into that output, so the statement is
`consume`.

An output produced on one branch does not account for a value consumed on a
path that never produces it, and `consume` on its own is never a disposition:
the `burn` capability authorizes the second and third outcomes without being
one. A successor, pooled accounting or retirement relation can express its
additional checks in the same operation.

These are compile-time checks. Generated verifier code may also clear consumed
stack slots as a runtime defense, but stack clearing is not the primary
ownership model.

For state machines, 0.21 also validates flow-edge membership statically. An
action that claims `transition before.state: A -> after.state: B` must use an
edge declared by the corresponding `flow` block. This is a linearity rule for
state continuation: undeclared transitions fail before lowering instead of
leaving the verifier to infer protocol intent from action names.

## Required End States

Every acquired cell-backed value must reach an explicit terminal operation:

- `destroy`
- stdlib lifecycle transfer, claim, or settle pattern
- named output binding
- another verified operation documented in metadata

Silent end-of-scope loss is rejected.

## Cell-Backed Collections

Generic ownership of collections of linear cells is not a production feature.
0.13 stack-backed `Vec<T: FixedWidth>` helpers are verifier-local value
helpers, not cell ownership containers. 0.26 adds one closed exception:
fixed-width `BoundedCellSet<T, N>` over the current Type Script `GroupInput`
with linear `consume_each`, plus a fixed-width `BoundedList<P, N>` whose
versioned plan is checked against canonical `GroupOutput` Cells. A
`Vec<Token>` or `HashMap<Hash, NFT>` still lacks this source and membership
contract and remains rejected.

Still-missing executable verifier pieces for the generic case:

- non-Type-group source selection and dynamic element decoding
- non-canonical or proof-based witness/output membership correspondence
- typed collection destructuring
- verifier-backed membership proofs
- schema-level ownership witnesses
