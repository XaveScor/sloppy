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
| `int128` | 128 | −2¹²⁷ | 2¹²⁷ − 1 | Implemented |

## Shared integer rules

These rules apply to both signed and unsigned integers of every supported width.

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

The [lexer](../lexical.ebnf) accepts magnitudes up to 2¹²⁸. Leading zeros
do not affect the value. The magnitude 2¹²⁷ can appear as the absolute
value of the `int128` minimum, the exclusive upper bound of an `int128`
range or a positive `uint128` value. Only an exclusive upper bound of
a `uint128` range can use 2¹²⁸.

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
Compound assignments `+=` and `-=` check both the operation and the
destination. Each intermediate operation is checked independently.

The compiler rejects a violation it can prove. When safety is unknown,
ordinary arithmetic and conversions use runtime checks. A failed check
causes a panic. A checked binding with `let … else` can handle a failed
conversion or range check as shown in [unsigned integers](uint.md#checked-conversion).

### Division by zero

For both `a / b` and `a % b`, the divisor must be nonzero. If the compiler
proves that the divisor is zero, it rejects the operation with `E0101`,
including expressions such as `1 / (3 - 3)`. If the divisor can be zero,
the program checks it before computing the result. Zero causes a panic
at the operation, even when the dividend is zero or overflow is allowed.
A caller can guard the operation with `if b != 0`.

### Explicit overflow

The built-in `number_overflow(operation)` accepts one binary integer
operation (`+`, `-`, `*`, `/`, `%`) or unary signed negation. The operand
types and literal context are the same as for ordinary arithmetic.
The result has the common base type. It retains the low *N* bits of the
mathematical result, interpreted in that type. Thus unsigned subtraction
can wrap to the maximum and signed addition can wrap to the minimum.

```sloppy
fn next(n: int8) -> int8 {
    return number_overflow(n + 1);
}

fn previous(n: uint8) -> uint8 {
    return number_overflow(operation: n - 1);
}
```

`next(127)` returns `-128` and `previous(0)` returns `255`. For the signed
minimum `m`, wrapping `-m` or `m / -1` yields `m`, and wrapping `m % -1`
yields zero.

Only the outermost operation wraps. In `number_overflow((x + y) * z)`,
the sum must fit. Use `number_overflow(number_overflow(x + y) * z)` to
allow both operations to wrap. Literals, conversions, shift counts and
destination ranges keep their usual checks. A directly negated literal
is a literal, so `number_overflow(-128)` has no operation to wrap.

### Bitwise operations

`~`, `&`, `|` and `^` operate on the fixed-width bit representation.
For `<<` and `>>`, the shift count must be at least zero and strictly
less than the width. Left shift fills low bits with zeros and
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
[arithmetic intervals](../../tests/check/arithmetic.test.sloppy),
[overflow and runtime checks](../../tests/check/runtime.test.sloppy) and
[bitwise operations](../../tests/check/library.test.sloppy).
