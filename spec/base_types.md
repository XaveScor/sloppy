# Sloppy base types

Primitive types are available without imports. Import `internal.array` to
name the array type. Ranges and indices restrict the values an integer
can hold. Arrays and tuples combine other types.

| Syntax | Meaning |
| --- | --- |
| `bool` | `true` or `false` |
| `int8`, `int16`, `int32`, `int64`, `int128` | Signed integers |
| `uint8`, `uint16`, `uint32`, `uint64`, `uint128` | Unsigned integers |
| `byte` | Another name for `uint8` |
| `type Score = n: uint8 satisfies n >= 1 && n <= 10;` | An integer from 1 through 10 |
| `array.InternalArray<T>` | An array of elements of type `T` |
| `bytes` | Another name for `array.InternalArray<uint8>` |
| `str` | UTF-8 text |
| `(A, B)` | A tuple of two or more values, shown here as a pair |
| `Buffer` | An owned buffer for accumulating bytes |
| `void` | No return value |

Sloppy currently has no built-in type for floating-point numbers or
individual Unicode code points.

## Local type inference

Both `let` and `var` can omit the type. The initializer determines it once
at the declaration. Later assignments, calls and returns must accept that
type. Function parameters, return types and struct fields still require
explicit types.

```sloppy
import internal.array;

fn total() -> uint16 {
    let items = array.of(uint16(10), 20);
    var sum = uint16(0);
    for item in items {
        sum += item;
    }
    return sum;
}
```

`let n = 1;` gives `n` type `int64`. Use `let n: uint16 = 1;` or
`let n = uint16(1);` to choose a different width. A plain string defaults
to `str`, a binary string to `bytes`. A call uses its declared result type,
including named refinements. With `try`, the binding gets the success type.
The usual mutation, ownership and error checks apply.

See the [binding tests](../tests/check/check.test.sloppy) and
[type queries](../tests/check/cli.test.sloppy).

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

A [refinement](constraints.md) restricts the values of its base type.
The compiler must prove the restriction at every assignment and return.
Ordinary arithmetic and conversions can still panic on overflow.

Use `let … else` to handle an out-of-range value in the program.
The example checks both the conversion from signed to unsigned and
membership in the specified range. The `else` branch must exit the
current control flow path.

```sloppy
fn parse_port(n: int64) -> uint16 {
    let port: uint16 satisfies port > 0 = n else {
        return 0;
    }
    return port;
}
```

See the tests for [type checking](../tests/check/check.test.sloppy),
[arithmetic](../tests/check/arithmetic.test.sloppy), and
[range boundaries](../tests/check/syntax.test.sloppy).

## Arrays and tuples

Import `internal.array` to use `array.InternalArray<T>`. The three logical
fields are data, length and capacity. Only positions below the length contain
values of type `T`. Reserving space constructs no elements and requires no
per-element presence tag. The compiler checks the bounds of each operation.

```sloppy
import internal.array;

fn summary() -> (uint64, bool) {
    var xs = array.allocate<int16>(16);
    array.initialize_next(borrow xs, -1);
    return (array.length(xs), array.get(xs, 0) < 0);
}
```

- `array.allocate<T>(n)` creates an empty array with room for `n` elements.
  `array.length(xs)` and `array.capacity(xs)` return `uint64` values.
- `array.initialize_next(borrow xs, value)` requires spare capacity.
  `array.take_last(borrow xs)` moves the final element out of a nonempty array.
- `array.get(xs, i)` copies an initialized element. `array.at(xs, i)` also
  supports borrowing or assigning to that position. `array.set` drops the old
  value and `array.replace` returns it. All require `i < len(xs)`.
- `array.transfer(borrow src, borrow dst)` moves the initialized prefix into
  an empty destination with sufficient capacity. Both capacities are unchanged.
- `array.of(uint16(1), 2)` infers its element type from the first argument
  when no expected type is available. An empty call requires a type context.
- `array.section(xs, start: i, end: j)` copies the range up to but excluding
  `j`. Use `through` for an inclusive end. Omitting either bound selects
  the corresponding end of the array.

For dynamic arrays, import `std.collections.array`. Its `Array<T>` wraps one
`InternalArray<T>`. Growth, reservation, insertion and removal are library
operations. `pop` returns an optional value for the single result.

