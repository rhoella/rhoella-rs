// The rhoella-wasm node smoke (rhoella/rhoella#266): the Rust core
// compiled to WebAssembly formats FTL through the same Bundle contract
// as the native bindings.
"use strict";
const assert = require("node:assert/strict");
const { WasmBundle, mf2_format, set_cldr_manifest, add_cldr_artifact } = require("./pkg/rhoella_wasm.js");

const bundle = new WasmBundle("en-US");
bundle.add_resource(`
hello = Hello, { $name }!
hello-attr = Base
  .short = Hi
items-kind = { $kind ->
    [letter] A letter
   *[other] Other kind
}
-with = with
uses-term = { -with } care
`);

assert.equal(bundle.has_message("hello"), true);
assert.equal(bundle.has_message("nope"), false);
assert.equal(bundle.format("hello", null, { name: "rhoella" }), "Hello, rhoella!");
assert.equal(bundle.format("hello-attr", null, null), "Base");
assert.equal(bundle.format("hello-attr", "short", null), "Hi");
assert.equal(bundle.format("items-kind", null, { kind: "letter" }), "A letter");
assert.equal(bundle.format("items-kind", null, { kind: "zzz" }), "Other kind");
assert.equal(bundle.format("uses-term", null, null), "with care");
assert.equal(bundle.errors().length, 0);

const junk = new WasmBundle();
junk.add_resource("ok = fine\njunk line here\n");
assert.equal(junk.has_message("ok"), true);
const errors = junk.errors();
assert.equal(errors.length, 1);
assert.equal(errors[0].type, "Parser");
assert.match(errors[0].desc, /junk line/);

assert.throws(() => bundle.format("absent", null, null), /unknown message/);

// MessageFormat 2 (the v1 core subset, rhoella/rhoella#269): the same
// wasm module exports mf2_format — the oracle cases from
// testsuite/fuzz/mf2-oracle.json that need no CLDR data package (the
// wasm host has no filesystem: a :number call falls back to the
// placeholder source until the CLDR seam supplies the sealed data).
assert.equal(mf2_format("hello {$place}", { place: "world" }, "en-US"), "hello world");
assert.equal(mf2_format("{0.1}", undefined, "en-US"), "0.1");
assert.equal(mf2_format("{-4.2}", null, "en-US"), "-4.2");
assert.equal(mf2_format("{42 :string}", {}, "en-US"), "42");
assert.equal(mf2_format("a {$a} b {|c|} d", { a: "A" }, "en-US"), "a A b c d");
assert.equal(mf2_format(".local $a = {|bar|} {{bar {$a}}}", {}, "en-US"), "bar bar");
assert.equal(mf2_format("{$x}", {}, "en-US"), "{$x}");
assert.equal(mf2_format("{|abc| :number}", {}, "en-US"), "{|abc| :number}");
assert.equal(mf2_format("{4.2 :number}", {}, "en-US"), "{4.2 :number}");
assert.throws(() => mf2_format("hello {", {}, "en-US"), /ParseError.*expected an operand/i);

// The CLDR seam (rhoella/rhoella#266): the host supplies the sealed
// package from strings — the manifest text, then each artifact by its
// manifest path. Reads stay seal-verified.
const crypto = require("node:crypto");
const seal = (text) => crypto.createHash("sha256").update(text).digest("hex");
const cldrArtifacts = {
  "plural-rules.json": JSON.stringify({
    cardinal: { en: { one: "i = 1 and v = 0", other: "" } },
  }),
  "number-symbols.json": JSON.stringify({
    locales: {
      en: {
        locale: "en",
        symbols: { decimal: ".", group: ",", minusSign: "-" },
        minimum_grouping_digits: "1",
        decimal_pattern: "#,##0.###",
      },
    },
  }),
};
const seals = {};
for (const [path, text] of Object.entries(cldrArtifacts)) seals[path] = { sha256: seal(text) };
set_cldr_manifest(JSON.stringify({ cldr_release: "0.0-test", locales: ["en"], artifacts: seals }));
for (const [path, text] of Object.entries(cldrArtifacts)) add_cldr_artifact(path, text);

// With the package attached: MF2 :number formats through the CLDR symbols,
assert.equal(mf2_format("{1234.5 :number}", {}, "en"), "1,234.5");
// and the Fluent numeric plural select takes the CLDR category.
const pluralBundle = new WasmBundle("en");
pluralBundle.add_resource("n = { $count ->\n    [one] one item\n   *[other] many items\n}\n");
assert.equal(pluralBundle.format("n", null, { count: "1" }), "one item");
assert.equal(pluralBundle.format("n", null, { count: "2" }), "many items");
pluralBundle.free();

// A tampered artifact is refused by the seal.
add_cldr_artifact("number-symbols.json", "{}");
assert.equal(mf2_format("{1234.5 :number}", {}, "en"), "{1234.5 :number}");

console.log("test wasm: ok");
