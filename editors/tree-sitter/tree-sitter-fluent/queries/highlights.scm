; Fluent (FTL) syntax highlighting for tree-sitter.
; Scopes follow the Semalume Fluent bindings (languages/fluent/fluent.smls).

; Comments
(comment) @comment
(group_comment) @comment.documentation
(resource_comment) @comment.documentation

; Definitions and references
(message id: (identifier) @constant)
(term id: (term_id) @constant)
(message_reference (identifier) @constant)
(term_reference (term_id) @constant)
(attribute name: (identifier) @property)
(attribute_accessor (identifier) @property)

; Variables and functions
(variable_reference (identifier) @variable)
(function_reference name: (identifier) @function)
((function_reference name: (identifier) @function.builtin) (#match? @function.builtin "^[A-Z]+$"))
(named_argument name: (identifier) @constant)

; Select expression variants
(variant_key_name) @constant

; Literals
(string_literal) @string
(escape_sequence) @string.escape
(number_literal) @number
((number_literal) @number.float (#match? @number.float "\\."))

; Punctuation
["{" "}" "$" "->" "*"] @punctuation.special
["[" "]" "(" ")" "."] @punctuation.bracket
["," ":"] @punctuation.delimiter
"=" @operator
