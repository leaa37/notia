//! AI provider preferences and model capabilities.
//!
//! Notia's AI runs on Ollama (local or Cloud, the default) or on OpenCode
//! Go; the library keeps the credential and the models of both and
//! `provider` says which one answers. The settings screen sends what the
//! person typed; this module normalizes it (provider, endpoint, models,
//! thinking), describes what each Ollama model can do from the provider's
//! capabilities (with name-based hints where the provider does not report
//! them; OpenCode Go's come from its model list) and holds the prompts of
//! the one-shot AI tasks.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::BackendError;

pub const DEFAULT_OLLAMA_URL: &str = "https://ollama.com";

/// OpenCode Go's inference API: chat at `/openai/v1/chat/completions`,
/// models at `/v1/models`, the plan's usage at `/v1/usage`.
pub const OPENCODE_GO_URL: &str = "https://opencode.ai/inference/go";

/// Endpoints of older versions that meant "use the default provider".
const LEGACY_DEFAULT_URLS: [&str; 5] = [
    "http://127.0.0.1:8000",
    "http://127.0.0.1:9991",
    "http://127.0.0.1:9991/api",
    "http://localhost:9991",
    "http://localhost:9991/api",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingLevel {
    Low,
    #[default]
    Medium,
    High,
}

impl ThinkingLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

fn default_true() -> bool {
    true
}

/// Who answers the AI's calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AiProvider {
    /// Ollama, on this network or Cloud.
    #[default]
    Ollama,
    /// OpenCode Go (opencode.ai).
    OpenCode,
}

impl AiProvider {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ollama => "ollama",
            Self::OpenCode => "opencode",
        }
    }

    /// The provider's name, for the messages the person reads.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama",
            Self::OpenCode => "OpenCode Go",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "ollama" => Some(Self::Ollama),
            "opencode" => Some(Self::OpenCode),
            _ => None,
        }
    }
}

/// Provider preferences as the settings screen edits them. The names are
/// the library configuration's: `apiKey`, `selectedModel` and `imageModel`
/// are Ollama's, the `opencode…` ones OpenCode Go's.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiSettingsInput {
    /// Who answers; without one, see [`AiSettingsInput::provider`].
    #[serde(default, deserialize_with = "lenient_provider", skip_serializing_if = "Option::is_none")]
    pub provider: Option<AiProvider>,
    #[serde(default)]
    pub ollama_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub selected_model: String,
    /// Model that reads the images; empty means the selected one.
    #[serde(default)]
    pub image_model: String,
    #[serde(default)]
    pub opencode_api_key: String,
    #[serde(default)]
    pub opencode_model: String,
    /// Model of OpenCode Go's calls that carry images; empty uses
    /// `opencode_model`.
    #[serde(default)]
    pub opencode_image_model: String,
    /// Model of OpenCode Go's routing call, the first one of each turn;
    /// empty uses `opencode_model`.
    #[serde(default)]
    pub opencode_routing_model: String,
    #[serde(default = "default_true")]
    pub thinking_enabled: bool,
    #[serde(default, deserialize_with = "lenient_thinking_level")]
    pub thinking_level: ThinkingLevel,
}

fn lenient_thinking_level<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<ThinkingLevel, D::Error> {
    Ok(thinking_level(Some(&Value::deserialize(deserializer)?)))
}

fn lenient_provider<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<AiProvider>, D::Error> {
    Ok(Value::deserialize(deserializer)?.as_str().and_then(AiProvider::parse))
}

/// A stored thinking level; anything unknown is medium.
fn thinking_level(value: Option<&Value>) -> ThinkingLevel {
    match value.and_then(Value::as_str) {
        Some("low") => ThinkingLevel::Low,
        Some("high") => ThinkingLevel::High,
        _ => ThinkingLevel::Medium,
    }
}

