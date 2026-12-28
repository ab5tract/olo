// A highlighting grammar for Raku (and NQP, which reads as Raku here).
// Raku can't be told apart token by token without knowing what came before
// (a "/" divides or opens a regex, a "<" compares or quotes words), so every
// token comes from the scanner in src/scanner.c, which keeps that state.
// The tree is flat: one node for each coloured stretch.
export default grammar({
  name: "raku",
  externals: $ => [
    $.comment, $.pod, $.pod_directive, $.pod_heading,
    $.string, $.escape, $.regex, $.character_class, $.number,
    $.variable, $.special_variable, $.keyword, $.type,
    $.function, $.call, $.method, $.constant, $.attribute, $.label,
    $.identifier, $.operator, $.punctuation,
  ],
  rules: {
    source_file: $ => repeat($._token),
    _token: $ => choice(
      $.comment, $.pod, $.pod_directive, $.pod_heading,
      $.string, $.escape, $.regex, $.character_class, $.number,
      $.variable, $.special_variable, $.keyword, $.type,
      $.function, $.call, $.method, $.constant, $.attribute, $.label,
      $.identifier, $.operator, $.punctuation,
    ),
  },
});
