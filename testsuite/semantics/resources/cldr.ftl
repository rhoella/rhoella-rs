# The CLDR-function vectors: the sealed package surfaces exercised
# through catalog messages at the engine defaults (isolation off).
# Expected values are transcribed from real renders, cross-checked
# against twitter_cldr 6.14 (tools/verify_cldr.rb --twitter).
clause = Clause { SPELLOUT($n) }
clause-ja = Clause { SPELLOUT($n, locale: "ja") }
clause-zh = Clause { SPELLOUT($n, locale: "zh") }
clause-big = Clause { SPELLOUT($n, locale: "ja") }
clause-negative = Clause { SPELLOUT($n) }
annex = Annex { ORDINAL($n) }
annex-de = Annex { ORDINAL($n, locale: "de") }
annex-ja = Annex { ORDINAL($n, locale: "ja") }
annex-hundred = Annex { ORDINAL($n, locale: "de") }
refs = See { LIST($items) }
refs-or = See { LIST($items, conj: "or") }
refs-ja = See { LIST($items, locale: "ja") }
refs-zh = See { LIST($items, locale: "zh") }
refs-single = See { LIST($items) }
refs-unknown-locale = See { LIST($items, locale: "xx") }
spellout-fallback = { SPELLOUT($n) }
ordinal-fallback = { ORDINAL($n) }
