The CLDR test fixtures: the sealed rhoella-cldr data package bytes
(manifest.json, plural-rules.json, list-patterns.json, calendars/*.json,
rbnf/*.json — sha256-sealed per artifact in manifest.json).

rhoella does NOT bundle CLDR data: the runtime data lives in the
optional rhoella-cldr package. These copies exist ONLY for the test
suite, which needs the sealed bytes locally until that package is cut
(rhoella-cldr v0.1.0); when it exists, point the loader at the
installed package instead. The bytes are the seal — refresh only by
re-copying from rhoella/rhoella vendor/cldr/ at the release pin, never
hand-edit (every load verifies the sha256 seals, so a corrupted copy
fails loudly with a checksum mismatch).
