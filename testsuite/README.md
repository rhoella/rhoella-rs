# rhoella testsuite — the single source of truth

Every fluent library in the Metanorma fleet runs THIS suite and no
other. No runtime may keep private fixtures: a test that matters goes
into this suite or it does not exist.

## Layers

1. **`upstream/` — the original Fluent parser fixtures**, imported
   verbatim from `projectfluent/fluent` `test/fixtures/` (commit
   recorded in `upstream/IMPORT.md`, Apache-2.0). These are the same
   cross-implementation fixtures the official fluent.js, fluent-rs,
   ruby-fluent and python-fluent parsers run. Each fixture mixes valid
   entries and Junk entries — that is deliberate: junk recovery is
   part of Fluent's parser contract.
2. **`manifest.json`** — the conformance contract for THIS engine
   against the upstream suite: per fixture, the upstream entry counts
   (valid/junk), whether rhoella accepts or rejects the whole file,
   and the status:
   - `conformant` — we match the upstream validity boundary
   - `gap` — upstream fully valid, we reject: a parser gap to close
   - `partial-gap` — upstream mixed, we reject the whole file: needs
     junk recovery
   - `lenient` — we accept content the reference parser junks
   The manifest is committed: behavior drift fails the suite.
3. **`semantics/`** — resolution vectors generated from the Ruby
   reference (`tools/gen_vectors.rb`): formatting, placeables,
   references, selectors, escapes, missing-variable fallback, depth
   and cycle errors.

## Running it

    ruby tools/run_conformance.rb                     # reference: upstream layer
    ruby tools/gen_vectors.rb && git diff --exit-code testsuite/semantics
    python3 runtimes/python/test_parity.py            # upstream + semantics
    (cd runtimes/rust && cargo test)
    (cd runtimes/typescript && npm test)

Every runtime asserts BOTH layers: its upstream classifications match
`manifest.json` exactly, and its resolutions reproduce
`semantics/expected/` byte-for-byte.