/// Normalized preferences of the provider that answers: its credential and
/// its models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiSettings {
    pub provider: AiProvider,
    /// Whether someone chose `provider`; otherwise it is only the default.
    pub provider_chosen: bool,
    /// Endpoint of Ollama; OpenCode Go's is [`OPENCODE_GO_URL`].
    pub ollama_url: String,
    pub api_key: String,
    pub selected_model: String,
    pub image_model: String,
    /// Model of the routing call (OpenCode Go); empty uses `selected_model`.
    pub routing_model: String,
    pub thinking_enabled: bool,
    pub thinking_level: ThinkingLevel,
}

impl AiSettings {
    /// The model that reads the images when it is not the selected one.
    pub fn separate_image_model(&self) -> Option<&str> {
        separate_image_model(&self.selected_model, &self.image_model)
    }

    /// What the window left empty, taken from the `ia` section of the
    /// library configuration: the window may not have read it yet (a copy
    /// that just synced) and Rust owns the configuration. A window without
    /// provider, key or model takes the library's preferences whole. One
    /// that chose its provider takes only what the library has for that
    /// one: the library may still have the other stored. For OpenCode Go,
    /// which needs both, a missing key is the library's, and so are the
    /// models (general, images and routing), which were chosen together.
    pub fn completed_from_library(&self, ia: &Value) -> AiSettings {
        let library = AiSettingsInput::from_library(ia);
        let empty = self.api_key.is_empty() && self.selected_model.is_empty();
        if empty && !self.provider_chosen {
            return AiSettings { thinking_enabled: self.thinking_enabled, thinking_level: self.thinking_level, ..library.normalize() };
        }
        let mut settings = self.clone();
        if self.provider == AiProvider::OpenCode || empty {
            let library = library.normalize_for(self.provider);
            if settings.ollama_url == DEFAULT_OLLAMA_URL {
                settings.ollama_url = library.ollama_url;
            }
            if settings.api_key.is_empty() {
                settings.api_key = library.api_key;
            }
            if settings.selected_model.is_empty() {
                settings.selected_model = library.selected_model;
                settings.image_model = library.image_model;
                settings.routing_model = library.routing_model;
            }
        }
        settings
    }

    /// Whether the window sent everything a call needs. A local Ollama
    /// takes no key.
    pub fn is_complete(&self) -> bool {
        !self.selected_model.is_empty() && (self.provider == AiProvider::Ollama || !self.api_key.is_empty())
    }
}

/// Model of one call to OpenCode Go: `image` when the call carries images
/// and one is set, `general` otherwise. (With Ollama the image model
/// describes the images to the general one: see [`separate_image_model`].)
pub fn model_for_call<'a>(general: &'a str, image: &'a str, has_images: bool) -> &'a str {
    if has_images && !image.trim().is_empty() {
        image.trim()
    } else {
        general
    }
}

/// Model of the routing call, the first one of each turn: the routing model
/// when one is set, the general one otherwise. A routing call with images
/// goes to the image model instead (see [`model_for_call`]).
pub fn routing_model<'a>(general: &'a str, routing: &'a str) -> &'a str {
    if routing.trim().is_empty() {
        general
    } else {
        routing.trim()
    }
}

/// Temperature of a classification call (the routing call): low, so the
/// same message gets the same route.
pub const CLASSIFYING_TEMPERATURE: f64 = 0.1;

/// `image_model` when it is set and differs from `selected_model`: images
/// then go to it and the selected model gets what it read from them.
pub fn separate_image_model<'a>(selected_model: &str, image_model: &'a str) -> Option<&'a str> {
    let image_model = image_model.trim();
    (!image_model.is_empty() && image_model != selected_model.trim()).then_some(image_model)
}

/// Instructions of the image model: what it reads from an image reaches a
/// model that cannot see it, so it describes everything and solves nothing.
pub const IMAGE_READER_PROMPT: &str = "Sos el lector de imágenes de un asistente. Otro modelo, que no puede ver la imagen, va a resolver el pedido de la persona solo con lo que escribas. Describí la imagen de forma completa y fiel:
- Transcribí textualmente todo el texto y los números que se lean (tickets, facturas, resúmenes, recibos, documentos, pantallas, carteles), respetando el orden, las líneas, las columnas y los totales. Si algo no se lee bien, decilo en lugar de adivinarlo.
- Si es comida: qué plato es, los ingredientes que se ven, el tamaño aproximado de la porción y cómo parece estar cocinado.
- Si es otra cosa: qué muestra (personas, objetos, lugar, gráfico, captura de pantalla, apuntes) y los detalles que alguien necesitaría para actuar sobre ella.
No respondas ni resuelvas ningún pedido: solo describí. Escribí en español.";

