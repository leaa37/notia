//! OpenCode Go (opencode.ai), Notia's AI provider.
//!
//! Go serves every text model through OpenAI's Chat Completions API (the
//! Console translates for the models whose own API is another one), so this
//! client speaks only that: it turns the internal messages and tools of the
//! provider adapter (calls under `message.tool_calls` without ids, results
//! named by their tool) into a Chat Completions request and the answer
//! (whole or as server-sent events) back into that internal shape. Go asks each client for its own
//! `User-Agent` and a stable `x-opencode-session` per conversation.
//!
//! It runs on the Rust HTTP client on every platform, Android included.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex, OnceLock,
};
use std::time::{Duration, Instant};

use futures::StreamExt;
use notia_backend_core::ai_settings::OPENCODE_GO_URL;
use notia_backend_core::{BackendError, BackendErrorCode};
use serde_json::{json, Value};

use super::ai_service::AiChatStreamDelta;

/// The model list changes when Go adds or retires a model.
const CATALOG_TTL: Duration = Duration::from_secs(10 * 60);
const CATALOG_TIMEOUT_SECS: u64 = 20;
const USAGE_TIMEOUT_SECS: u64 = 15;
/// A streamed answer lasts as long as the model writes (a whole page in a
/// tool call takes minutes): it fails only when nothing arrives for this
/// long, or when it passes [`STREAM_MAX_DURATION`].
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(180);
const STREAM_MAX_DURATION: Duration = Duration::from_secs(30 * 60);
/// Characters of a tool call's arguments between two progress lines.
const CALL_PROGRESS_STEP: usize = 2_000;
/// Longest provider detail shown in an error.
const MAX_ERROR_DETAIL_CHARS: usize = 240;
/// Reasoning efforts, least to most.
const EFFORT_ORDER: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// What a chat model of Go can do, from its model list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodeModel {
    pub id: String,
    pub tools: bool,
    pub vision: bool,
    pub reasoning: bool,
    /// Reasoning efforts it takes (`reasoning_effort`), least to most.
    pub efforts: Vec<String>,
    /// Whether it takes `temperature`.
    pub temperature: bool,
    pub context: Option<u64>,
    pub output: Option<u64>,
}

/// The chat models of a Go model list (`{"object":"list","data":[...]}`).
pub fn parse_catalog(payload: &Value) -> Vec<OpenCodeModel> {
    let flag = |model: &Value, pointer: &str| model.pointer(pointer).and_then(Value::as_bool) == Some(true);
    let mut models = payload
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|model| model.get("type").and_then(Value::as_str).is_none_or(|kind| kind == "chat"))
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str).map(str::trim).filter(|id| !id.is_empty())?;
            let mut efforts = model
                .pointer("/capabilities/reasoning/effort")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|effort| EFFORT_ORDER.contains(effort))
                .map(str::to_string)
                .collect::<Vec<_>>();
            efforts.sort_by_key(|effort| effort_rank(effort));
            Some(OpenCodeModel {
                id: id.to_string(),
                tools: flag(model, "/capabilities/tools/supported"),
                vision: model
                    .pointer("/modalities/input")
                    .and_then(Value::as_array)
                    .is_some_and(|inputs| inputs.iter().filter_map(Value::as_str).any(|input| input.starts_with("image/"))),
                reasoning: flag(model, "/capabilities/reasoning/supported"),
                efforts,
                temperature: flag(model, "/capabilities/temperature"),
                context: model.pointer("/limit/context").and_then(Value::as_u64),
                output: model.pointer("/limit/output").and_then(Value::as_u64),
            })
        })
        .collect::<Vec<_>>();
    models.sort_by(|left, right| left.id.cmp(&right.id));
    models.dedup_by(|left, right| left.id == right.id);
    models
}

fn effort_rank(effort: &str) -> usize {
    EFFORT_ORDER.iter().position(|known| *known == effort).unwrap_or(EFFORT_ORDER.len())
}

/// `reasoning_effort` of a call: the level asked (`think` is
/// `false`, `true` or a level) or the nearest one the model takes;
/// without thinking, its lowest. `None` sends none (the model's default).
pub fn reasoning_effort(think: &Value, model: Option<&OpenCodeModel>) -> Option<String> {
    let efforts = &model.filter(|model| model.reasoning)?.efforts;
    let lowest = || efforts.first().cloned();
    let wanted = match think {
        Value::Bool(false) | Value::Null => return lowest(),
        Value::String(level) if EFFORT_ORDER.contains(&level.as_str()) => effort_rank(level),
        _ => effort_rank("medium"),
    };
    let mut thinking = efforts.iter().filter(|effort| effort.as_str() != "none");
    thinking
        .clone()
        .find(|effort| effort_rank(effort) >= wanted)
        .or_else(|| thinking.next_back())
        .cloned()
}

/// MIME type of a base64 image, from its first bytes; PNG when unknown.
fn image_mime(base64: &str) -> &'static str {
    match base64.get(..6).unwrap_or(base64) {
        prefix if prefix.starts_with("/9j/") => "image/jpeg",
        prefix if prefix.starts_with("R0lGOD") => "image/gif",
        prefix if prefix.starts_with("UklGR") => "image/webp",
        _ => "image/png",
    }
}

