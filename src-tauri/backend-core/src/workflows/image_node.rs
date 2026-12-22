//! The Image node: it generates an image, or edits the one it gets, with
//! the same engine as `generate_image`, `edit_image` and `/image`. Its
//! prompt has `{{name}}` placeholders like the AI node's; a `prompt` that
//! arrives by wire replaces it. This module builds the engine's arguments;
//! the adapter runs the engine and keeps the image in the run's folder.

use serde_json::{json, Map, Value};

use super::templates;
use super::ImageNodeConfig;
use crate::image_generation::{edit_job, generate_job, ImageJob};

/// The reference of the image an edit starts from, which the adapter
/// replaces with the image that arrived.
pub const INPUT_IMAGE_REFERENCE: &str = "imagen-de-entrada";

fn size_arguments(config: &ImageNodeConfig, arguments: &mut Value) {
    if let Some(aspect) = &config.aspect {
        arguments["aspect"] = json!(aspect);
    } else {
        if let Some(width) = config.width {
            arguments["width"] = json!(width);
        }
        if let Some(height) = config.height {
            arguments["height"] = json!(height);
        }
    }
}

/// Whether the node's aspect or size is one the engine takes.
pub fn check_size(config: &ImageNodeConfig) -> Result<(), String> {
    let mut arguments = json!({ "prompt": "x" });
    size_arguments(config, &mut arguments);
    generate_job(&arguments, 0).map(|_| ()).map_err(|error| error.message)
}

/// A folder of the library: relative, without `..`, `.` or empty parts.
pub fn is_valid_folder(folder: &str) -> bool {
    let folder = folder.trim();
    let folder = if folder.starts_with('/') { "" } else { folder.trim_end_matches('/') };
    !folder.is_empty()
        && !folder.contains(['\\', ':'])
        && folder.split('/').all(|part| !part.trim().is_empty() && part != "." && part != "..")
}

/// What the node runs: a new image, or an edit of the one that arrived.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageStep {
    pub job: ImageJob,
    /// It edits the image of its `image` input.
    pub edit: bool,
}

/// The engine's job for the node's inputs.
pub fn job(config: &ImageNodeConfig, inputs: &Map<String, Value>, random_seed: i64) -> Result<ImageStep, String> {
    let wired = inputs.get("prompt").and_then(Value::as_str).map(str::trim).filter(|prompt| !prompt.is_empty());
    let prompt = match wired {
        Some(prompt) => prompt.to_string(),
        None => templates::render(&config.prompt, inputs).trim().to_string(),
    };
    if prompt.is_empty() {
        return Err("No hay prompt: ni el del nodo ni uno por cable.".to_string());
    }
    let edit = inputs.get("image").is_some_and(|image| !image.is_null());
    let mut arguments = if edit { json!({ "image": INPUT_IMAGE_REFERENCE, "instruction": prompt }) } else { json!({ "prompt": prompt }) };
    size_arguments(config, &mut arguments);
    if let Some(seed) = inputs.get("seed").filter(|seed| !seed.is_null()) {
        arguments["seed"] = seed.clone();
    }
    let job = if edit { edit_job(&arguments, random_seed) } else { generate_job(&arguments, random_seed) }.map_err(|error| error.message)?;
    Ok(ImageStep { job, edit })
}

/// The value an image travels with between nodes: a reference to its file
/// in the run's folder, never the image itself.
pub fn image_value(id: &str, width: u32, height: u32) -> Value {
    json!({ "image": id, "mimeType": "image/png", "width": width, "height": height })
}

/// The image id a value names (`image`), when it is one.
pub fn image_id(value: &Value) -> Option<&str> {
    value.get("image").and_then(Value::as_str).filter(|id| is_valid_image_id(id))
}

/// An image id: what Notia names an image file of a run (letters, digits,
/// `-` and `_`).
pub fn is_valid_image_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 80 && id.chars().all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
}

/// The outputs of an Image node.
pub fn node_outputs(id: &str, (width, height): (u32, u32), seed: i64) -> Map<String, Value> {
    let mut outputs = Map::new();
    outputs.insert("image".into(), image_value(id, width, height));
    outputs.insert("width".into(), json!(width));
    outputs.insert("height".into(), json!(height));
    outputs.insert("seed".into(), json!(seed));
    outputs
}
