# Reserved keywords and identifiers

Names are case-sensitive. The `name` rule in the [grammar](grammar.ebnf)
excludes the following words wherever an ordinary identifier is required.

| Group | Reserved words |
| --- | --- |
| Modules and visibility | `module`, `import`, `pub`, `private` |
| Declarations | `const`, `type`, `struct`, `resource`, `fn`, `extern`, `test` |
| Contracts and asynchronous calls | `pure`, `satisfies`, `requires`, `ensures`, `async`, `await` |
| Bindings and operations | `let`, `var`, `new`, `move`, `borrow`, `push` |
| Control flow | `if`, `else`, `for`, `in`, `while`, `break`, `continue`, `return`, `match`, `try` |
| [Base types](base_types.md) and Boolean literals | `bool`, `true`, `false`, `byte`, `bytes`, `str`, `Buffer`, `void` |
| [Integers](base_types.md#integers) | `int8`, `int16`, `int32`, `int64`, `int128`, `uint8`, `uint16`, `uint32`, `uint64`, `uint128` |
| [Function results](base_types.md#function-results-and-built-in-structs) | `Result` |

The [lexer](lexical.ebnf) treats every spelling starting with `$` as a
separate token class. See [`$Index`, `$LastIndex` and `$Offset`](base_types.md#indices-and-offsets).

## Additional reserved identifiers

The [name resolver](../compiler/resolve.sloppy) rejects these names in
user declarations and bindings, including fields and parameters (`E0105`).

| Group | Reserved identifiers |
| --- | --- |
| [Integer overflow](numbers/int.md#explicit-overflow) | `number_overflow` |
| [Bytes and text](base_types.md#bytes-and-text) and collections | `len`, `text`, `lower`, `slice`, `find_byte`, `contains_byte`, `utf8` |
| [Buffers and ownership](base_types.md#buffers-and-ownership) | `buffer`, `buffer_len`, `buffer_prefix`, `buffer_append`, `freeze`, `release` |
| [Built-in structs](base_types.md#function-results-and-built-in-structs) | `Success`, `BufferError`, `Utf8Error` |
| Other built-in functions | `args`, `assert`, `panic` |

The following names are reserved for specific contexts.

- `main` names the entry point. See `function` in the [grammar](grammar.ebnf).
- `cleanup` introduces a resource cleanup function. See `record` in the [grammar](grammar.ebnf).
- `err` appears in [`return err(...)`](grammar.ebnf) and `result` refers to the return value in `ensures`.
- `std` may start an import path such as `std.map`.
- `_` discards a value, for example in `let (_, b) = (false, true);`.

See [`reserved_names_are_not_bindings`](../tests/check/check.test.sloppy).
