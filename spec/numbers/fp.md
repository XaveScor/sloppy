# Floating-point numbers

The floating-point family defines three type names and their bit widths.
`fp` names the family in this document. Source code will use the full
type name. The other numeric families are [signed integers](int.md) and
[unsigned integers](uint.md).

## Types

| Type | Bits per value | Compiler support |
| --- | ---: | --- |
| `fp4` | 4 | Planned |
| `fp8` | 8 | Planned |
| `fp16` | 16 | Planned |

The width counts all bits in one encoded value. It does not determine
the precision of intermediate calculations or the storage layout of a
collection. In particular, the width of `fp4` leaves open whether two
adjacent values share a byte.

## Open decisions

Only the names and widths above are settled. The following decisions
remain open for each type.

| Area | Questions |
| --- | --- |
| Encoding | How many bits encode the exponent and fraction? What is the exponent bias? Which bit patterns represent zero, subnormal values, infinities or NaNs? |
| Literals | Which literal forms are valid? How is the expected type selected? What happens when a literal cannot be represented exactly? |
| Arithmetic | Which operations are available? At what precision are they evaluated and when are results rounded? |
| Conversions | Which conversions between floating-point and integer types or between widths are permitted? How is loss of precision handled? |
| Checks | How are overflow, underflow, division by zero and invalid operations handled at compile time and at runtime? |
| Comparisons | How do equality, ordering and range restrictions treat special values? |
| Layout | How are scalar values, struct fields and array elements packed and aligned? |

For example, an eight-bit width alone cannot select between four exponent
bits with three fraction bits and five exponent bits with two fraction
bits. Numeric limits and boundary tests depend on that choice.