```sloppy
import std.collections.array;

fn build() -> array.Array<uint64> {
    var items = array.with_capacity<uint64>(16);
    array.append<uint64>(xs: borrow items, value: 42);
    return items;
}

fn first_or_zero(items: array.Array<uint64>) -> uint64 {
    if len(items.storage) > 0 {
        return array.first<uint64>(items);
    }
    return 0;
}
```

The checker uses `len(items.storage)` for bounds proofs. Calling
`array.length<uint64>(items)` gives the same value at runtime, but the
checker cannot infer that equality across an ordinary function call.

Code that operates directly on storage can import `std.collections.grow`
and use `grow.append(borrow xs, value)`. The compiler specializes this call
and the library selects the new capacity. Import
[std.collections.algorithms](../std/collections/algorithms.sloppy) for
`map`, `filter`, `fold`, stable `sort` and other operations on
`InternalArray<T>`.

A tuple has a fixed number of ordered positions, each with its own type.
A tuple must contain at least two values.

Arrays and tuples support copying when all their elements support `Copy`.
Writing to an element of a shared array preserves its capacity and leaves
the original unchanged. An array or tuple can own buffers and other values
with `Drop`. Transfer such a collection with `move`. Collection-dependent
indices and `void` cannot be stored.

See the tests for [array storage](../tests/check/arrays.test.sloppy),
[dynamic arrays](../std/collections/array.test.sloppy), [copying and mutation](../tests/check/aliases.test.sloppy)
and [tuples](../tests/results/tuples.test.sloppy).

### Building arrays with collect

A `collect` expression runs its block immediately and returns an array.
`yield x;` adds one element to the innermost collection. `yield ..xs;`
evaluates an array once and appends its elements in order. Spreading
requires `Copy` elements. Use individual `yield move x;` statements for
owned resources. The expected array type determines the element type.
Without one, the first yield determines it. An empty block requires
a type context.

```sloppy
fn nonzero(xs: bytes) -> out: bytes
    satisfies len(out) <= len(xs)
{
    return collect {
        for c in xs {
            if c != 0 {
                yield c;
            }
        }
    };
}
```

A block must have a path to its closing brace. `return` exits the function
and `try` propagates errors as usual. Both release the initialized prefix.
`break` and `continue` can only target loops inside this collection.

For a single array loop, one yield on every iteration proves equality
of lengths. A conditional yield proves an upper bound. The checker
also recognizes zero-based exclusive ranges with a nonnegative end.
A write to the source can invalidate a length relation. The emitter
uses the original iteration count even when the body changes the source.
Other loops and spreads can grow the result dynamically. The capacity
of the returned array is unspecified.

See the [checking tests](../tests/check/arrays.test.sloppy) and
[LLVM tests](../tests/codegen/arrays.test.sloppy).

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
import internal.array;

fn first_byte() -> bytes {
    let s: str = "λ";
    assert(len(s) == 2);
    assert(array.at(s, 0) == '\xce');
    return array.section(s, end: 1);
}
```

The function returns `b"\xce"`. The UTF-8 encoding of λ takes two bytes,
`b"\xce\xbb"`, so decoding the first byte alone produces a `Utf8Error`.

See the [lexical grammar](lexical.ebnf) and the tests for
[string slicing](../tests/check/syntax.test.sloppy) and
[UTF-8 validation](../tests/check/aliases.test.sloppy).

## Indices and offsets

For a position `i: uint64`, use the following conditions.

| Position | Condition | Empty collection |
| --- | --- | --- |
| Element | `i < len(xs)` | None |
| Last element | `len(xs) > 0 && i == len(xs) - 1` | None |
| Slice boundary | `i <= len(xs)` | Only 0 |

The offset at the end of a collection is a valid slice boundary.
There is no element at that position. Before reading at a dynamic index,
the program must establish that the index is in bounds, for example
by checking the length.

```sloppy
import internal.array;

fn at_or_zero(xs: bytes, i: uint64) -> byte {
    if i >= len(xs) {
        return 0;
    }
    let j: uint64 satisfies j < len(xs) = i;
    return array.at(xs, j);
}
```

Replacing the collection can invalidate a previous bounds proof.
Appending an element with `grow.append` preserves existing indices but changes
which index is last.

See the [index tests](../tests/check/indices.test.sloppy).

## Buffers and ownership

`Buffer` has a single owner. Use `var` to allow exclusive temporary access
with `borrow`. Passing a buffer with `move` transfers ownership and ends
the previous owner's access. The compiler releases a buffer automatically
when its owner leaves scope.

```sloppy
fn with_header(data: bytes) -> bytes {
    var output: Buffer = buffer(2);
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