fn image_part(image: &str) -> Value {
    let url = if image.starts_with("data:") { image.to_string() } else { format!("data:{};base64,{image}", image_mime(image)) };
    json!({ "type": "image_url", "image_url": { "url": url } })
}

/// A message with images, as text and image parts.
fn with_images(role: &str, text: &str, images: &[&str]) -> Value {
    let mut parts = vec![json!({ "type": "text", "text": text })];
    parts.extend(images.iter().map(|image| image_part(image)));
    json!({ "role": role, "content": parts })
}

/// The internal chat messages as Chat Completions messages. The internal
/// calls carry no ids and its results only the tool's name: each call gets an id
/// and each result the id of the first call of the same tool still
/// unanswered. A result without its call becomes a note of the person, and
/// the images of a result go in a message of the person after the results,
/// since a tool message only takes text.
pub fn chat_messages(messages: &Value) -> Value {
    let mut out = Vec::new();
    let mut unanswered: Vec<(String, String)> = Vec::new();
    let mut result_images: Vec<(String, Vec<String>)> = Vec::new();
    let flush_images = |out: &mut Vec<Value>, result_images: &mut Vec<(String, Vec<String>)>| {
        for (name, images) in result_images.drain(..) {
            let images = images.iter().map(String::as_str).collect::<Vec<_>>();
            out.push(with_images("user", &format!("Imágenes del resultado de {name}."), &images));
        }
    };
    for (index, message) in messages.as_array().into_iter().flatten().enumerate() {
        let role = message.get("role").and_then(Value::as_str).unwrap_or("user");
        let content = message.get("content").and_then(Value::as_str).unwrap_or_default();
        let images = message
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|image| !image.trim().is_empty())
            .collect::<Vec<_>>();
        if role == "tool" {
            let name = message.get("tool_name").and_then(Value::as_str).unwrap_or_default();
            let position = unanswered
                .iter()
                .position(|(_, called)| called == name)
                .or(if unanswered.is_empty() { None } else { Some(0) });
            match position {
                Some(position) => {
                    let (id, _) = unanswered.remove(position);
                    out.push(json!({ "role": "tool", "tool_call_id": id, "content": content }));
                }
                None => out.push(json!({ "role": "user", "content": format!("Resultado de {name}:\n{content}") })),
            }
            if !images.is_empty() {
                result_images.push((name.to_string(), images.iter().map(|image| image.to_string()).collect()));
            }
            continue;
        }
        flush_images(&mut out, &mut result_images);
        unanswered.clear();
        if role != "assistant" {
            out.push(if images.is_empty() { json!({ "role": role, "content": content }) } else { with_images(role, content, &images) });
            continue;
        }
        let calls = message
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(position, call)| {
                let name = call.pointer("/function/name").and_then(Value::as_str).unwrap_or_default().to_string();
                let id = call
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("call_{index}_{position}"));
                let arguments = match call.pointer("/function/arguments") {
                    Some(Value::String(text)) => text.clone(),
                    Some(Value::Null) | None => "{}".to_string(),
                    Some(other) => other.to_string(),
                };
                unanswered.push((id.clone(), name.clone()));
                json!({ "id": id, "type": "function", "function": { "name": name, "arguments": arguments } })
            })
            .collect::<Vec<_>>();
        if calls.is_empty() {
            out.push(json!({ "role": "assistant", "content": content }));
        } else {
            let content = if content.is_empty() { Value::Null } else { Value::String(content.to_string()) };
            out.push(json!({ "role": "assistant", "content": content, "tool_calls": calls }));
        }
    }
    flush_images(&mut out, &mut result_images);
    Value::Array(out)
}

/// Body of one Chat Completions call. Of `options` only the
/// `temperature` applies, and only to a model that takes it; the context
/// size is Go's business.
pub fn request_body(
    model: &str,
    messages: &Value,
    tools: &Value,
    think: &Value,
    options: &Value,
    capabilities: Option<&OpenCodeModel>,
    stream: bool,
) -> Value {
    let mut body = json!({ "model": model, "messages": chat_messages(messages), "stream": stream });
    if tools.as_array().is_some_and(|tools| !tools.is_empty()) {
        body["tools"] = tools.clone();
    }
    if let Some(effort) = reasoning_effort(think, capabilities) {
        body["reasoning_effort"] = Value::String(effort);
    }
    if let (Some(temperature), true) = (options.get("temperature"), capabilities.is_some_and(|model| model.temperature)) {
        body["temperature"] = temperature.clone();
    }
    // The Messages API, which Go translates some models to, needs a limit:
    // the model's own, whole, so a long answer (a page written in a tool
    // call, after its reasoning) is not cut before the model can end it.
    if let Some(output) = capabilities.and_then(|model| model.output) {
        body["max_tokens"] = json!(output);
    }
    body
}

/// Arguments of a call: Chat Completions sends them as JSON text. Text that
/// is not JSON stays text, so the agent tells the model it was invalid.
fn call_arguments(raw: &str) -> Value {
    if raw.trim().is_empty() {
        return json!({});
    }
    serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string()))
}

