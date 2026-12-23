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
| `uint128` | 128 | 0 | 2¹²⁸ − 1 | Planned |

`byte` is an alias for `uint8`. The two names are interchangeable,
including in arithmetic, comparisons and range restrictions.
For example, `byte(0..256)` covers the full range of `uint8`.

## Unsigned arithmetic

Negative values are outside every unsigned type. Unary negation requires
a signed operand. Subtraction overflows when the left operand is smaller
than the right operand. For example, `0 - 1` in `uint8` is an error.

For a positive divisor `d`, integer division rounds down and the remainder
is in the interval from zero through `d - 1`.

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
[checked narrowing](../../tests/check/syntax.test.sloppy) and
[collection indices](../../tests/check/indices.test.sloppy).
