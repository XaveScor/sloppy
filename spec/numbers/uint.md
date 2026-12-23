# Unsigned integers

Unsigned integers follow the [shared integer rules](int.md#shared-integer-rules).
`uint` names the family in this document. Source code must specify a width.

## Types

An unsigned integer of width *N* represents values from 0 through 2ᴺ − 1.

| Type | Bits | Minimum | Maximum | Compiler support |
| --- | ---: | ---: | ---: | --- |
| `uint8` | 8 | 0 | 255 | Implemented |
| `uint16` | 16 | 0 | 65,535 | Implemented |
| `uint32` | 32 | 0 | 2³² − 1 | Implemented |
| `uint64` | 64 | 0 | 2⁶⁴ − 1 | Implemented |
| `uint128` | 128 | 0 | 2¹²⁸ − 1 | Implemented |

`byte` is an alias for `uint8`. The two names are interchangeable,
including in arithmetic, comparisons and range restrictions.
For example, `byte(0..256)` covers the full range of `uint8`.

### 128-bit literals and ranges

The largest `uint128` value is `340282366920938463463374607431768211455`.
Decimal literals still default to `int64` without a type context. An
explicit `uint128` conversion supplies that context. The exclusive upper
bound of a range may be 2¹²⁸, one greater than the maximum value.

```sloppy
const MAX: uint128 = 340282366920938463463374607431768211455;
type Full = uint128(0..340282366920938463463374607431768211456);
```

## Unsigned arithmetic

Negative values are outside every unsigned type. Unary negation requires
a signed operand. Subtraction overflows when the left operand is smaller
than the right operand. For example, `0 - 1` in `uint8` is an error.

For a positive divisor `d`, integer division rounds down and the remainder
is in the interval from zero through `d - 1`. A zero divisor for either
`/` or `%` causes [a compile-time error or a runtime panic](int.md#division-by-zero).

[`number_overflow`](int.md#explicit-overflow) wraps a single operation
modulo 2ᴺ. For `uint128`, `number_overflow(MAX + 1)` yields zero and
`number_overflow(uint128(0) - 1)` yields `MAX`. Division by zero, negative
literals and invalid conversions remain errors.

```sloppy
fn difference(a: uint64, b: uint64) -> uint64 {
    if a < b {
        return 0;
    }
    return a - b;
}
```

The comparison ensures that the subtraction cannot produce a negative
result. Whether the compiler eliminates a runtime check does not affect
the result.

## Checked conversion

Conversion between `uint128` and `int128` preserves the value only in
their common range, 0 through 2¹²⁷ − 1. A set high bit in a `uint128`
value makes conversion to `int128` fail. A negative `int128` value cannot
be converted to `uint128`.

Use `let … else` to handle a value that falls outside the destination
type or its range. The `else` branch must exit the current control flow path.

```sloppy
fn port_or_zero(n: int64) -> uint16 {
    let port: uint16(1..=65535) = n else {
        return 0;
    }
    return port;
}
```

Negative inputs, zero and values greater than 65,535 take the `else`
branch. All other inputs retain their value.

## Lengths and positions

`len` returns `uint64`. The collection-dependent types `$Index<xs>`,
`$LastIndex<xs>` and `$Offset<xs>` use `uint64` as their base type.
Their additional constraints are defined in
[indices and offsets](../base_types.md#indices-and-offsets).

## Existing tests

See [integer boundaries and conversions](../../tests/check/ranges.test.sloppy),
[128-bit arithmetic and conversions](../../tests/check/runtime.test.sloppy),
[checked narrowing](../../tests/check/syntax.test.sloppy) and
[collection indices](../../tests/check/indices.test.sloppy).
