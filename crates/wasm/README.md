# rhoella-wasm

The rhoella localization engine compiled to WebAssembly with wasm-bindgen —
the production Rust core of [rhoella-rs](https://github.com/rhoella/rhoella-rs)
for browsers and edge runtimes: Fluent (FTL) bundles and the MessageFormat 2
v1 core subset, plus the CLDR data seam.

## Usage

```js
import init, { WasmBundle, mf2_format } from "rhoella-wasm";

await init(); // fetch the wasm

const bundle = new WasmBundle("en-US");
bundle.add_resource("hello = Hello, { $name }!");
bundle.format("hello", null, { name: "world" }); // "Hello, world!"

mf2_format("hello {$place}", { place: "world" }, "en-US"); // "hello world"
```

## API

- `WasmBundle(locale)` — `add_resource(source)`, `format(id, attribute, vars)`
  (string vars map; returns the rendered string, `null` for a no-value
  message), `has_message(id)`, `errors()` (`[{ type, desc }]`).
- `mf2_format(source, params, locale)` — a MessageFormat 2 message (the v1
  core subset: simple / complex messages, `.input` / `.local`, placeholders,
  `:number` / `:string` / `:spellout` / `:ordinal`; no `.match` selection).
- `set_cldr_manifest(manifestText)` and `add_cldr_artifact(path, text)` — the
  sealed CLDR package from host strings (there is no filesystem in the
  browser). With the package attached, Fluent's numeric plural select and
  MF2's `:number` format through the CLDR data; reads stay checksum-verified
  against the manifest seal.

## License

BSD-2-Clause.

Source: [rhoella/rhoella-rs](https://github.com/rhoella/rhoella-rs) (`crates/wasm`).
