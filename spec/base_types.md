# Sloppy base types

Built-in types are available without imports. Ranges and indices restrict
the set of values an integer can hold. Lists and tuples combine other types.

| Syntax | Meaning |
| --- | --- |
| `bool` | `true` or `false` |
| `int8`, `int16`, `int32`, `int64`, `int128` | Signed integers |
| `uint8`, `uint16`, `uint32`, `uint64`, `uint128` | Unsigned integers |
| `byte` | Another name for `uint8` |
| `uint8(1..=10)` | An integer restricted to a range, here 1 through 10 |
| `$Index<xs>`, `$LastIndex<xs>`, `$Offset<xs>` | Positions whose bounds depend on the length of `xs` |
| `[T]` | A list of elements of type `T` |
| `bytes` | Another name for `[uint8]`, equivalent to `[byte]` |
| `str` | UTF-8 text |
| `(A, B)` | A tuple of two or more values, shown here as a pair |
| `Buffer` | A linear resource for accumulating bytes |
| `void` | No return value |

Sloppy currently has no built-in type for floating-point numbers or
individual Unicode code points.

## Booleans

The conditions of `if` and `while` must have type `bool`. To test an integer,
write an explicit comparison such as `n != 0`. Comparisons return `bool`.
The operators `&&` and `||` evaluate the right operand only when the left
operand alone cannot determine the result. The `!` operator negates a Boolean.

## Integers

The number in each type name specifies its width in bits. Both endpoints
of each range below are inclusive.

| Bits | Signed type | Range | Unsigned type | Range |
| ---: | --- | --- | --- | --- |
| 8 | `int8` | −128 … 127 | `uint8` | 0 … 255 |
| 16 | `int16` | −32,768 … 32,767 | `uint16` | 0 … 65,535 |
| 32 | `int32` | −2³¹ … 2³¹ − 1 | `uint32` | 0 … 2³² − 1 |
| 64 | `int64` | −2⁶³ … 2⁶³ − 1 | `uint64` | 0 … 2⁶⁴ − 1 |
| 128 | `int128` | −2¹²⁷ … 2¹²⁷ − 1 | `uint128` | 0 … 2¹²⁸ − 1 |

A decimal literal takes the integer type expected by its context.
If the context supplies no expected integer type, the literal defaults
to `int64`. Its value must fit the selected type.

Assignments, comparisons, and arithmetic operations require explicit
conversions between different integer base types, even when widening.

```sloppy
fn next(n: uint8) -> uint16 {
    return uint16(n) + 1;
}
```

The addition takes place in `uint16`, so `next(255)` returns 256.
Writing `uint16(n + 1)` would perform the addition in `uint8` and
overflow before the conversion.

