; MessageFormat 2 (MF2) syntax highlighting for tree-sitter.
; Scopes follow the Semalume MF2 bindings (languages/mf2/mf2.smls).

; Keywords
(input_keyword) @keyword
(local_keyword) @keyword
(match_keyword) @keyword

; Names
(variable_reference (identifier) @variable)
(function_name (identifier) @function)
(markup name: (_) @property)
(option name: (_) @property)
(attribute name: (_) @property)
(catchall_key) @operator

; Literals
(quoted_literal) @string
(escape) @string.escape
(unquoted_literal) @constant
((unquoted_literal) @number (#match? @number "^-?[0-9]+(\\.[0-9]+)?$"))

; Punctuation
["{{" "}}" "|" ":"] @punctuation.delimiter
["{" "}" "$" "@"] @punctuation.special
(markup_sigil) @punctuation.special
"=" @operator