impl AiSettingsInput {
    /// The `ia` section of a library configuration, as preferences: field
    /// by field, so one value of the wrong type loses only that field.
    /// Older files used `baseUrl` and `model` for Ollama.
    pub fn from_library(ia: &Value) -> Self {
        let text = |keys: &[&str]| {
            keys.iter().find_map(|key| ia.get(*key).and_then(Value::as_str)).unwrap_or_default().to_string()
        };
        Self {
            provider: ia.get("provider").and_then(Value::as_str).and_then(AiProvider::parse),
            ollama_url: text(&["ollamaUrl", "baseUrl"]),
            api_key: text(&["apiKey"]),
            selected_model: text(&["selectedModel", "model"]),
            image_model: text(&["imageModel"]),
            opencode_api_key: text(&["opencodeApiKey"]),
            opencode_model: text(&["opencodeModel"]),
            opencode_image_model: text(&["opencodeImageModel"]),
            opencode_routing_model: text(&["opencodeRoutingModel"]),
            thinking_enabled: ia.get("thinkingEnabled").and_then(Value::as_bool) != Some(false),
            thinking_level: thinking_level(ia.get("thinkingLevel")),
        }
    }

    /// Who answers: the chosen provider or, without a choice, Ollama,
    /// unless the library only has OpenCode Go set up (a library of the
    /// versions that had no other provider).
    pub fn provider(&self) -> AiProvider {
        let has = |value: &str| !value.trim().is_empty();
        self.provider.unwrap_or(if has(&self.opencode_api_key) && !has(&self.api_key) && !has(&self.selected_model) {
            AiProvider::OpenCode
        } else {
            AiProvider::Ollama
        })
    }

    /// The preferences of the provider that answers.
    pub fn normalize(&self) -> AiSettings {
        AiSettings { provider_chosen: self.provider.is_some(), ..self.normalize_for(self.provider()) }
    }

    /// The preferences of `provider`, chosen or not.
    pub fn normalize_for(&self, provider: AiProvider) -> AiSettings {
        let trimmed = |value: &str| value.trim().to_string();
        let (api_key, selected_model, image_model, routing_model) = match provider {
            AiProvider::Ollama => (&self.api_key, &self.selected_model, &self.image_model, ""),
            AiProvider::OpenCode => {
                (&self.opencode_api_key, &self.opencode_model, &self.opencode_image_model, self.opencode_routing_model.as_str())
            }
        };
        AiSettings {
            provider,
            provider_chosen: true,
            ollama_url: normalize_ollama_url(&self.ollama_url),
            api_key: trimmed(api_key),
            selected_model: trimmed(selected_model),
            image_model: trimmed(image_model),
            routing_model: trimmed(routing_model),
            thinking_enabled: self.thinking_enabled,
            thinking_level: self.thinking_level,
        }
    }
}

/// `scheme://host[:port]` of an http(s) endpoint without credentials, or the
/// default provider for anything else.
pub fn normalize_ollama_url(value: &str) -> String {
    let raw = value.trim();
    if raw.is_empty() || LEGACY_DEFAULT_URLS.contains(&raw) {
        return DEFAULT_OLLAMA_URL.to_string();
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return DEFAULT_OLLAMA_URL.to_string();
    };
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return DEFAULT_OLLAMA_URL.to_string();
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') || authority.chars().any(char::is_whitespace) {
        return DEFAULT_OLLAMA_URL.to_string();
    }
    let normalized = format!("{scheme}://{}", authority.to_ascii_lowercase());
    if LEGACY_DEFAULT_URLS.contains(&normalized.as_str()) {
        DEFAULT_OLLAMA_URL.to_string()
    } else {
        normalized
    }
}

