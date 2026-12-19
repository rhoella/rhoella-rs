// The rhoella-wasm node smoke (rhoella/rhoella#266): the Rust core
// compiled to WebAssembly formats FTL through the same Bundle contract
// as the native bindings.
"use strict";
const assert = require("node:assert/strict");
const { WasmBundle } = require("./pkg/rhoella_wasm.js");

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

console.log("test wasm: ok");
