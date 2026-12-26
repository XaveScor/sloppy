# Reserved keywords and identifiers

Names are case-sensitive. The `name` rule in the [grammar](grammar.ebnf)
excludes the following words wherever an ordinary identifier is required.

| Group | Reserved words |
| --- | --- |
| Modules and visibility | `module`, `import`, `pub`, `private` |
| Declarations | `const`, `type`, `struct`, `fn`, `extern`, `test` |
| Contracts and asynchronous calls | `pure`, `satisfies`, `async`, `await` |
| Bindings and operations | `let`, `var`, `new`, `move`, `borrow` |
| Control flow | `if`, `else`, `for`, `in`, `while`, `break`, `continue`, `return`, `match`, `try`, `collect`, `yield` |
| [Base types](base_types.md) and Boolean literals | `bool`, `true`, `false`, `byte`, `bytes`, `str`, `Buffer`, `void` |
| [Integers](base_types.md#integers) | `int8`, `int16`, `int32`, `int64`, `int128`, `uint8`, `uint16`, `uint32`, `uint64`, `uint128` |
| [Function results](base_types.md#function-results-and-built-in-structs) | `Result` |

## Additional reserved identifiers

The [name resolver](../compiler/resolve.sloppy) rejects these names in
user declarations and bindings, including fields and parameters (`E0105`).

| Group | Reserved identifiers |
| --- | --- |
| [Integer overflow](numbers/int.md#explicit-overflow) | `number_overflow` |
| [Bytes and text](base_types.md#bytes-and-text) and collections | `len`, `text`, `lower`, `slice`, `find_byte`, `contains_byte`, `utf8` |
| [Buffers and ownership](base_types.md#buffers-and-ownership) | `buffer`, `buffer_len`, `buffer_prefix`, `buffer_append`, `freeze` |
| [Built-in structs](base_types.md#function-results-and-built-in-structs) | `Success`, `BufferError`, `Utf8Error` |
| Other built-in functions | `args`, `assert`, `panic` |

The following names are reserved for specific contexts.

- `main` names the entry point. See `function` in the [grammar](grammar.ebnf).
- `interface` introduces an interface declaration. Inside a struct, `impl` starts an implementation. See the [object model](object.md).
- `derive` introduces the [`#[derive(Copy)]` attribute](object.md#явная-реализация-copy) before `struct` or `pub struct`. Elsewhere it remains an ordinary identifier.
- `err` appears in [`return err(...)`](grammar.ebnf). A named output in a [constraint](constraints.md) can use any ordinary identifier, including `result`.
- `std` may start an import path such as `std.map`.
- `_` discards a value, for example in `let (_, b) = (false, true);`.

See [`reserved_names_are_not_bindings`](../tests/check/check.test.sloppy).

## Names within a function

Every parameter, named output and local binding has a unique name within
its function or test. This includes element binders, loop indices and
captures in separate `match` arms. Two branches cannot declare the same
name (`E0100`). A binding is still visible only in its lexical scope.
Fields and argument labels do not introduce local names.

`sloppy type FILE.sloppy SYMBOL` checks the module and prints the signature
of a function or the type of a binding or field. Paths start at a declaration
in the given module. A generic function is queried with its type parameters.

```sh
sloppy type compiler/integer.sloppy arithmetic
sloppy type compiler/integer.sloppy arithmetic.result
sloppy type compiler/integer.sloppy arithmetic.result.lo.magnitude
sloppy type compiler/integer.sloppy arithmetic --locals --json
```

`--locals` lists the function's bindings in declaration order, including
those in nested blocks. In JSON, parameters appear in `params` and other
bindings in `locals`. A binding's `inferred` flag indicates that its type
was determined without a local annotation. Failed JSON queries use the
diagnostic array returned by `sloppy check --json` and exit with status 2.

See [binding tests](../tests/check/check.test.sloppy) and
[query tests](../tests/check/cli.test.sloppy).