/// Text of a message content: a string or a list of text parts.
fn content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts.iter().filter_map(|part| part.get("text").and_then(Value::as_str)).collect(),
        _ => String::new(),
    }
}

/// Reasoning of a message or a delta: Go's field is `reasoning_content`;
/// some models send `reasoning`.
fn reasoning_text(message: &Value) -> Option<&str> {
    ["reasoning_content", "reasoning"]
        .iter()
        .find_map(|field| message.get(*field).and_then(Value::as_str))
        .filter(|text| !text.is_empty())
}

/// The provider's error message in a body, if it is one.
fn error_message(payload: &Value) -> Option<String> {
    let error = payload.get("error")?;
    let message = match error {
        Value::String(message) => message.clone(),
        other => other.get("message").and_then(Value::as_str).unwrap_or("error sin detalle").to_string(),
    };
    Some(message.trim().chars().take(MAX_ERROR_DETAIL_CHARS).collect())
}

fn failure(detail: &str) -> BackendError {
    BackendError::new(BackendErrorCode::ProviderUnavailable, format!("OpenCode Go devolvió un error: {detail}"), true)
}

/// A whole Chat Completions answer in the internal shape (`{"message": {...}}`).
pub fn parse_completion(payload: &Value) -> Result<Value, BackendError> {
    if let Some(detail) = error_message(payload) {
        return Err(failure(&detail));
    }
    let message = payload
        .pointer("/choices/0/message")
        .ok_or_else(|| BackendError::new(BackendErrorCode::ProviderUnavailable, "OpenCode Go respondió sin un mensaje.", true))?;
    let raw_calls = message.get("tool_calls").and_then(Value::as_array).into_iter().flatten().map(|call| {
        let name = call.pointer("/function/name").and_then(Value::as_str).unwrap_or_default();
        // Arguments sent as an object are whole; only text can be cut.
        (name, call.pointer("/function/arguments").and_then(Value::as_str).unwrap_or("{}"))
    });
    cut_call_error(payload.pointer("/choices/0/finish_reason").and_then(Value::as_str), raw_calls)?;
    let calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|call| {
            let name = call.pointer("/function/name").and_then(Value::as_str).filter(|name| !name.trim().is_empty())?;
            let arguments = match call.pointer("/function/arguments") {
                Some(Value::String(text)) => call_arguments(text),
                Some(Value::Null) | None => json!({}),
                Some(other) => other.clone(),
            };
            Some(json!({ "id": call.get("id").cloned().unwrap_or(Value::Null), "function": { "name": name, "arguments": arguments } }))
        })
        .collect::<Vec<_>>();
    Ok(json!({
        "message": {
            "role": "assistant",
            "content": content_text(message.get("content")),
            "thinking": reasoning_text(message).unwrap_or_default(),
            "tool_calls": calls,
        }
    }))
}

/// What a streamed answer has said so far.
#[derive(Default)]
pub struct StreamedCompletion {
    content: String,
    thinking: String,
    /// Calls by their `index`, filled as their pieces arrive.
    calls: Vec<StreamedCall>,
    /// Why the answer ended (`stop`, `tool_calls`, `length`…), once said.
    finish_reason: Option<String>,
}

#[derive(Default)]
struct StreamedCall {
    id: String,
    name: String,
    arguments: String,
    /// Characters of `arguments` the progress already told.
    told: usize,
}

impl StreamedCompletion {
    /// One line of the event stream: text goes out as deltas, the pieces of
    /// each call are joined for the end. A call's arguments (a whole page,
    /// for a tool that writes one) take minutes and are not text the person
    /// reads: the progress says which tool the model writes and how much.
    pub fn process_line(
        &mut self,
        line: &str,
        on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    ) -> Result<(), BackendError> {
        let Some(data) = line.trim().strip_prefix("data:").map(str::trim) else {
            return Ok(());
        };
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let payload: Value = serde_json::from_str(data)
            .map_err(|_| BackendError::new(BackendErrorCode::ProviderUnavailable, "OpenCode Go envió un fragmento ilegible.", true))?;
        if let Some(detail) = error_message(&payload) {
            return Err(failure(&detail));
        }
        if let Some(reason) = payload.pointer("/choices/0/finish_reason").and_then(Value::as_str) {
            self.finish_reason = Some(reason.to_string());
        }
        let Some(delta) = payload.pointer("/choices/0/delta") else {
            return Ok(());
        };
        if let Some(thinking) = reasoning_text(delta) {
            self.thinking.push_str(thinking);
            on_delta(AiChatStreamDelta::Thinking(thinking.to_string()))?;
        }
        let content = content_text(delta.get("content"));
        if !content.is_empty() {
            self.content.push_str(&content);
            on_delta(AiChatStreamDelta::Content(content))?;
        }
        for call in delta.get("tool_calls").and_then(Value::as_array).into_iter().flatten() {
            let index = call.get("index").and_then(Value::as_u64).map_or(self.calls.len(), |index| index as usize);
            if index > 64 {
                continue;
            }
            if self.calls.len() <= index {
                self.calls.resize_with(index + 1, Default::default);
            }
            let part = &mut self.calls[index];
            if let Some(value) = call.get("id").and_then(Value::as_str).filter(|value| !value.is_empty()) {
                part.id = value.to_string();
            }
            if let Some(value) = call.pointer("/function/name").and_then(Value::as_str).filter(|value| !value.trim().is_empty()) {
                if part.name.is_empty() {
                    part.name = value.trim().to_string();
                    on_delta(AiChatStreamDelta::Thinking(format!("\n\n**Escribiendo `{}`…**\n\n", part.name)))?;
                }
            }
            if let Some(value) = call.pointer("/function/arguments").and_then(Value::as_str) {
                part.arguments.push_str(value);
                let written = part.arguments.chars().count();
                if !part.name.is_empty() && written >= part.told + CALL_PROGRESS_STEP {
                    part.told = written - written % CALL_PROGRESS_STEP;
                    on_delta(AiChatStreamDelta::Thinking(format!("{} caracteres de `{}`\n\n", part.told, part.name)))?;
                }
            }
        }
        Ok(())
    }

