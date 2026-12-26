# Refinements and function contracts

```sloppy
pure fn even(n: int64) -> bool {
    return n % 2 == 0;
}

type Positive = n: int64 satisfies n > 0;
type PositiveEven = n: Positive satisfies even(n);

fn choose(x: int64) -> out: PositiveEven
    satisfies out > 0
{
    if x satisfies PositiveEven {
        return x;
    }
    return 2;
}
```

A refinement uses the storage of its base type. Its binder names the value
inside its conditions. Each condition must have type `bool`. Multiple
conditions are conjunctive. An assignment, argument, field initializer or
return must prove the destination's conditions. Failure to prove one is a
compile error. An operation that mutates part of a refined aggregate is
rejected. Replace the whole value with a checked value instead.

```sloppy
import internal.array;

fn read(xs: bytes, offset: int64) -> byte {
    let i: uint64 satisfies i < len(xs) = offset else {
        return 0;
    }
    return array.at(xs, i);
}
```

An explicit guard checks representability before testing its conditions.
The failure branch must exit. The expression `x satisfies Positive` tests a
value of the base type and establishes the property on the successful path.
A negated test can exclude the failure path through an early return.
A write invalidates facts about the affected paths. A write to an element
preserves the length of its containing array. A join retains shared facts.

Use a named type such as `type Small = n: uint8 satisfies n < 5;` to restrict
each element of `array.InternalArray<Small>`.
A binder in a result, including `Result<port: uint16, Error>` or
`(lo: int64, hi: int64)`, names a successful result only in contracts.
All clauses follow the complete signature. A clause referencing a named
output or a primed parameter is a postcondition. Other clauses are
preconditions. Output names share the function's namespace with
parameters and local bindings. Each name
can be declared only once, including in disjoint branches. This rule does
not extend the lexical scope of a binding. The discard pattern `_` does
not declare a name.

## Mutable parameters

In a function contract, `xs` denotes the input and `xs'` denotes the
state of a `borrow` parameter at return. Attach the ASCII apostrophe to
the parameter name, before field access. No other expression can take a
prime. Inside the body, `xs` continues to refer to the current value.

```sloppy
import internal.array;

fn pop(xs: borrow bytes) -> byte
    satisfies len(xs) > 0
    satisfies len(xs') == len(xs) - 1
{
    return array.take_last(borrow xs);
}
```

A clause mentioning a prime is a postcondition. A postcondition referring
to a named result applies only on success. All other postconditions must
hold on fallthrough, explicit return, error return and propagated errors.
Panic has no continuation. All arguments are evaluated once in source order.
The proof uses symbolic input observations, with no runtime copies or guards.

A call invalidates facts about each borrowed place unless explicit
guarantees or type invariants preserve them. For example, a function
that writes an element can declare `satisfies len(xs') == len(xs)`.
Passing a field does not invalidate its siblings. For arguments with nested writes or snapshots of the same root
the checker may conservatively discard postconditions. Within a function,
direct element writes still preserve the container length.

## Loops and branches

The checker considers writes on every path through a loop, including
`break`, `continue` and nested loops. Unconditional guarantees describe
how each call changes a field or length. A comparison can survive if
each write preserves it. For example, `i < len(xs)` survives increases in
length when `i` stays fixed, while `n == len(xs)` requires unchanged
length. A shrinking array can invalidate both facts. A local refinement
must hold on entry and on every assignment. Changes to its bound must
preserve the comparison for the refinement to remain available.

After a `break`, the checker cannot rely on the final evaluation of a
mutating condition. The body may have overwritten its effects.

A loop can execute zero times, so incrementing a counter in its body
alone does not establish strict growth at exit. A checked constant step
can combine with another checked step on the same path. Wrapping
arithmetic gives no such guarantee. At a branch join, equality on one
path and strict growth on the other imply non-decrease.

## Predicate checking

A `pure fn` may mutate locals and call other pure functions. It cannot
borrow a parameter, perform I/O, panic explicitly, call arbitrary foreign
code, suspend or return `Result`. Ordinary calls have no predicate budget.

Direct constraints support comparisons, conjunction, negation, fields,
`len`, and constant integer offsets. They exclude arithmetic between two
variables. The checker uses integer intervals and facts about stable
expressions. It does not enumerate alternatives to prove a disjunction.

Contracts, refinements and index or slice bounds use the same comparison
rules. For example, after `let n = len(xs);` the guard `i < n` establishes
both `i < len(xs)` and `i + 1 <= len(xs)` for a `uint64` index. This also
works when the bound is a precondition of a helper function.
The guard `n > 0` or an early return on `n == 0` also establishes the
lower bound for the index `len(xs) - 1`. Its unsigned type alone is
insufficient to justify the subtraction.

Equality links can be followed in either direction. A chain of `<=` and
`==` links alone does not prove `<`. A strict link makes the order strict.
An inequality `a != b` transfers across equalities. Two consecutive `!=`
links establish no relation between their endpoints. A write that invalidates
a link also prevents subsequent proofs through that link.

The checker allows 256 units of symbolic expansion across a signature or
a composed refinement. Each expression node costs one unit. Calls charge
their arguments and expanded bodies, including copied argument trees.
Local bindings, updates and bounded loop iterations also consume fuel.
The supported subset includes scalar locals, returning Boolean branches
and literal integer ranges with simple assignments. Unknown trip counts,
unbounded string operations, unsupported bodies and exhausted fuel are
compile errors. Guards must establish safe arithmetic before use.

See [executable examples and rejection tests](../tests/check/constraints.test.sloppy).