fn contains_any(model: &str, tokens: &[&str]) -> bool {
    let model = model.trim().to_lowercase();
    !model.is_empty() && tokens.iter().any(|token| model.contains(token))
}

fn likely_vision(model: &str) -> bool {
    contains_any(
        model,
        &["vision", "vl", "llava", "bakllava", "moondream", "minicpm-v", "gemma3", "gemma4", "gemini", "glm-ocr", "qwen3.5"],
    )
}

fn likely_thinking(model: &str) -> bool {
    contains_any(model, &["deepseek-r1", "gpt-oss", "qwen3", "qwq", "reasoning"])
}

fn likely_tools(model: &str) -> bool {
    contains_any(
        model,
        &["qwen3.5", "qwen3.6", "gemma4", "granite4", "devstral", "hermes3", "llama3-groq-tool-use", "lfm2", "nemotron3"],
    )
}

/// Models that take a thinking level instead of on/off.
pub fn supports_thinking_levels(model: &str) -> bool {
    contains_any(model, &["gpt-oss"])
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AiModelOptionDto {
    pub name: String,
    pub supports_thinking: bool,
    pub supports_thinking_levels: bool,
    pub supports_vision: bool,
    pub supports_tools: bool,
}

/// Model option from the capabilities Ollama reports, completed by the
/// model's name: it may omit some. `None` when they could not be read.
pub fn model_option(name: &str, capabilities: Option<&[String]>) -> AiModelOptionDto {
    let has = |capability: &str| capabilities.is_some_and(|list| list.iter().any(|item| item == capability));
    AiModelOptionDto {
        name: name.to_string(),
        supports_thinking: has("thinking") || likely_thinking(name),
        supports_thinking_levels: supports_thinking_levels(name),
        supports_vision: has("vision") || likely_vision(name),
        supports_tools: has("tools") || likely_tools(name),
    }
}

/// Value of the `think` field for a model. OpenCode Go takes the level
/// always: it picks the nearest effort each model has.
pub fn think_value(settings: &AiSettings, model: &str) -> Value {
    if !settings.thinking_enabled {
        Value::Bool(false)
    } else if settings.provider == AiProvider::OpenCode || supports_thinking_levels(model) {
        Value::String(settings.thinking_level.as_str().to_string())
    } else {
        Value::Bool(true)
    }
}

/// `think` of a turn the router judged light (a greeting, a simple
/// question): a lower level where the model has levels, otherwise the
/// configured value. Never `false` when thinking is on: a model asked not to
/// think may write its reasoning in the answer (glm-5.3-flash does), and the
/// person reads the assistant talking to itself before it answers.
pub fn light_think(configured: &Value) -> Value {
    match configured {
        Value::String(_) => Value::String(ThinkingLevel::Low.as_str().to_string()),
        other => other.clone(),
    }
}

/// Model a one-shot task uses: the selected one, or the first available.
pub fn resolve_model(settings: &AiSettings, available: &[String]) -> Result<String, BackendError> {
    if !settings.selected_model.is_empty() {
        return Ok(settings.selected_model.clone());
    }
    available
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .min()
        .map(str::to_string)
        .ok_or_else(|| BackendError::invalid_input(format!("No hay modelos disponibles en {}.", settings.provider.label())))
}

/// Context tokens reserved for the task's answer, over the prompt. The
/// answer itself is not capped: a model that writes its reasoning before
/// the answer needs more, and the task's timeout stops a runaway one.
pub const TASK_OUTPUT_TOKENS: usize = 4_096;
/// Context sizes a task asks for, smallest first. Few sizes, so a local
/// model is not reloaded on every request for a slightly different one.
/// A request larger than every step asks for what it needs: the only
/// ceiling is the model's own context.
const TASK_CONTEXT_TOKENS: [usize; 4] = [16_384, 32_768, 65_536, 131_072];
/// Characters per token, on the safe side for Spanish text.
const CHARS_PER_TOKEN: usize = 3;
/// Tokens an attached image takes.
const IMAGE_TOKENS: usize = 1_536;

/// Ollama `options` of a one-shot task. Without `num_ctx` a local model
/// reads only its default context (2048 tokens) and drops the start of a
/// longer prompt, with its instructions: it answers something else, or
/// writes until the request times out. `max_context` is the model's own
/// context limit, when Ollama reports it: the request never asks beyond
/// it, and nothing else caps the size. Cloud models ignore both values.
pub fn task_options(prompt_chars: usize, images: usize, max_context: Option<usize>) -> Value {
    round_options(prompt_chars, images, max_context, None)
}

/// Tokens a prompt of `prompt_chars` characters and `images` images takes,
/// without the answer.
pub fn prompt_tokens(prompt_chars: usize, images: usize) -> usize {
    prompt_chars.div_ceil(CHARS_PER_TOKEN) + images * IMAGE_TOKENS
}

/// Ollama `options` of an agent round or a check beside it, like
/// [`task_options`]: the system prompt, the conversation and the tools of a
/// chat turn are tens of thousands of tokens, and without `num_ctx` a local
/// model keeps only the end of them and answers something else. `floor` is
/// the context the model last ran with: a request never asks for less, so a
/// local model is not reloaded between the router, the rounds and the
/// checks of a turn.
pub fn round_options(prompt_chars: usize, images: usize, max_context: Option<usize>, floor: Option<usize>) -> Value {
    let needed = prompt_tokens(prompt_chars, images) + TASK_OUTPUT_TOKENS;
    let num_ctx = TASK_CONTEXT_TOKENS.into_iter().find(|size| *size >= needed).unwrap_or(needed);
    let num_ctx = floor.map_or(num_ctx, |floor| num_ctx.max(floor));
    let num_ctx = max_context.map_or(num_ctx, |max| num_ctx.min(max));
    serde_json::json!({ "num_ctx": num_ctx })
}

/// The error of a prompt the model cannot read whole: Ollama would drop its
/// start, with the instructions and the tools, and the answer would make no
/// sense. `None` when it fits or the model's context is unknown.
pub fn context_overflow(prompt_chars: usize, images: usize, max_context: Option<usize>, model: &str) -> Option<String> {
    let needed = prompt_tokens(prompt_chars, images);
    let max = max_context.filter(|max| needed > *max)?;
    Some(format!(
        "Este pedido necesita unos {} tokens de contexto y el modelo «{model}» lee como máximo {}: la IA no vería el principio de las instrucciones y respondería cualquier cosa. Elegí en Configuración → IA un modelo con más contexto, o empezá un chat nuevo si la conversación ya es larga.",
        thousands(needed),
        thousands(max)
    ))
}

fn thousands(value: usize) -> String {
    let digits = value.to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push('.');
        }
        grouped.push(digit);
    }
    grouped
}