    /// An answer that reached the token limit while it wrote a call: its
    /// arguments are cut and the call cannot run.
    pub fn check_not_cut(&self) -> Result<(), BackendError> {
        let calls = self.calls.iter().map(|call| (call.name.as_str(), call.arguments.as_str()));
        cut_call_error(self.finish_reason.as_deref(), calls)
    }

    /// The answer in the internal shape, as [`parse_completion`] gives it.
    pub fn into_payload(self) -> Value {
        let calls = self
            .calls
            .into_iter()
            .filter(|call| !call.name.trim().is_empty())
            .map(|call| json!({ "id": call.id, "function": { "name": call.name, "arguments": call_arguments(&call.arguments) } }))
            .collect::<Vec<_>>();
        json!({ "message": { "role": "assistant", "content": self.content, "thinking": self.thinking, "tool_calls": calls } })
    }
}

/// The error of an answer cut by the token limit (`finish_reason`
/// `length`) in the middle of a call, whose arguments are then not JSON.
/// Asking again writes the same and is cut again: the turn ends saying
/// how to ask instead of the agent retrying a call that cannot run.
fn cut_call_error<'a>(finish_reason: Option<&str>, calls: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<(), BackendError> {
    if finish_reason != Some("length") {
        return Ok(());
    }
    let cut = calls
        .into_iter()
        .find(|(name, arguments)| !name.trim().is_empty() && serde_json::from_str::<Value>(arguments).is_err());
    match cut {
        None => Ok(()),
        Some((name, _)) => Err(BackendError::invalid_input(format!(
            "La respuesta de la IA llegó a su largo máximo mientras escribía «{}» y se cortó, así que no se aplicó. Pedí el contenido por partes (por ejemplo, una sección por mensaje).",
            name.trim()
        ))),
    }
}

/// The error of an HTTP answer that was not a success, said for the person.
/// The detail comes from the provider's body, never the credential.
pub fn http_error(status: u16, body: &str) -> BackendError {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|payload| error_message(&payload))
        .unwrap_or_default();
    match status {
        401 => BackendError::new(
            BackendErrorCode::ProviderUnavailable,
            "OpenCode Go rechazó la API key. Revisala en Configuración → IA.",
            false,
        ),
        403 => BackendError::new(
            BackendErrorCode::ProviderUnavailable,
            "OpenCode Go rechazó el pedido: la cuenta de la API key necesita una suscripción a Go activa.",
            false,
        ),
        404 => BackendError::invalid_input("El modelo elegido no está en OpenCode Go. Elegí otro en Configuración → IA."),
        429 => BackendError::new(
            BackendErrorCode::ProviderUnavailable,
            "Se alcanzó el límite de uso de OpenCode Go. Esperá a que se renueve o activá el uso extra en la consola.",
            true,
        ),
        400 | 413 | 422 => BackendError::invalid_input(if detail.is_empty() {
            format!("OpenCode Go rechazó el pedido (HTTP {status}).")
        } else {
            format!("OpenCode Go rechazó el pedido: {detail}")
        }),
        _ => BackendError::new(
            BackendErrorCode::ProviderUnavailable,
            format!("OpenCode Go no está disponible (HTTP {status}). Probá de nuevo en un rato."),
            true,
        ),
    }
}

fn request_error(error: &reqwest::Error) -> BackendError {
    if error.is_timeout() {
        return BackendError::timeout();
    }
    BackendError::new(
        BackendErrorCode::ProviderUnavailable,
        "No se pudo conectar con OpenCode Go. Revisá la conexión a internet.",
        true,
    )
}

fn client(timeout_secs: u64) -> Result<reqwest::Client, BackendError> {
    build_client(crate::http_client::client_builder().timeout(Duration::from_secs(timeout_secs)))
}

/// Client of a streamed answer: no total limit of a whole answer, which a
/// long one passes while it still arrives, but one between its pieces.
fn stream_client() -> Result<reqwest::Client, BackendError> {
    build_client(crate::http_client::client_builder().read_timeout(STREAM_IDLE_TIMEOUT).timeout(STREAM_MAX_DURATION))
}

