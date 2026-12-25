(constant "const" @context id: (name) @name) @item
(nominal "type" @context id: (name) @name) @item
(record "struct" @context id: (name) @name) @item
(protocol "interface" @context id: (name) @name) @item
(implementation "impl" @context id: (qualified) @name) @item
(operation "fn" @context id: (name) @name) @item
(function "fn" @context [(name) "main"] @name) @item
(external "extern" @context "fn" @context id: (name) @name) @item
(test "test" @context id: (name) @name) @item