pub const INKMATH_SYSTEM_PROMPT: &str = "Sos un transcriptor preciso de formulas matematicas manuscritas a LaTeX.";
pub const INKMATH_USER_PROMPT: &str = "Transcribi exclusivamente la formula matematica manuscrita de la imagen a LaTeX. Responde solo con el codigo LaTeX, sin delimitadores, bloques Markdown ni explicaciones. Conserva fracciones, indices, exponentes, raices, integrales, sumatorias y saltos de linea visibles. No inventes simbolos que no aparezcan en la imagen.";

/// LaTeX of an InkMath answer without code fences or `$$` delimiters.
pub fn clean_latex_answer(answer: &str) -> Option<String> {
    let mut latex = answer.trim();
    for prefix in ["```latex", "```tex", "```"] {
        if let Some(rest) = latex.strip_prefix(prefix) {
            latex = rest.trim_start();
            break;
        }
    }
    latex = latex.strip_suffix("```").unwrap_or(latex).trim_end();
    if let Some(inner) = latex.strip_prefix("$$").and_then(|rest| rest.strip_suffix("$$")) {
        latex = inner;
    }
    let latex = latex.trim();
    (!latex.is_empty()).then(|| latex.to_string())
}

pub const TRANSCRIPT_SYSTEM_PROMPT: &str = "Sos el asistente de Notia. Responde con claridad, prioriza el contexto provisto y usa markdown solo cuando aporte valor.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_asks_for_a_context_that_holds_its_prompt_and_answer() {
        let options = |chars: usize, images: usize, max: Option<usize>| task_options(chars, images, max)["num_ctx"].as_u64().unwrap();
        // A meeting's notes request: transcript, library and earlier notes.
        assert_eq!(options(34_000, 0, None), 16_384);
        assert_eq!(options(40_000, 0, Some(262_144)), 32_768);
        assert_eq!(options(1_000, 2, None), 16_384);
        // Larger than every step: what it needs, up to the model's context.
        assert_eq!(options(1_000_000, 0, None), 337_430);
        assert_eq!(options(1_000_000, 0, Some(262_144)), 262_144);
        // A model smaller than the step the request would take.
        assert_eq!(options(40_000, 0, Some(8_192)), 8_192);
        // The answer is never capped: a model may reason before it answers.
        assert!(task_options(10, 0, None).get("num_predict").is_none());
    }

    /// A light turn thinks less, never «not at all» behind the person's back.
    #[test]
    fn a_light_turn_lowers_the_level_but_does_not_turn_thinking_off() {
        assert_eq!(light_think(&Value::String("high".into())), Value::String("low".into()));
        assert_eq!(light_think(&Value::Bool(true)), Value::Bool(true));
        // Thinking turned off in the settings stays off.
        assert_eq!(light_think(&Value::Bool(false)), Value::Bool(false));
    }

    /// A chat round asks for a context that holds its prompt and tools, never
    /// less than the model last ran with (no reload between the checks and
    /// the rounds of a turn) and never more than the model reads.
    #[test]
    fn a_chat_round_asks_for_its_whole_prompt() {
        let num_ctx = |chars: usize, max: Option<usize>, floor: Option<usize>| round_options(chars, 0, max, floor)["num_ctx"].as_u64().unwrap();
        // The general chat with every module's tools: ~107.000 characters.
        assert_eq!(num_ctx(107_000, None, None), 65_536);
        assert_eq!(num_ctx(4_000, None, None), 16_384);
        assert_eq!(num_ctx(4_000, None, Some(65_536)), 65_536);
        assert_eq!(num_ctx(107_000, Some(40_960), Some(65_536)), 40_960);
        assert_eq!(context_overflow(107_000, 0, Some(131_072), "qwen3"), None);
        assert_eq!(context_overflow(107_000, 0, None, "qwen3"), None);
        let error = context_overflow(107_000, 0, Some(8_192), "llama3.2:3b").expect("too long");
        assert!(error.contains("unos 35.667 tokens") && error.contains("«llama3.2:3b» lee como máximo 8.192"), "{error}");
    }

    #[test]
    fn endpoints_are_reduced_to_scheme_and_host() {
        assert_eq!(normalize_ollama_url(""), DEFAULT_OLLAMA_URL);
        assert_eq!(normalize_ollama_url("http://localhost:9991/api"), DEFAULT_OLLAMA_URL);
        assert_eq!(normalize_ollama_url("ftp://host"), DEFAULT_OLLAMA_URL);
        assert_eq!(normalize_ollama_url("http://user:pw@host:11434"), DEFAULT_OLLAMA_URL);
        assert_eq!(normalize_ollama_url(" HTTP://Host:11434/api/tags?x=1 "), "http://host:11434");
        assert_eq!(normalize_ollama_url("https://ollama.com/"), "https://ollama.com");
    }

    #[test]
    fn capabilities_are_completed_by_the_name_of_the_model() {
        let reported = vec!["tools".to_string()];
        let partial = model_option("qwen3.5:9b", Some(&reported));
        assert!(partial.supports_tools && partial.supports_vision && partial.supports_thinking);
        let plain = model_option("modelo-propio", Some(&reported));
        assert!(plain.supports_tools && !plain.supports_vision && !plain.supports_thinking);
        let unknown = model_option("gpt-oss:20b", None);
        assert!(unknown.supports_thinking_levels);
    }

    #[test]
    fn think_follows_the_preference_and_the_model() {
        let mut settings = AiSettingsInput::default().normalize();
        settings.thinking_enabled = true;
        settings.thinking_level = ThinkingLevel::High;
        assert_eq!(think_value(&settings, "gpt-oss:20b"), Value::String("high".into()));
        assert_eq!(think_value(&settings, "qwen3:8b"), Value::Bool(true));
        settings.thinking_enabled = false;
        assert_eq!(think_value(&settings, "gpt-oss:20b"), Value::Bool(false));
    }

    #[test]
    fn latex_answers_lose_fences_and_delimiters() {
        assert_eq!(clean_latex_answer("```latex\n\\frac{a}{b}\n```").as_deref(), Some("\\frac{a}{b}"));
        assert_eq!(clean_latex_answer("$$x^2$$").as_deref(), Some("x^2"));
        assert_eq!(clean_latex_answer("  "), None);
    }

    #[test]
    fn the_image_model_counts_only_when_it_is_another_one() {
        let mut settings = AiSettingsInput { selected_model: " qwen3 ".into(), image_model: " gemma3 ".into(), ..Default::default() }.normalize();
        assert_eq!(settings.image_model, "gemma3");
        assert_eq!(settings.separate_image_model(), Some("gemma3"));
        settings.image_model = "qwen3".into();
        assert_eq!(settings.separate_image_model(), None);
        settings.image_model.clear();
        assert_eq!(settings.separate_image_model(), None);
        let input: AiSettingsInput = serde_json::from_value(serde_json::json!({ "selectedModel": "a" })).expect("older settings");
        assert_eq!(input.image_model, "");
    }

    #[test]
    fn a_selected_model_wins_over_the_available_list() {
        let mut settings = AiSettingsInput::default().normalize();
        assert_eq!(resolve_model(&settings, &["b".into(), "a".into()]).unwrap(), "a");
        settings.selected_model = "c".into();
        assert_eq!(resolve_model(&settings, &[]).unwrap(), "c");
        settings.selected_model.clear();
        assert!(resolve_model(&settings, &[]).is_err());
    }

    #[test]
    fn calls_with_images_and_the_routing_call_use_their_own_models() {
        assert_eq!(model_for_call("qwen3", "gemma4", true), "gemma4");
        assert_eq!(model_for_call("qwen3", "gemma4", false), "qwen3");
        assert_eq!(model_for_call("qwen3", " ", true), "qwen3");
        assert_eq!(routing_model("qwen3", "qwen3:4b"), "qwen3:4b");
        assert_eq!(routing_model("qwen3", ""), "qwen3");
    }

    /// The library keeps both providers and only the chosen one answers;
    /// one that never chose stays on Ollama.
    #[test]
    fn the_chosen_provider_brings_its_own_credential_and_models() {
        let ia = serde_json::json!({
            "apiKey": "ollama-key", "selectedModel": "gpt-oss:120b", "imageModel": "gemma4",
            "opencodeApiKey": " oc-key ", "opencodeModel": " kimi-k3 ", "opencodeRoutingModel": "glm-5.3-flash",
            "thinkingLevel": "high"
        });
        let ollama = AiSettingsInput::from_library(&ia).normalize();
        assert_eq!(ollama.provider, AiProvider::Ollama);
        assert_eq!((ollama.api_key.as_str(), ollama.selected_model.as_str(), ollama.routing_model.as_str()), ("ollama-key", "gpt-oss:120b", ""));

        let mut chosen = ia.clone();
        chosen["provider"] = "opencode".into();
        let input: AiSettingsInput = serde_json::from_value(chosen.clone()).expect("settings");
        assert_eq!(input, AiSettingsInput::from_library(&chosen), "the window and the library read the same names");
        let opencode = input.normalize();
        assert_eq!(opencode.provider, AiProvider::OpenCode);
        assert_eq!((opencode.api_key.as_str(), opencode.selected_model.as_str(), opencode.routing_model.as_str()), ("oc-key", "kimi-k3", "glm-5.3-flash"));
        assert_eq!(opencode.image_model, "", "the image model of Ollama is not OpenCode Go's");
        assert_eq!(think_value(&opencode, "kimi-k3"), Value::String("high".into()));

        // A library that only has OpenCode Go set up answers with it.
        let only = AiSettingsInput::from_library(&serde_json::json!({ "opencodeApiKey": "k", "opencodeModel": "glm-5.3" }));
        assert_eq!(only.provider(), AiProvider::OpenCode);
        // An unknown provider is no choice.
        let odd: AiSettingsInput = serde_json::from_value(serde_json::json!({ "provider": "otro", "selectedModel": "qwen3" })).expect("settings");
        assert_eq!(odd.provider(), AiProvider::Ollama);
    }

    #[test]
    fn empty_window_settings_are_completed_from_the_library() {
        let window = AiSettingsInput { thinking_enabled: true, ..Default::default() }.normalize();
        assert!(!window.is_complete());
        let ia = serde_json::json!({
            "provider": "opencode",
            "opencodeApiKey": " clave ",
            "opencodeModel": "glm-5.3",
            "opencodeImageModel": "kimi-k3",
            "opencodeRoutingModel": "glm-5.3-flash"
        });
        let completed = window.completed_from_library(&ia);
        assert_eq!(completed.provider, AiProvider::OpenCode);
        assert_eq!((completed.api_key.as_str(), completed.selected_model.as_str()), ("clave", "glm-5.3"));
        assert_eq!((completed.image_model.as_str(), completed.routing_model.as_str()), ("kimi-k3", "glm-5.3-flash"));
        assert!(completed.is_complete());

        let own = AiSettings { provider: AiProvider::OpenCode, api_key: "propia".into(), selected_model: "otro".into(), ..window.clone() };
        assert_eq!(own.completed_from_library(&ia), own);
        // The window's own choice stays, also an empty image model.
        let chosen = AiSettings { api_key: String::new(), ..own.clone() }.completed_from_library(&ia);
        assert_eq!((chosen.api_key.as_str(), chosen.selected_model.as_str(), chosen.image_model.as_str()), ("clave", "otro", ""));

        // A local Ollama needs no key: the library's is never added to it.
        let local = AiSettings { selected_model: "qwen3".into(), ollama_url: "http://127.0.0.1:11434".into(), ..window.clone() };
        assert!(local.is_complete());
        assert_eq!(local.completed_from_library(&serde_json::json!({ "apiKey": "nube", "selectedModel": "otro" })), local);

        // Someone just chose a provider the library does not have stored yet:
        // the other one's key and models are not its.
        let input = |provider: AiProvider| AiSettingsInput { provider: Some(provider), thinking_enabled: true, ..Default::default() }.normalize();
        let ollama_library = serde_json::json!({ "provider": "ollama", "ollamaUrl": "http://127.0.0.1:11434", "apiKey": "k", "selectedModel": "qwen3" });
        let switched = input(AiProvider::OpenCode).completed_from_library(&ollama_library);
        assert_eq!((switched.provider, switched.api_key.as_str(), switched.selected_model.as_str()), (AiProvider::OpenCode, "", ""));
        let back = input(AiProvider::Ollama).completed_from_library(&ia);
        assert_eq!((back.provider, back.api_key.as_str(), back.selected_model.as_str()), (AiProvider::Ollama, "", ""));
        let same = input(AiProvider::Ollama).completed_from_library(&ollama_library);
        assert_eq!((same.ollama_url.as_str(), same.api_key.as_str(), same.selected_model.as_str()), ("http://127.0.0.1:11434", "k", "qwen3"));

        // A value of the wrong type loses only its own field.
        let odd = AiSettingsInput::from_library(&serde_json::json!({ "opencodeModel": 3, "opencodeApiKey": "k", "thinkingEnabled": "no" }));
        assert_eq!((odd.opencode_api_key.as_str(), odd.opencode_model.as_str(), odd.thinking_enabled), ("k", "", true));

        assert_eq!(window.completed_from_library(&serde_json::json!({})), window);
    }
}