fn build_client(builder: reqwest::ClientBuilder) -> Result<reqwest::Client, BackendError> {
    builder
        .user_agent(concat!("notia/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo preparar el cliente HTTP de OpenCode Go.", true))
}

fn with_key(request: reqwest::RequestBuilder, api_key: &str) -> reqwest::RequestBuilder {
    match api_key.trim() {
        "" => request,
        key => request.bearer_auth(key),
    }
}

async fn read_json(response: reqwest::Response) -> Result<Value, BackendError> {
    let status = response.status();
    let body = response.text().await.map_err(|error| request_error(&error))?;
    if !status.is_success() {
        return Err(http_error(status.as_u16(), &body));
    }
    serde_json::from_str(&body)
        .map_err(|_| BackendError::new(BackendErrorCode::ProviderUnavailable, "OpenCode Go respondió algo ilegible.", true))
}

/// A model list read at a time, with the tag of the credential that read it.
type CachedCatalog = Option<(String, Instant, Vec<OpenCodeModel>)>;

/// Go's model list, kept a while per credential (a key lists only what its
/// workspace can use).
fn catalog_cache() -> &'static Mutex<CachedCatalog> {
    static CATALOG: OnceLock<Mutex<CachedCatalog>> = OnceLock::new();
    CATALOG.get_or_init(Default::default)
}

/// A short, non-reversible tag of the credential, to key the cache.
fn key_tag(api_key: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    api_key.trim().hash(&mut hasher);
    format!("{:x}", hasher.finish())
}

/// The chat models of Go; `fresh` asks the server again.
pub async fn catalog(api_key: &str, fresh: bool) -> Result<Vec<OpenCodeModel>, BackendError> {
    let tag = key_tag(api_key);
    if !fresh {
        if let Ok(guard) = catalog_cache().lock() {
            if let Some((cached, at, models)) = guard.as_ref() {
                if *cached == tag && at.elapsed() < CATALOG_TTL {
                    return Ok(models.clone());
                }
            }
        }
    }
    let response = with_key(client(CATALOG_TIMEOUT_SECS)?.get(format!("{OPENCODE_GO_URL}/v1/models")), api_key)
        .send()
        .await
        .map_err(|error| request_error(&error))?;
    let models = parse_catalog(&read_json(response).await?);
    if let Ok(mut guard) = catalog_cache().lock() {
        *guard = Some((tag, Instant::now(), models.clone()));
    }
    Ok(models)
}

/// The capabilities of `model`, when the list can be read.
pub async fn model_capabilities(api_key: &str, model: &str) -> Option<OpenCodeModel> {
    catalog(api_key, false).await.ok()?.into_iter().find(|known| known.id == model)
}

/// One limit of the Go plan and how much of it is left.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenCodeUsageMeter {
    /// `rolling` (the 5-hour window), `weekly` or `monthly`.
    pub id: String,
    pub label: String,
    pub used_percent: u8,
    pub remaining_percent: u8,
    /// Used up: Go refuses the calls until it resets.
    pub exhausted: bool,
    /// When it resets, in ISO 8601.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
}

/// The plan's limits, shortest first.
const USAGE_METERS: [(&str, &str); 3] = [("rolling", "Últimas 5 horas"), ("weekly", "Semana"), ("monthly", "Mes")];

/// The meters of a usage answer (`{"usage": {"rolling": {...}, ...}}`);
/// the ones missing are left out.
pub fn parse_usage(payload: &Value) -> Vec<OpenCodeUsageMeter> {
    USAGE_METERS
        .iter()
        .filter_map(|(id, label)| {
            let meter = payload.pointer(&format!("/usage/{id}"))?.as_object()?;
            let used = meter.get("percent").and_then(Value::as_f64).unwrap_or(0.0).clamp(0.0, 100.0).round() as u8;
            let exhausted = meter.get("status").and_then(Value::as_str) == Some("rate-limited") || used >= 100;
            Some(OpenCodeUsageMeter {
                id: id.to_string(),
                label: label.to_string(),
                used_percent: used,
                remaining_percent: if exhausted { 0 } else { 100 - used },
                exhausted,
                resets_at: meter.get("resetsAt").and_then(Value::as_str).map(str::to_string),
            })
        })
        .collect()
}

/// How much of each limit of the plan is used. It answers only to a valid
/// key of an account with Go (401 and 403 otherwise).
pub async fn usage(api_key: &str) -> Result<Vec<OpenCodeUsageMeter>, BackendError> {
    if api_key.trim().is_empty() {
        return Err(BackendError::invalid_input("Falta la API key de OpenCode Go."));
    }
    let response = with_key(client(USAGE_TIMEOUT_SECS)?.get(format!("{OPENCODE_GO_URL}/v1/usage")), api_key)
        .send()
        .await
        .map_err(|error| request_error(&error))?;
    Ok(parse_usage(&read_json(response).await?))
}

