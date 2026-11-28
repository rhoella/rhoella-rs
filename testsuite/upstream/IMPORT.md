# Upstream import

The fixtures under `fixtures/` are imported verbatim from

    https://github.com/projectfluent/fluent
    test/fixtures/
    commit 3dbb402ed5af6b64f5c09faeb067acff127a0f34

These are the cross-implementation parser fixtures of the Fluent spec —
the same set the official fluent.js, fluent-rs, ruby-fluent and
python-fluent parsers run. They are the parse-conformance layer of this
testsuite; the resolution layer lives in `../semantics`.

License: Apache-2.0 (see LICENSE, NOTICE).

To re-import: copy the new `test/fixtures/` at the pinned commit, update
the commit here, and re-run `tools/gen_manifest.rb` to re-triage the
conformance manifest.
