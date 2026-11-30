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

## Consumers

Every runtime in the fleet consumes this suite; none keeps private
fixtures.

| Runtime | Repository | Consumption |
| --- | --- | --- |
| Ruby (reference) | [rhoella/rhoella](https://github.com/rhoella/rhoella) | working copy at `testsuite/`, the generating reference |
| Python | [rhoella/rhoella-py](https://github.com/rhoella/rhoella-py) | vendored at `testsuite/`, CI diffs against this repo at the pinned tag |
| Rust | [rhoella/rhoella-rs](https://github.com/rhoella/rhoella-rs) | vendored at `testsuite/`, CI diffs against this repo at the pinned tag |
| TypeScript | [rhoella/rhoella-ts](https://github.com/rhoella/rhoella-ts) | vendored at `testsuite/`, CI diffs against this repo at the pinned tag |

## Upstream provenance

The suite carries two upstream imports, each with its verbatim IMPORT
and licensing notes checked in beside the fixtures:

- Parse fixtures: `upstream/fixtures/` — projectfluent/fluent
  `test/fixtures/` at commit `3dbb402ed5af6b64f5c09faeb067acff127a0f34`,
  Apache-2.0 (`upstream/IMPORT.md`, `upstream/LICENSE`, `upstream/NOTICE`).
- Behavior fixtures: `upstream/behavior/` — fluent-rs
  `fluent-bundle/tests/fixtures/*.yaml` at commit
  `0f87afbbc3fe7d20c61a3fc75cb5d0e123aefdda` (2026-09-27), Apache-2.0
  (`upstream/behavior/IMPORT.md`, `upstream/behavior/LICENSE-APACHE-fluent-rs`);
  plus the frozen 2019 legacy `.ftl` + `.json` behavior pair suite under
  `upstream/behavior/legacy-2019/` (historical reference only).

## Published snapshot and sync

This repository is the published snapshot of the fleet testsuite; the
generating reference remains [rhoella/rhoella](https://github.com/rhoella/rhoella),
whose working copy at `testsuite/` is kept byte-identical to this
snapshot. Runtime repos vendor the suite at a pinned tag of this
repository and their CI clones the tag and diffs the vendored copy
against it, so drift fails loudly. Content changes land in the
rhoella/rhoella working copy first and are then published here as a new
versioned snapshot.

## Versioning

The suite is versioned by the `VERSION` file and `v`-prefixed tags of
this repository. Every content tranche bumps `VERSION`, tags the
snapshot, and consumers bump their pinned ref deliberately. The suite
content is generated from rhoella/rhoella. `v0.1.1` carried the same
vectors as `v0.1.0` and corrected the documented consumption command
(the CI diff excludes the clone's `.git` metadata). `v0.1.2` widened
the vectors with the new engine coverage — the function registry (the
NUMBER builtin), CLDR plural-category selectors, Unicode placeable
isolation at the engine defaults and the null-value ruling.
`v0.1.3`/`v0.1.4` pin the isolation-off default (normative publication)
and extend the vectors with the sealed CLDR package surfaces — SPELLOUT,
ORDINAL and LIST through the default registry (`cldr-*` cases over
`semantics/resources/cldr.ftl`), with the expected strings
cross-checked against twitter_cldr 6.14 for en/ja/zh. The runtime
contract — layout, manifest schema, fixture formats, vector formats,
consumption rules — is specified in `RUNTIME-CONTRACT.md`.
