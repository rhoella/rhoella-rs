// The rhoella-wasm node smoke (rhoella/rhoella#266): the Rust core
// compiled to WebAssembly formats FTL through the same Bundle contract
// as the native bindings.
"use strict";
const assert = require("node:assert/strict");
const { WasmBundle, mf2_format } = require("./pkg/rhoella_wasm.js");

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

console.log("test wasm: ok");
