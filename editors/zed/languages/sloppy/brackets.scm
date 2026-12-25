("(" @open ")" @close)
("{" @open "}" @close)
[(type_args "<" @open (close ">" @close))
 (type_params "<" @open (close ">" @close))
 (generics "<" @open (close ">" @close))
 (output "<" @open (close ">" @close))
 (test "<" @open (close ">" @close))]