async fn wait_for_cancellation(cancellation: &AtomicBool) {
    while !cancellation.load(Ordering::Acquire) {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// One Chat Completions call of `body` (see [`request_body`]), whole or
/// streamed; the answer comes in the internal shape. `session` identifies the
/// conversation for Go.
pub async fn chat(
    api_key: &str,
    session: &str,
    body: &Value,
    timeout_secs: u64,
    cancellation: Arc<AtomicBool>,
    on_delta: &mut (dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError> + Send),
) -> Result<Value, BackendError> {
    if api_key.trim().is_empty() {
        return Err(BackendError::new(
            BackendErrorCode::ProviderUnavailable,
            "Configurá la API key de OpenCode Go en Configuración → IA.",
            false,
        ));
    }
    let stream = body.get("stream").and_then(Value::as_bool) == Some(true);
    let http = if stream { stream_client()? } else { client(timeout_secs)? };
    let request = with_key(http.post(format!("{OPENCODE_GO_URL}/openai/v1/chat/completions")), api_key)
        .header("x-opencode-session", session)
        .header(reqwest::header::ACCEPT, if stream { "text/event-stream" } else { "application/json" })
        .json(body);
    let sent = futures::future::select(Box::pin(request.send()), Box::pin(wait_for_cancellation(&cancellation))).await;
    let response = match sent {
        futures::future::Either::Left((response, _)) => response.map_err(|error| request_error(&error))?,
        futures::future::Either::Right(_) => return Err(BackendError::cancelled()),
    };
    if !stream {
        return parse_completion(&read_json(response).await?);
    }
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err(http_error(status.as_u16(), &body));
    }
    let mut chunks = response.bytes_stream();
    let mut buffer = Vec::<u8>::new();
    let mut round = StreamedCompletion::default();
    loop {
        let next = futures::future::select(Box::pin(chunks.next()), Box::pin(wait_for_cancellation(&cancellation))).await;
        let chunk = match next {
            futures::future::Either::Left((Some(chunk), _)) => chunk.map_err(|error| request_error(&error))?,
            futures::future::Either::Left((None, _)) => break,
            futures::future::Either::Right(_) => return Err(BackendError::cancelled()),
        };
        buffer.extend_from_slice(&chunk);
        while let Some(end) = buffer.iter().position(|byte| *byte == b'\n') {
            let line = buffer.drain(..=end).collect::<Vec<_>>();
            round.process_line(&String::from_utf8_lossy(&line), on_delta)?;
        }
    }
    if !buffer.is_empty() {
        round.process_line(&String::from_utf8_lossy(&buffer), on_delta)?;
    }
    round.check_not_cut()?;
    Ok(round.into_payload())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(efforts: &[&str], temperature: bool) -> OpenCodeModel {
        OpenCodeModel {
            id: "glm-5.3".into(),
            tools: true,
            vision: false,
            reasoning: true,
            efforts: efforts.iter().map(|effort| effort.to_string()).collect(),
            temperature,
            context: Some(1_000_000),
            output: Some(128_000),
        }
    }

    #[test]
    fn the_catalog_keeps_the_chat_models_and_what_they_can_do() {
        let payload = json!({ "object": "list", "data": [
            { "id": "kimi-k3", "type": "chat", "capabilities": { "tools": { "supported": true }, "reasoning": { "supported": true, "effort": ["max"] }, "temperature": false },
              "modalities": { "input": ["text", "image/jpeg"] }, "limit": { "context": 1048576, "output": 65536 } },
            { "id": "glm-5.3", "type": "chat", "capabilities": { "tools": { "supported": true }, "reasoning": { "supported": true, "effort": ["max", "low", "high"] }, "temperature": true },
              "modalities": { "input": ["text"] }, "limit": { "context": 1000000 } },
            { "id": "qwen3-embedding-8b", "type": "embedding" }
        ] });
        let models = parse_catalog(&payload);
        assert_eq!(models.iter().map(|model| model.id.as_str()).collect::<Vec<_>>(), ["glm-5.3", "kimi-k3"]);
        assert_eq!(models[0].efforts, ["low", "high", "max"]);
        assert!(models[0].temperature && !models[0].vision);
        assert!(models[1].vision && !models[1].temperature);
        assert_eq!(models[1].context, Some(1_048_576));
    }

    #[test]
    fn thinking_becomes_the_nearest_effort_the_model_takes() {
        let glm = model(&["low", "high", "max"], true);
        assert_eq!(reasoning_effort(&json!("medium"), Some(&glm)).as_deref(), Some("high"));
        assert_eq!(reasoning_effort(&json!("low"), Some(&glm)).as_deref(), Some("low"));
        assert_eq!(reasoning_effort(&json!(true), Some(&glm)).as_deref(), Some("high"));
        // Without thinking: the lowest it takes, «none» when it has it.
        assert_eq!(reasoning_effort(&json!(false), Some(&glm)).as_deref(), Some("low"));
        let hy = model(&["none", "high"], true);
        assert_eq!(reasoning_effort(&json!(false), Some(&hy)).as_deref(), Some("none"));
        assert_eq!(reasoning_effort(&json!("low"), Some(&hy)).as_deref(), Some("high"));
        let kimi = model(&["max"], false);
        assert_eq!(reasoning_effort(&json!("high"), Some(&kimi)).as_deref(), Some("max"));
        assert_eq!(reasoning_effort(&json!("high"), Some(&model(&[], true))), None);
        assert_eq!(reasoning_effort(&json!("high"), None), None);
    }

    #[test]
    fn internal_messages_become_chat_completions_messages() {
        let messages = json!([
            { "role": "system", "content": "Sos Notia." },
            { "role": "user", "content": "Mirá esta foto", "images": ["/9j/4AAQ"] },
            { "role": "assistant", "content": "", "tool_calls": [
                { "function": { "name": "read_document", "arguments": { "path": "a.md" } } },
                { "function": { "name": "list_tasks", "arguments": {} } }
            ] },
            { "role": "tool", "tool_name": "list_tasks", "content": "[]" },
            { "role": "tool", "tool_name": "read_document", "content": "hola", "images": ["iVBORw0"] },
            { "role": "assistant", "content": "Listo." },
            { "role": "tool", "tool_name": "huérfana", "content": "x" }
        ]);
        let out = chat_messages(&messages);
        assert_eq!(out[1]["content"][1]["image_url"]["url"], "data:image/jpeg;base64,/9j/4AAQ");
        assert_eq!(out[2]["content"], Value::Null);
        assert_eq!(out[2]["tool_calls"][0]["id"], "call_2_0");
        assert_eq!(out[2]["tool_calls"][0]["function"]["arguments"], "{\"path\":\"a.md\"}");
        // Each result answers the call of its tool.
        assert_eq!((out[3]["tool_call_id"].as_str(), out[3]["content"].as_str()), (Some("call_2_1"), Some("[]")));
        assert_eq!(out[4]["tool_call_id"], "call_2_0");
        // The images of a result follow the results, as the person's.
        assert_eq!(out[5]["role"], "user");
        assert_eq!(out[5]["content"][1]["image_url"]["url"], "data:image/png;base64,iVBORw0");
        assert_eq!(out[6]["content"], "Listo.");
        assert_eq!((out[7]["role"].as_str(), out[7]["content"].as_str()), (Some("user"), Some("Resultado de huérfana:\nx")));
    }

    #[test]
    fn the_body_sends_only_what_the_model_takes() {
        let messages = json!([{ "role": "user", "content": "hola" }]);
        let options = json!({ "num_ctx": 16384, "temperature": 0.1 });
        let body = request_body("glm-5.3", &messages, &json!([]), &json!("medium"), &options, Some(&model(&["low", "high"], true)), true);
        assert_eq!((body["reasoning_effort"].as_str(), body["temperature"].as_f64()), (Some("high"), Some(0.1)));
        assert_eq!(body["max_tokens"], 128_000);
        assert!(body.get("tools").is_none() && body.get("num_ctx").is_none() && body.get("options").is_none());
        let kimi = request_body("kimi-k3", &messages, &json!([{ "type": "function" }]), &json!(false), &options, Some(&model(&["max"], false)), false);
        assert!(kimi.get("temperature").is_none());
        assert_eq!(kimi["tools"][0]["type"], "function");
        let unknown = request_body("x", &messages, &Value::Null, &json!("high"), &options, None, false);
        assert!(unknown.get("reasoning_effort").is_none() && unknown.get("temperature").is_none() && unknown.get("max_tokens").is_none());
    }

    #[test]
    fn a_whole_answer_comes_back_in_the_internal_shape() {
        let payload = json!({ "choices": [{ "message": {
            "content": "Voy.", "reasoning_content": "pienso",
            "tool_calls": [{ "id": "c1", "type": "function", "function": { "name": "list_tasks", "arguments": "{\"board\":\"x\"}" } },
                           { "id": "c2", "type": "function", "function": { "name": "bad", "arguments": "{roto" } }]
        } }] });
        let message = &parse_completion(&payload).unwrap()["message"];
        assert_eq!((message["content"].as_str(), message["thinking"].as_str()), (Some("Voy."), Some("pienso")));
        assert_eq!(message["tool_calls"][0]["function"]["arguments"]["board"], "x");
        assert_eq!(message["tool_calls"][0]["id"], "c1");
        assert_eq!(message["tool_calls"][1]["function"]["arguments"], "{roto");
        let error = parse_completion(&json!({ "error": { "message": "model overloaded" } })).unwrap_err();
        assert!(error.message.contains("model overloaded"));
    }

    #[test]
    fn a_streamed_answer_joins_its_pieces() {
        let mut round = StreamedCompletion::default();
        let mut deltas = Vec::new();
        let mut on_delta = |delta: AiChatStreamDelta| {
            deltas.push(match delta {
                AiChatStreamDelta::Thinking(text) => format!("t:{text}"),
                AiChatStreamDelta::Content(text) => format!("c:{text}"),
            });
            Ok(())
        };
        for line in [
            ": keep-alive",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"Mir\"}}]}",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Ho\"}}]}",
            "data: {\"choices\":[{\"delta\":{\"content\":\"la\",\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"list_tasks\",\"arguments\":\"{\\\"bo\"}}]}}]}",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"ard\\\":1}\"}}]}}]}",
            "",
            "data: [DONE]",
        ] {
            round.process_line(line, &mut on_delta).unwrap();
        }
        assert_eq!(deltas, ["t:Mir", "c:Ho", "c:la", "t:\n\n**Escribiendo `list_tasks`…**\n\n"]);
        round.check_not_cut().unwrap();
        let message = &round.into_payload()["message"];
        assert_eq!(message["content"], "Hola");
        assert_eq!(message["tool_calls"][0]["function"]["arguments"]["board"], 1);
        assert_eq!(message["tool_calls"][0]["id"], "c1");

        let mut failed = StreamedCompletion::default();
        let error = failed.process_line("data: {\"error\":{\"message\":\"rate limited\"}}", &mut |_| Ok(())).unwrap_err();
        assert!(error.message.contains("rate limited"));
    }

    #[test]
    fn a_long_call_tells_its_progress_while_the_model_writes_it() {
        let mut round = StreamedCompletion::default();
        let mut thinking = Vec::new();
        let mut on_delta = |delta: AiChatStreamDelta| {
            if let AiChatStreamDelta::Thinking(text) = delta {
                thinking.push(text);
            }
            Ok(())
        };
        let piece = "x".repeat(900);
        round
            .process_line("data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"wiki_write_page\",\"arguments\":\"\"}}]}}]}", &mut on_delta)
            .unwrap();
        for _ in 0..5 {
            let line = json!({ "choices": [{ "delta": { "tool_calls": [{ "index": 0, "function": { "arguments": piece } }] } }] });
            round.process_line(&format!("data: {line}"), &mut on_delta).unwrap();
        }
        assert_eq!(
            thinking,
            ["\n\n**Escribiendo `wiki_write_page`…**\n\n", "2000 caracteres de `wiki_write_page`\n\n", "4000 caracteres de `wiki_write_page`\n\n"]
        );
        // The progress is not the model's reasoning.
        assert_eq!(round.into_payload()["message"]["thinking"], "");
    }

    #[test]
    fn a_call_cut_by_the_token_limit_ends_the_turn_saying_so() {
        let mut round = StreamedCompletion::default();
        for line in [
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"wiki_write_page\",\"arguments\":\"{\\\"content\\\":\\\"# Teor\"}}]}}]}",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"length\"}]}",
        ] {
            round.process_line(line, &mut |_| Ok(())).unwrap();
        }
        let error = round.check_not_cut().unwrap_err();
        assert!(!error.retryable && error.message.contains("«wiki_write_page»"));

        // A whole call that ends at the limit runs; so does a cut text answer.
        assert!(cut_call_error(Some("length"), [("wiki_read_page", "{\"path\":\"a.md\"}")]).is_ok());
        assert!(cut_call_error(Some("length"), Vec::<(&str, &str)>::new()).is_ok());
        assert!(cut_call_error(Some("tool_calls"), [("wiki_write_page", "{\"content\":")]).is_ok());

        let whole = json!({ "choices": [{ "finish_reason": "length", "message": { "content": "", "tool_calls": [
            { "id": "c1", "function": { "name": "wiki_write_page", "arguments": "{\"content\": \"# Te" } }
        ] } }] });
        assert!(parse_completion(&whole).unwrap_err().message.contains("se cortó"));
    }

    #[test]
    fn usage_says_how_much_is_left_of_each_limit() {
        let payload = json!({ "usage": {
            "rolling": { "status": "ok", "percent": 30, "resetsAt": "2026-11-21T15:00:00.000Z" },
            "weekly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-11-23T00:00:00.000Z" },
            "monthly": { "status": "ok", "percent": 50.4 }
        } });
        let meters = parse_usage(&payload);
        assert_eq!(meters.iter().map(|meter| meter.id.as_str()).collect::<Vec<_>>(), ["rolling", "weekly", "monthly"]);
        assert_eq!((meters[0].used_percent, meters[0].remaining_percent, meters[0].exhausted), (30, 70, false));
        assert_eq!(meters[0].resets_at.as_deref(), Some("2026-11-21T15:00:00.000Z"));
        assert_eq!((meters[1].remaining_percent, meters[1].exhausted), (0, true));
        assert_eq!((meters[2].used_percent, meters[2].resets_at.as_deref()), (50, None));
        // Limited before reaching 100: nothing is left.
        let limited = parse_usage(&json!({ "usage": { "rolling": { "status": "rate-limited", "percent": 97 } } }));
        assert_eq!((limited[0].remaining_percent, limited[0].exhausted), (0, true));
        assert!(parse_usage(&json!({})).is_empty());
    }

    #[test]
    fn http_errors_say_what_to_do_without_the_credential() {
        assert!(http_error(401, "").message.contains("API key"));
        assert!(http_error(403, "{\"type\":\"error\",\"error\":{\"type\":\"EntitlementError\",\"message\":\"OpenCode Go subscription required.\"}}").message.contains("suscripción"));
        assert!(http_error(429, "").retryable);
        assert_eq!(http_error(404, "").code, BackendErrorCode::InvalidInput);
        assert!(http_error(400, "{\"error\":{\"message\":\"bad tools\"}}").message.contains("bad tools"));
        assert!(http_error(503, "").retryable);
    }
}
