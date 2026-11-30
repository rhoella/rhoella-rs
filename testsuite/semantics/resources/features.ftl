# Attributes, term parameters, member references, functions, escapes.
-brand = Metanorma
  .tagline = the standard
  .kind = std

-brand-named = { $name } Metanorma

term-param = { -brand-named(name: "ISO") }

msg-attr-ref = See { brand-msg.attr }.
brand-msg = plain
  .attr = the introduction

term-attr-ref = See { -brand.tagline }.

attr-selector = { -brand.kind ->
   *[std] standard label
   [alt] alternative label
}

missing-attr-ref = See { brand-msg.absent } here.

func-unknown = N { UNREGISTERED($n, min: 2) }
func-missing-var = { FN($absent) }
func-number = N { NUMBER($n) }
func-number-fraction = N { NUMBER($n, minimumFractionDigits: 2) }
func-number-grouping = N { NUMBER($n) }
select-plural = { $n ->
    [one] one item
   *[other] many items
}
select-plural-exact = { $n ->
    [3] exactly three
   *[other] many items
}

unicode-U-escape = {"\U01F602"}
unicode-u-escape = {"A"}

self-cycle = { self-cycle }

term-shadow = { -brand-named }

-brand-gender = ship
  .gender = { $style ->
   *[none] It
    [chicago] She
  }
attr-args-placeable = { -brand-gender.gender(style: "chicago") }

nested-placeable = { { "Foo" } }
literal-string-selector = { "a" ->
   [a] A
  *[b] B
}
literal-number-selector = { 1 ->
   [1] One
  *[other] Other
}
null-value-message =
  .attr = the attribute
null-value-ref = Before { null-value-message } After
attr-self-value = Qux
  .attr = { attr-self-value } Attribute
attr-self-ref = See { attr-self-value.attr }.
