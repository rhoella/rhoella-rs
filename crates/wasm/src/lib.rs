//! rhoella-wasm (rhoella/rhoella#266): the rhoella Fluent engine compiled
//! to WebAssembly with wasm-bindgen — the production Rust core for
//! browsers and edge runtimes. The Fluent surface rides the same
//! `Bundle` as the native bindings: parse FTL resources, format messages
//! and attributes with string variables, read the construction-error
//! records. The MessageFormat 2 v1 core subset rides `mf2_format`.

use std::collections::HashMap;

use rhoella::Bundle;
use wasm_bindgen::prelude::*;

fn js_error(error: rhoella::FluentError) -> JsValue {
    JsValue::from_str(&error.to_string())
}

fn vars_from(value: Option<JsValue>) -> Result<HashMap<String, String>, JsValue> {
    let Some(value) = value else {
        return Ok(HashMap::new());
    };
    if value.is_null() || value.is_undefined() {
        return Ok(HashMap::new());
    }
    serde_wasm_bindgen::from_value::<HashMap<String, String>>(value)
        .map_err(|error| JsValue::from_str(&format!("vars must be a string map: {error}")))
}

/// A Fluent bundle in WebAssembly: add FTL resources, then format
/// messages or attributes with string variables.
#[wasm_bindgen]
pub struct WasmBundle {
    inner: Bundle,
}

#[wasm_bindgen]
impl WasmBundle {
    /// A new bundle for a locale (default "en-US"); the locale feeds the
    /// plural-category selector arm.
    #[wasm_bindgen(constructor)]
    pub fn new(locale: Option<String>) -> WasmBundle {
        let mut inner = Bundle::new();
        if let Some(locale) = locale {
            inner.set_locale(locale);
        }
        WasmBundle { inner }
    }

    /// Parse and add an FTL resource. Parser junk and duplicate ids are
    /// recorded on the bundle's error list (the core semantics); an
    /// invalid argument is a JS error.
    pub fn add_resource(&mut self, source: &str) -> Result<(), JsValue> {
        self.inner.add_resource(source).map(|_| ()).map_err(js_error)
    }

    /// Format a message (optionally one of its attributes) with a string
    /// variable map (`{ name: "value" }`). Returns the rendered string —
    /// `null` for a no-value message.
    pub fn format(
        &self,
        id: &str,
        attribute: Option<String>,
        vars: Option<JsValue>,
    ) -> Result<Option<String>, JsValue> {
        let vars = vars_from(vars)?;
        self.inner
            .format(id, &vars, attribute.as_deref())
            .map_err(js_error)
    }

    /// Whether the bundle defines a message.
    pub fn has_message(&self, id: &str) -> bool {
        self.inner.has_message(id)
    }

    /// The bundle's parse / override error records: `[{ type, desc }]`.
    pub fn errors(&self) -> js_sys::Array {
        let array = js_sys::Array::new();
        for error in self.inner.errors().iter() {
            let record = js_sys::Object::new();
            let _ = js_sys::Reflect::set(
                &record,
                &JsValue::from_str("type"),
                &JsValue::from_str(&error.error_type),
            );
            let _ = js_sys::Reflect::set(
                &record,
                &JsValue::from_str("desc"),
                &JsValue::from_str(&error.desc),
            );
            array.push(&record);
        }
        array
    }
}

/// Format a MessageFormat 2 message (the v1 core subset, rhoella/rhoella#269)
/// — the same contract as `rhoella::mf2_format`: the source pattern, a
/// string params map (omitted or null for none), and a locale (default
/// "en-US"). A malformed message is a JS error (the syntax error message).
#[wasm_bindgen]
pub fn mf2_format(
    source: &str,
    params: Option<JsValue>,
    locale: Option<String>,
) -> Result<String, JsValue> {
    let params = vars_from(params)?;
    rhoella::mf2_format(source, &params, locale.as_deref().unwrap_or("en-US")).map_err(js_error)
}

/// Supply the sealed CLDR data package from host strings — there is no
/// filesystem in the browser: pass the package's `manifest.json` text
/// first, then each artifact's JSON text by its manifest path with
/// `add_cldr_artifact`. Reads stay checksum-verified against the manifest
/// seal (a mismatch is a JS error). With the package attached, the
/// locale surfaces work in wasm: Fluent's numeric plural select and
/// MF2's `:number` / `:spellout` / `:ordinal`.
#[wasm_bindgen]
pub fn set_cldr_manifest(manifest: &str) -> Result<(), JsValue> {
    rhoella::cldr_data::load_cldr_data_text(manifest).map_err(js_error)
}

/// Register one CLDR artifact's JSON text for the in-memory package
/// (see `set_cldr_manifest`), keyed by its manifest path — for example
/// `plural-rules.json`, `number-symbols.json`, `units/en.json`.
#[wasm_bindgen]
pub fn add_cldr_artifact(path: &str, text: &str) {
    rhoella::cldr_data::set_artifact_text(path, text)
}
