; Raku and NQP. Olo's grammar (grammars/raku) is flat: its scanner names
; each stretch by what it is, so every node here is a leaf.

(comment) @comment
(pod) @comment.documentation
(pod_directive) @keyword.directive
(pod_heading) @markup.heading

(string) @string
(escape) @string.escape
(regex) @string.regexp
(character_class) @constant.character
(number) @number

(keyword) @keyword
(label) @label
(type) @type
(function) @function
(call) @function.call
(method) @function.method.call
(constant) @constant.builtin
(special_variable) @variable.builtin
(attribute) @attribute

(variable) @variable
(operator) @operator
(punctuation) @punctuation.delimiter
