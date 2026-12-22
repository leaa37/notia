//! The `{{name}}` placeholders of the AI and Image nodes' prompts: each one
//! takes the value of the node's input of that name, as text when it is
//! text and as JSON otherwise.

use serde_json::{Map, Value};

/// The names a text's placeholders use, in order and without repeats.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        if super::is_valid_id(name) && !names.iter().any(|known| known == name) {
            names.push(name.to_string());
        }
        rest = &after[end + 2..];
    }
    names
}

/// A value as a prompt shows it: a text as it is, anything else as JSON.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => serde_json::to_string_pretty(other).unwrap_or_default(),
    }
}

/// The text with each placeholder replaced by its input's value; one
/// without a value is left empty.
pub fn render(text: &str, values: &Map<String, Value>) -> String {
    let mut rendered = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let name = after[..end].trim();
        rendered.push_str(&rest[..start]);
        if super::is_valid_id(name) {
            rendered.push_str(&values.get(name).map(value_text).unwrap_or_default());
        } else {
            rendered.push_str(&rest[start..start + 2 + end + 2]);
        }
        rest = &after[end + 2..];
    }
    rendered.push_str(rest);
    rendered
}

/// The placeholders that name no input of the node.
pub fn unknown<'a>(text: &str, inputs: impl Iterator<Item = &'a str> + Clone) -> Vec<String> {
    placeholders(text).into_iter().filter(|name| !inputs.clone().any(|input| input == name)).collect()
}
