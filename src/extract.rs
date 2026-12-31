//! The message catalog stub (rhoella/rhoella-rs#125, #144).
//!
//! Shared by the CLI (`rhoella extract`) and the MCP server
//! (`rhoella_extract`): per resource, per message — the id, the
//! attribute names, the `$variables` referenced and the message/term
//! ids referenced (in first-occurrence order).

use crate::cst::CstDiagnostic;
use crate::validate::ordered_attributes;
use crate::{CallArgs, Element};

/// The extraction result across the given `(label, source)` resources.
pub struct Catalog {
    /// `{"files": [{"path", "messages": [{"id", "attributes",
    /// "variables", "references"}]}]}` — the CLI's JSON tree.
    pub catalog: serde_json::Value,
    /// Parser diagnostics as `(file, diagnostic)` pairs, in file order.
    pub diagnostics: Vec<(String, CstDiagnostic)>,
    /// Total messages catalogued across the files.
    pub messages: usize,
}

/// Extract the catalog of `sources`.
pub fn extract(sources: &[(String, String)]) -> Catalog {
    let mut file_entries: Vec<serde_json::Value> = Vec::new();
    let mut diagnostics: Vec<(String, CstDiagnostic)> = Vec::new();
    let mut message_count = 0usize;
    for (file, source) in sources {
        for record in crate::cst::diagnostics(source) {
            diagnostics.push((file.clone(), record));
        }
        let mut message_entries: Vec<serde_json::Value> = Vec::new();
        for cst_entry in crate::cst::parse(source) {
            if cst_entry.kind != "message" {
                continue;
            }
            let Ok(parsed) = crate::parse(&cst_entry.text) else {
                continue;
            };
            let attribute_order: Vec<String> = cst_entry
                .attributes
                .as_ref()
                .map(|attributes| attributes.iter().map(|a| a.name.clone()).collect())
                .unwrap_or_default();
            for message in parsed {
                let mut variables: Vec<String> = Vec::new();
                let mut references: Vec<String> = Vec::new();
                if let Some(pattern) = &message.pattern {
                    collect(pattern, &mut variables, &mut references);
                }
                let attributes = ordered_attributes(&message.attributes, &attribute_order);
                for name in &attributes {
                    collect(&message.attributes[*name], &mut variables, &mut references);
                }
                let attribute_names: Vec<&String> = attributes;
                let mut object = serde_json::Map::new();
                object.insert("id".to_string(), serde_json::json!(message.id));
                object.insert("attributes".to_string(), serde_json::json!(attribute_names));
                object.insert("variables".to_string(), serde_json::json!(variables));
                object.insert("references".to_string(), serde_json::json!(references));
                message_entries.push(serde_json::Value::Object(object));
                message_count += 1;
            }
        }
        let mut object = serde_json::Map::new();
        object.insert("path".to_string(), serde_json::json!(file));
        object.insert(
            "messages".to_string(),
            serde_json::Value::Array(message_entries),
        );
        file_entries.push(serde_json::Value::Object(object));
    }
    let mut root = serde_json::Map::new();
    root.insert("files".to_string(), serde_json::Value::Array(file_entries));
    Catalog {
        catalog: serde_json::Value::Object(root),
        diagnostics,
        messages: message_count,
    }
}

fn push_unique(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|existing| existing == value) {
        list.push(value.to_string());
    }
}

fn collect(elements: &[Element], variables: &mut Vec<String>, references: &mut Vec<String>) {
    for element in elements {
        match element {
            Element::Var(name) => push_unique(variables, name),
            Element::MessageRef(id) => push_unique(references, id),
            Element::MessageAttr { id, .. } => push_unique(references, id),
            Element::TermRef { id, args } => {
                push_unique(references, id);
                if let Some(args) = args {
                    collect_args(args, variables, references);
                }
            }
            Element::TermAttr { id, args, .. } => {
                push_unique(references, id);
                if let Some(args) = args {
                    collect_args(args, variables, references);
                }
            }
            Element::FuncRef { args, .. } => collect_args(args, variables, references),
            Element::Select {
                selector, variants, ..
            } => {
                collect(std::slice::from_ref(selector), variables, references);
                for (_key, arm) in variants {
                    collect(arm, variables, references);
                }
            }
            _ => {}
        }
    }
}

fn collect_args(args: &CallArgs, variables: &mut Vec<String>, references: &mut Vec<String>) {
    for value in &args.positional {
        collect(std::slice::from_ref(value), variables, references);
    }
    for (_name, value) in &args.named {
        collect(std::slice::from_ref(value), variables, references);
    }
}
