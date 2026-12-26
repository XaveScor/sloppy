(comment) @comment
(integer) @number
[(string) (character) (binary)] @string
(escape) @string.escape

; Names in declarations and signatures
(file id: (name) @title)
(import (name) @title)
(constant id: (name) @constant)
[(nominal id: (name) @type)
 (record id: (name) @type)
 (protocol id: (name) @type)
 (generic !out id: (name) @type)
 (type_param id: (name) @type)]
(generic id: (name) @function out: (output))
(function n: (name) @function)
[(operation id: (name) @function)
 (external id: (name) @function)
 (test id: (name) @function)]
(parameter id: (name) @variable.parameter)
(returned (binding (name) @variable.parameter))
(field (binding (name) @property))
[(simple (binding (name) @variable))
 (statement_kind (binding (name) @variable))
 (conditional_binding (binding (name) @variable))
 (nominal (binding (name) @variable))]
((typed (binding (name) @variable)) (#not-eq? @variable "_"))
(simple id: (name) @variable)
(statement_kind id: (name) @variable)
(statement_kind n: (name) @variable)
(statement_kind local_name: (name) @variable)
(statement_kind first_member: (name) @property)
(statement_kind member: (name) @property)
((unpack (name) @variable) (#not-eq? @variable "_"))

; Qualified names keep the module and the referenced symbol separate.
(qualified id: (name) @title member: (name))
(named (qualified (name) @type .))
(derive id: (name) @type.builtin)
(implementation (qualified (name) @type .))
(generic (qualified (name) @type .))
(module_base id: (name) @title)
(primary id: (name) @title member: (name))
((primary member: (name) @function) (#not-match? @function "^[A-Z]"))
((primary id: (name) @function suffix: (call)) (#not-match? @function "^[A-Z]"))
(primary method: (name) @function)
(primary awaited_name: (qualified (name) @function .))
(attempts id: (qualified (name) @function .))
(attempts iface: (name) @type method: (name) @function)
(method_receiver id: (name) @variable)
(access trait: (name) @type method: (name) @function)
((access id: (name) @property) (#not-match? @property "^[A-Z][A-Z0-9_]*$"))
((primary !suffix !member id: (name) @variable) (#not-match? @variable "^[A-Z]"))
(initializer (name) @property)
(argument id: (name) @property)

; The resolver enforces the case of constants, types and ordinary names.
((primary !suffix !member id: (name) @constant)
 (#match? @constant "^[A-Z][A-Z0-9_]*$"))
((access id: (name) @constant)
 (#match? @constant "^[A-Z][A-Z0-9_]*$"))
((primary id: (name) @constructor suffix: (call))
 (#match? @constructor "^[A-Z]"))
((primary member: (name) @constructor)
 (#match? @constructor "^[A-Z]"))
((primary !suffix !member id: (name) @type) (#match? @type "^[A-Z][A-Z0-9_]*[a-z]"))
((name) @variable.special (#eq? @variable.special "_"))

; '<' and '>' are also binary operators.
(expr ["<" ">"] @operator)
(constraint ["<" ">"] @operator)
[(type_args "<" @punctuation.bracket)
 (type_params "<" @punctuation.bracket)
 (generics "<" @punctuation.bracket)
 (output "<" @punctuation.bracket)
 (test "<" @punctuation.bracket)
 (close ">" @punctuation.bracket)]
