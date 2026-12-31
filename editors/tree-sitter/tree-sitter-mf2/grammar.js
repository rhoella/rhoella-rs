module.exports = grammar({
  name: 'mf2',

  extras: $ => [/[ \t\r\n\u3000]/],

  rules: {
    source_file: $ => optional(choice(
      $.complex_message,
      $.quoted_message,
      $.simple_message,
    )),

    // `.input {...}` / `.local $x = {...}` declarations followed by a
    // quoted body or a `.match` (higher dynamic precedence than the
    // simple message that would otherwise swallow the declaration text).
    complex_message: $ => prec.dynamic(1, choice(
      seq(repeat1($.declaration), $.quoted_body),
      seq(repeat($.declaration), $.match_body),
    )),

    quoted_message: $ => $.quoted_body,

    simple_message: $ => repeat1($._pattern_element),

    quoted_body: $ => seq('{{', repeat($._pattern_element), '}}'),

    declaration: $ => choice($.input_declaration, $.local_declaration),

    input_declaration: $ => seq(
      $.input_keyword,
      $.expression,
    ),

    local_declaration: $ => seq(
      $.local_keyword,
      $.variable_reference,
      '=',
      $.expression,
    ),

    input_keyword: _ => token(prec(1, '.input')),
    local_keyword: _ => token(prec(1, '.local')),
    match_keyword: _ => token(prec(1, '.match')),

    match_body: $ => seq(
      $.match_keyword,
      repeat1($.variable_reference),
      repeat1($.variant),
    ),

    variant: $ => seq(
      repeat1($.variant_key),
      $.quoted_body,
    ),

    variant_key: $ => choice(
      $.catchall_key,
      $.quoted_literal,
      $.unquoted_literal,
    ),

    catchall_key: _ => token('*'),

    _pattern_element: $ => choice(
      $.expression,
      $.escape,
      $.text,
    ),

    text: _ => token(/[^\\{} \t\r\n\u3000][^\\{}]*/),
    escape: _ => token(/\\([\\{|}])/),

    expression: $ => seq(
      '{',
      choice($.markup, $._expression_body),
      '}',
    ),

    markup: $ => seq(
      $.markup_sigil,
      field('name', $._qualified_name),
      repeat($.option),
      repeat($.attribute),
      optional('/'),
    ),

    markup_sigil: _ => token(/#\/|#|\//),

    _expression_body: $ => choice(
      // A function-only expression: `{ :number }`.
      seq(':', $.function_name, repeat($.option), repeat($.attribute)),
      // An operand with an optional function and attributes:
      // `{ $n :number minimumFractionDigits=2 @attr }`.
      seq(
        $._operand,
        optional(seq(':', $.function_name, repeat($.option))),
        repeat($.attribute),
      ),
    ),

    _operand: $ => choice(
      $.variable_reference,
      $.quoted_literal,
      $.unquoted_literal,
    ),

    function_name: $ => $._qualified_name,

    _qualified_name: $ => seq(
      field('name', $.identifier),
      optional(seq(':', field('method', $.identifier))),
    ),

    option: $ => seq(
      field('name', $._qualified_name),
      '=',
      field('value', choice(
        $.variable_reference,
        $.quoted_literal,
        $.unquoted_literal,
      )),
    ),

    attribute: $ => seq(
      '@',
      field('name', $._qualified_name),
      optional(seq('=', field('value', choice($.quoted_literal, $.unquoted_literal)))),
    ),

    variable_reference: $ => seq('$', field('name', $.identifier)),

    quoted_literal: $ => seq(
      '|',
      repeat(choice($.escape, $._quoted_text)),
      '|',
    ),

    _quoted_text: _ => token.immediate(/[^\\|]+/),

    identifier: _ => /[A-Za-z_+][A-Za-z0-9_.\-+]*/,
    unquoted_literal: _ => /[A-Za-z0-9_.+\-][A-Za-z0-9_.+\-]*/,
  },
});
