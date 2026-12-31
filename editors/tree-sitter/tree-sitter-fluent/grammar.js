module.exports = grammar({
  name: 'fluent',

  extras: $ => [/[ \t]/],

  conflicts: $ => [[$.variant], [$.default_variant], [$.pattern], [$.variant_list]],

  rules: {
    source_file: $ => repeat($._entry),

    _entry: $ => choice(
      $.message,
      $.term,
      $.resource_comment,
      $.group_comment,
      $.comment,
      $._blank,
    ),

    _blank: _ => /\r?\n|\r/,

    resource_comment: _ => token(prec(3, /###[^\r\n]*/)),
    group_comment: _ => token(prec(2, /##[^\r\n]*/)),
    comment: _ => token(prec(1, /#[^\r\n]*/)),

    message: $ => seq(
      field('id', $.identifier),
      '=',
      optional(field('value', $.pattern)),
      repeat($.attribute),
    ),

    term: $ => seq(
      field('id', $.term_id),
      '=',
      field('value', $.pattern),
      repeat($.attribute),
    ),

    attribute: $ => seq(
      $._attribute_start,
      field('name', $.identifier),
      '=',
      optional(field('value', $.pattern)),
    ),

    _attribute_start: _ => /\r?\n[ \t]+\./,
    _cont_start: _ => /\r?\n[ \t]+/,

    pattern: $ => repeat1($._pattern_element),

    _pattern_element: $ => choice(
      $.text,
      $.placeable,
      $.continuation,
    ),

    continuation: $ => seq($._cont_start, choice($.text, $.placeable)),

    text: _ => /[^{}\r\n]+/,

    placeable: $ => seq(
      '{',
      choice($.select_expression, $._inline_expression),
      '}',
    ),

    select_expression: $ => seq(
      field('selector', $._inline_expression),
      '->',
      $.variant_list,
      repeat(choice($._blank, $._cont_start)),
    ),

    variant_list: $ => repeat1(choice($.variant, $.default_variant)),

    variant: $ => prec.dynamic(1, seq(
      choice($._cont_start, $._blank),
      $.variant_key,
      optional($.pattern),
    )),

    default_variant: $ => prec.dynamic(1, seq(
      choice($._cont_start, $._blank),
      alias(token(prec(1, '*')), '*'),
      $.variant_key,
      optional($.pattern),
    )),

    variant_key: $ => seq(
      alias(token(prec(1, '[')), '['),
      choice($.variant_key_name, $.number_literal),
      ']',
    ),

    variant_key_name: _ => /[A-Za-z_][A-Za-z0-9_-]*/,

    _inline_expression: $ => choice(
      $.string_literal,
      $.number_literal,
      $.function_reference,
      $.term_reference,
      $.variable_reference,
      $.message_reference,
      $.placeable,
    ),

    string_literal: $ => seq(
      '"',
      repeat(choice($.escape_sequence, $._string_char)),
      '"',
    ),

    _string_char: _ => token.immediate(/[^"\\]+/),
    escape_sequence: _ => token.immediate(/\\(["\\]|u[0-9a-fA-F]{4}|U[0-9a-fA-F]{6})/),

    number_literal: _ => token(/-?[0-9]+(\.[0-9]+)?/),

    function_reference: $ => seq(
      field('name', $.identifier),
      $.call_arguments,
    ),

    message_reference: $ => seq(
      $.identifier,
      optional($.attribute_accessor),
    ),

    term_reference: $ => seq(
      $.term_id,
      optional($.attribute_accessor),
      optional($.call_arguments),
    ),

    attribute_accessor: $ => seq('.', $.identifier),

    variable_reference: $ => seq('$', $.identifier),

    call_arguments: $ => seq(
      '(',
      optional($.argument_list),
      ')',
    ),

    argument_list: $ => seq(
      $.argument,
      repeat(seq(',', $.argument)),
      optional(','),
    ),

    argument: $ => choice($.named_argument, $._inline_expression),

    named_argument: $ => seq(
      field('name', $.identifier),
      ':',
      choice($.string_literal, $.number_literal),
    ),

    identifier: _ => /[A-Za-z_][A-Za-z0-9_-]*/,
    term_id: _ => /-[A-Za-z][A-Za-z0-9_-]*/,
  },
});