[Integer arithmetic](numbers/int.md#arithmetic-and-checks) checks for
overflow by default. Use [`number_overflow(n + 1)`](numbers/int.md#explicit-overflow)
to wrap a single operation. Division and remainder always require a nonzero
divisor.

### Ranges and bounds checking

Any integer type can be restricted to a range. Both bounds must be
integer literals. The lower bound is always inclusive.

- `int8(-3..0)` admits −3, −2, and −1.
- `uint8(1..=10)` admits 1 through 10, inclusive.
- `byte(0..256)` covers the full byte range. An exclusive upper bound
  may exceed the maximum value of the type by one.

A range must be nonempty, and every value it includes must fit the base
type. The compiler rejects a program if it can prove a bounds violation.
When an ordinary conversion or arithmetic operation requires a runtime
check, a failed check causes a panic.

Use `let … else` to handle an out-of-range value in the program.
The example checks both the conversion from signed to unsigned and
membership in the specified range. The `else` branch must exit the
current control flow path.

```sloppy
fn parse_port(n: int64) -> uint16 {
    let port: uint16(1..=65535) = n else {
        return 0;
    }
    return port;
}
```

See the tests for [type checking](../tests/check/check.test.sloppy),
[arithmetic](../tests/check/arithmetic.test.sloppy), and
[range boundaries](../tests/check/syntax.test.sloppy).

## Lists and tuples

A list `[T]` has variable length and a single element type. List literals,
including `[]`, require an expected list type. Use `push` to append an
element to a mutable list. The length `len(xs)` has type `uint64`.

A tuple has a fixed number of ordered positions, each with its own type.
A tuple must contain at least two values.

```sloppy
fn summary() -> (uint64, bool) {
    var xs: [int16] = [];
    push(xs, -1);
    return (len(xs), xs[0] < 0);
}
```

Lists and tuples have value semantics. Modifying a copy of a list leaves
the original unchanged. Neither lists nor tuples can contain linear
resources, collection-dependent indices, or `void`.

See the tests for [list copying and mutation](../tests/check/aliases.test.sloppy)
and [tuples](../tests/results/tuples.test.sloppy).

## Bytes and text

| Literal | Type | Rule |
| --- | --- | --- |
| `'A'`, `'\xff'` | `byte` | Exactly one byte after decoding escape sequences |
| `b"\xff\0"` | `bytes` | Arbitrary bytes, including zero |
| `"λ"` | `str` or `bytes` | Valid UTF-8. Defaults to `str` and yields the encoded bytes when the context expects `bytes` |

Use `bytes(s)` to obtain the UTF-8 bytes of a `str`. The reverse conversion,
`utf8(data)`, validates the encoding and returns `Result<str, Utf8Error>`.

For both `str` and `bytes`, lengths, indices, and slice bounds count bytes.
Indexing yields a `byte`. Slicing yields `bytes` because a slice boundary
can fall inside a multibyte character.

```sloppy
fn first_byte() -> bytes {
    let s: str = "λ";
    assert(len(s) == 2);
    assert(s[0] == '\xce');
    return s[..1];
}
```

The function returns `b"\xce"`. The UTF-8 encoding of λ takes two bytes,
`b"\xce\xbb"`, so decoding the first byte alone produces a `Utf8Error`.

See the [lexical grammar](lexical.ebnf) and the tests for
[string slicing](../tests/check/syntax.test.sloppy) and
[UTF-8 validation](../tests/check/aliases.test.sloppy).

## Indices and offsets

In `$Index<xs>`, the name `xs` refers to a specific list, byte sequence,
or string. All three position types use `uint64` as their base type.
Let `n = len(xs)`.

| Type | Valid values | Empty collection |
| --- | --- | --- |
| `$Index<xs>` | `0 <= i < n` | None |
| `$LastIndex<xs>` | Only `n - 1` when `n > 0` | None |
| `$Offset<xs>` | `0 <= i <= n` | Only 0 |

The offset at the end of a collection is a valid slice boundary.
There is no element at that position. Before reading at a dynamic index,
the program must establish that the index is in bounds, for example
by checking the length.

```sloppy
fn at_or_zero(xs: bytes, i: uint64) -> byte {
    if i >= len(xs) {
        return 0;
    }
    let j: $Index<xs> = i;
    return xs[j];
}
```

Replacing the collection can invalidate a previous bounds proof.
Appending an element with `push` preserves existing indices but changes
which index is last.

See the [index tests](../tests/check/indices.test.sloppy).

## Buffers and ownership

`Buffer` is a built-in linear resource with a single owner. Passing a
buffer with `borrow` grants temporary access. Passing it with `move`
transfers ownership and ends the previous owner's access.

```sloppy
fn with_header(data: bytes) -> bytes {
    let output: Buffer = buffer(2);
    buffer_append(output: borrow output, data: data);
    return freeze(move output);
}
```

`buffer(2)` creates a buffer containing two zero bytes. Both appear in
the result. `buffer_len` returns the current length. `buffer_prefix`
returns an independent copy of the requested prefix or a `BufferError`
if the requested length exceeds the buffer length. `freeze` consumes
the buffer and returns its contents as `bytes`.

See the tests for [ownership](../tests/check/resources.test.sloppy)
and [buffer behavior at runtime](../tests/check/runtime.test.sloppy).

## Function results and built-in structs

`void` is valid only in result position. A function returning `void` may
execute `return;` or reach the end of its body. A successful call to a
function returning `Result<void, E>` also produces no value.

`Result<T, E>` is a special form for function results. It specifies the
success type `T` and the possible errors. It cannot serve as the type of
a local variable or a field. The built-in structs `Utf8Error` and
`BufferError` represent errors from UTF-8 validation and buffer operations,
respectively. In the status tuple of a grouped `try`, `Success` marks
each call that succeeded.

See the [grammar for types and signatures](grammar.ebnf) and the
[error handling tests](../tests/check/results.test.sloppy).
