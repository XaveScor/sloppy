# Signed integers

Sloppy has three numeric families — signed integers, [unsigned integers](uint.md)
and [floating-point numbers](fp.md). Each integer type has a fixed width,
independent of the target platform. `int` names the family in this document.
Source code must specify a width.

## Types

For a signed integer of width *N*, the inclusive bounds are −2ᴺ⁻¹ and
2ᴺ⁻¹ − 1. The bit representation uses two's complement.

| Type | Bits | Minimum | Maximum | Compiler support |
| --- | ---: | ---: | ---: | --- |
| `int8` | 8 | −128 | 127 | Implemented |
| `int16` | 16 | −32,768 | 32,767 | Implemented |
| `int32` | 32 | −2³¹ | 2³¹ − 1 | Implemented |
| `int64` | 64 | −2⁶³ | 2⁶³ − 1 | Implemented |
| `int128` | 128 | −2¹²⁷ | 2¹²⁷ − 1 | Planned |

## Shared integer rules

These rules apply to both signed and unsigned integers, including the
planned 128-bit types.

### Literals and ranges

An integer literal consists of decimal digits. Its expected integer type
comes from context and defaults to `int64` when no integer type is expected.
For a directly negated literal, the signed value must fit the selected
type. For example, `-128` fits `int8` even though `128` does not.

A range restricts the values of a base type without changing its width.
Both bounds must be integer literals. The lower bound is inclusive.
`..` excludes the upper bound and `..=` includes it. A range must contain
at least one value and every included value must fit the base type.
An exclusive upper bound may be one greater than the maximum.

For example, `int8(-3..0)` and `int8(-3..=-1)` admit the same three values.

The current [lexer](../lexical.ebnf) limits literal magnitudes to the
maximum of `uint64`. Full 128-bit support requires extending this limit.

### Types and conversions

Assignments, comparisons and binary integer operations require matching
base types. Changing width or signedness requires an explicit conversion,
even if every source value fits. Comparisons produce `bool`.

An explicit conversion preserves the mathematical value. The value must
fit the destination type and any range restriction. A conversion applies
after its argument has been evaluated.

```sloppy
fn sum(a: int8, b: int8) -> int16 {
    return int16(a) + int16(b);
}
```

Here the sum lies between −256 and 254. Writing `int16(a + b)` would
perform the addition in `int8` and could overflow before conversion.

### Arithmetic and checks

`+`, `-`, `*`, `/` and `%` operate at the common base width. The result
must fit the base type. A destination range is checked separately.
Division and remainder require a nonzero divisor.

The compiler rejects a violation it can prove. When safety is unknown,
ordinary arithmetic and conversions use runtime checks. A failed check
causes a panic. A checked binding with `let … else` can handle a failed
conversion or range check as shown in [unsigned integers](uint.md#checked-conversion).

### Bitwise operations

`~`, `&`, `|` and `^` operate on the fixed-width bit representation.
For `<<` and `>>`, the shift count must be at least zero and strictly
less than the width. Currently, left shift fills low bits with zeros and
discards bits shifted out of the high end. Right shift copies the sign
bit for signed integers and fills with zeros for unsigned integers.

## Signed arithmetic

Unary negation of the minimum value overflows. Division truncates toward
zero. A nonzero remainder has the sign of the dividend. For example,
`-7 / 3` yields `-2` and `-7 % 3` yields `-1`.

For the minimum value of each signed type, both division by `-1` and
remainder by `-1` count as overflow, even though the mathematical
remainder is zero.

## Existing tests

See [integer boundaries and conversions](../../tests/check/ranges.test.sloppy),
[arithmetic intervals](../../tests/check/arithmetic.test.sloppy) and
[bitwise operations](../../tests/check/library.test.sloppy).
