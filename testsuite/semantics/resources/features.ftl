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

func-unknown = N { NUMBER($n, min: 2) }
func-missing-var = { FN($absent) }

unicode-U-escape = {"\U01F602"}
unicode-u-escape = {"A"}

self-cycle = { self-cycle }
