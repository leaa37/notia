//! AI provider checks and one-shot AI tasks of the interface.
//!
//! The settings screen checks the provider (Ollama or OpenCode Go), lists
//! its models and reads the plan's usage of OpenCode Go with the preferences
//! being edited, and tests the SearXNG server of the web search; the editor
//! turns handwriting into LaTeX, and Meeting uses [`complete`] and
//! [`stream_complete`] for its live answers and insights. Every platform
//! makes the same HTTP calls from Rust; the interface only sends the
//! preferences and the input.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use notia_backend_core::ai_settings::{self, AiModelOptionDto, AiProvider, AiSettings, AiSettingsInput};
use notia_backend_core::RequestControl;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use crate::host::{AppHandle, Manager};

use crate::backend::{BackendError, BackendErrorCode};
use crate::async_wait::wait;
use crate::backend_ai::transport;
use crate::services::ai_service::{self, AiChatMessage, AiHttpSettings};
use crate::services::{opencode_service, web_search_service};

const HEALTH_CACHE_TTL: Duration = Duration::from_secs(10);
const MODEL_LIST_CACHE_TTL: Duration = Duration::from_secs(30);
/// A model's context limit only changes when the model is replaced.
const MODEL_CONTEXT_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const TASK_TIMEOUT: Duration = Duration::from_secs(180);
const INSPECTION_CONCURRENCY: usize = 4;

/// Recent provider answers, so opening settings or a chat does not hit the
/// provider on every render.
#[derive(Default)]
pub(crate) struct AiTasksState {
    health: Mutex<Option<(String, Instant, AiHealthDto)>>,
    models: Mutex<HashMap<String, (Instant, Vec<AiModelOptionDto>)>>,
    /// Context limit of each model, as Ollama reports it.
    contexts: Mutex<HashMap<String, (Instant, Option<usize>)>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiHealthDto {
    ok: bool,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_model: Option<String>,
}

impl AiHealthDto {
    fn new(ok: bool, message: impl Into<String>) -> Self {
        Self { ok, message: message.into(), default_model: None }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AiSettingsPayload {
    settings: AiSettingsInput,
    /// Skip the cached answer (the person asked to check again).
    #[serde(default)]
    fresh: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InkMathPayload {
    settings: AiSettingsInput,
    image_base64: String,
}

fn http(settings: &AiSettings) -> AiHttpSettings {
    AiHttpSettings { ollama_url: settings.ollama_url.clone(), api_key: settings.api_key.clone() }
}

fn provider_error(message: String) -> BackendError {
    BackendError::new(BackendErrorCode::ProviderUnavailable, message, true)
}

fn blocking_error() -> BackendError {
    BackendError::new(BackendErrorCode::Internal, "La operación de IA se interrumpió.", true)
}

/// What tells two providers' answers apart, without the credential.
fn provider_key(settings: &AiSettings) -> String {
    format!(
        "{}::{}::{}",
        settings.provider.as_str(),
        if settings.provider == AiProvider::Ollama { settings.ollama_url.as_str() } else { "" },
        if settings.api_key.is_empty() { "missing" } else { "configured" }
    )
}

fn health_key(settings: &AiSettings) -> String {
    format!("{}::{}", provider_key(settings), settings.selected_model)
}

fn check_health(app: &AppHandle, settings: &AiSettings, fresh: bool) -> AiHealthDto {
    let state = app.state::<AiTasksState>();
    let key = health_key(settings);
    if !fresh {
        if let Ok(guard) = state.health.lock() {
            if let Some((cached_key, at, result)) = guard.as_ref() {
                if *cached_key == key && at.elapsed() < HEALTH_CACHE_TTL {
                    return result.clone();
                }
            }
        }
    }
    let result = match settings.provider {
        AiProvider::Ollama => ollama_health(settings),
        AiProvider::OpenCode => opencode_health(settings),
    };
    if let Ok(mut guard) = state.health.lock() {
        *guard = Some((key, Instant::now(), result.clone()));
    }
    result
}

fn list_models(app: &AppHandle, settings: &AiSettings) -> Result<Vec<AiModelOptionDto>, BackendError> {
    let state = app.state::<AiTasksState>();
    let key = provider_key(settings);
    if let Ok(guard) = state.models.lock() {
        if let Some((at, models)) = guard.get(&key) {
            if at.elapsed() < MODEL_LIST_CACHE_TTL {
                return Ok(models.clone());
            }
        }
    }
    let models = match settings.provider {
        AiProvider::Ollama => ollama_model_options(settings)?,
        AiProvider::OpenCode => opencode_model_options(settings)?,
    };
    if let Ok(mut guard) = state.models.lock() {
        guard.insert(key, (Instant::now(), models.clone()));
    }
    Ok(models)
}

fn ollama_health(settings: &AiSettings) -> AiHealthDto {
    let settings = http(settings);
    match wait(async move { ai_service::check_ollama_health(&settings).await.map_err(provider_error) }) {
        Ok(result) => AiHealthDto { ok: result.ok, message: result.message, default_model: result.default_model },
        Err(error) => AiHealthDto::new(false, error.message),
    }
}

/// The models Ollama has, with the capabilities it reports for each one
/// (inspected a few at a time).
fn ollama_model_options(settings: &AiSettings) -> Result<Vec<AiModelOptionDto>, BackendError> {
    let settings = &http(settings);
    let asked = settings.clone();
    let mut names = wait(async move { ai_service::list_ollama_models(&asked).await.map_err(provider_error) })?.models;
    names.iter_mut().for_each(|name| *name = name.trim().to_string());
    names.retain(|name| !name.is_empty());
    names.sort();
    names.dedup();
    let mut models = Vec::with_capacity(names.len());
    for chunk in names.chunks(INSPECTION_CONCURRENCY) {
        let inspected = std::thread::scope(|scope| {
            let handles = chunk
                .iter()
                .map(|name| scope.spawn(move || inspect(settings, name).ok().map(|details| details.capabilities)))
                .collect::<Vec<_>>();
            handles.into_iter().map(|handle| handle.join().ok().flatten()).collect::<Vec<_>>()
        });
        for (name, capabilities) in chunk.iter().zip(inspected) {
            models.push(ai_settings::model_option(name, capabilities.as_deref()));
        }
    }
    Ok(models)
}

/// What Ollama says about `model`.
fn inspect(settings: &AiHttpSettings, model: &str) -> Result<ai_service::AiModelDetailsResult, BackendError> {
    let (settings, model) = (settings.clone(), model.to_string());
    wait(async move { ai_service::inspect_ollama_model(&settings, &model).await.map_err(provider_error) })
}

/// The model's context limit in tokens, so a call never asks Ollama for
/// more. `None` when it does not report one (a cloud model, an unreachable
/// endpoint): the call then asks for what it needs. Remembered for a while
/// per endpoint and model; the agent's rounds use it too.
pub(crate) fn model_context_of(app: &AppHandle, settings: &AiHttpSettings, model: &str) -> Option<usize> {
    let state = app.state::<AiTasksState>();
    let key = format!(
        "{}::{}::{model}",
        settings.ollama_url,
        if settings.api_key.is_empty() { "missing" } else { "configured" }
    );
    if let Ok(guard) = state.contexts.lock() {
        if let Some((at, context)) = guard.get(&key) {
            if at.elapsed() < MODEL_CONTEXT_CACHE_TTL {
                return *context;
            }
        }
    }
    let context = inspect(settings, model)
        .ok()
        .and_then(|details| details.context_length)
        .map(|tokens| tokens as usize)
        // A tiny or absurd value is a reporting problem, not a limit.
        .filter(|tokens| *tokens >= 2_048);
    if let Ok(mut guard) = state.contexts.lock() {
        guard.insert(key, (Instant::now(), context));
    }
    context
}

/// Model options of a one-shot task: with Ollama, a context that holds its
/// prompt; OpenCode Go decides its own.
fn task_options(app: &AppHandle, settings: &AiSettings, model: &str, prompt_chars: usize, images: usize) -> Value {
    match settings.provider {
        AiProvider::Ollama => ai_settings::task_options(prompt_chars, images, model_context_of(app, &http(settings), model)),
        AiProvider::OpenCode => Value::Null,
    }
}

/// The chat models of OpenCode Go, as its model list describes them.
fn opencode_model_options(settings: &AiSettings) -> Result<Vec<AiModelOptionDto>, BackendError> {
    let api_key = settings.api_key.clone();
    let models = wait(async move { opencode_service::catalog(&api_key, false).await })?;
    Ok(models
        .into_iter()
        .map(|model| AiModelOptionDto {
            supports_thinking: model.reasoning,
            // Levels only when it takes more than one effort for thinking.
            supports_thinking_levels: model.efforts.iter().filter(|effort| effort.as_str() != "none").count() > 1,
            supports_vision: model.vision,
            supports_tools: model.tools,
            name: model.id,
        })
        .collect())
}

/// Whether OpenCode Go takes the credential (it answers the plan's usage
/// only to a valid key of an account with Go).
fn opencode_health(settings: &AiSettings) -> AiHealthDto {
    if settings.api_key.is_empty() {
        return AiHealthDto::new(false, "Falta la API key de OpenCode Go.");
    }
    match opencode_usage(settings) {
        Ok(_) => AiHealthDto::new(true, "Conexión correcta con OpenCode Go."),
        Err(error) => AiHealthDto::new(false, error.message),
    }
}

/// How much of each limit of the OpenCode Go plan is used and left.
fn opencode_usage(settings: &AiSettings) -> Result<Vec<opencode_service::OpenCodeUsageMeter>, BackendError> {
    let api_key = settings.api_key.clone();
    wait(async move { opencode_service::usage(&api_key).await })
}

fn resolve_model(app: &AppHandle, settings: &AiSettings) -> Result<String, BackendError> {
    if !settings.selected_model.is_empty() {
        return Ok(settings.selected_model.clone());
    }
    let names = list_models(app, settings)?.into_iter().map(|model| model.name).collect::<Vec<_>>();
    ai_settings::resolve_model(settings, &names)
}

fn task_messages(system: &str, user: &str, images: Vec<String>) -> Vec<AiChatMessage> {
    let message = |role: &str, content: &str, images: Vec<String>| AiChatMessage {
        role: role.to_string(),
        content: content.to_string(),
        images,
        tool_calls: Vec::new(),
        tool_name: None,
    };
    vec![message("system", system, Vec::new()), message("user", user, images)]
}

/// The window's settings, completed from the active library's configuration
/// when the window left the key or the model empty.
fn with_library_settings(app: &AppHandle, settings: &AiSettings) -> AiSettings {
    if settings.is_complete() {
        return settings.clone();
    }
    let ia = crate::library_catalog::selected_library_id(app)
        .and_then(|library_id| crate::library_config::read_library_config(app, &library_id).ok().flatten())
        .and_then(|config| config.get("ia").cloned());
    match ia {
        Some(ia) => settings.completed_from_library(&ia),
        None => settings.clone(),
    }
}

/// One answer from the provider, without tools and without thinking.
pub(crate) fn complete(app: &AppHandle, settings: &AiSettings, system: &str, user: &str, images: Vec<String>) -> Result<String, BackendError> {
    let settings = &with_library_settings(app, settings);
    // A task with images (a handwritten formula, a photo) goes to the image model.
    let model = match settings.image_model.as_str() {
        image if !images.is_empty() && !image.is_empty() => image.to_string(),
        _ => resolve_model(app, settings)?,
    };
    let options = task_options(app, settings, &model, system.chars().count() + user.chars().count(), images.len());
    let answer = transport(settings.provider).chat(
        &http(settings),
        &model,
        &task_messages(system, user, images),
        &Value::Bool(false),
        &options,
        &RequestControl::new(Some(TASK_TIMEOUT)),
    )?;
    let answer = answer.answer.trim().to_string();
    if answer.is_empty() {
        return Err(provider_error("La IA no devolvió contenido.".to_string()));
    }
    Ok(answer)
}

/// Like [`complete`], hearing the text as it arrives. `control` can cancel it.
pub(crate) fn stream_complete(
    app: &AppHandle,
    settings: &AiSettings,
    system: &str,
    user: &str,
    control: &RequestControl,
    on_text: &mut dyn FnMut(&str),
) -> Result<String, BackendError> {
    let settings = &with_library_settings(app, settings);
    let model = resolve_model(app, settings)?;
    let mut text = String::new();
    let options = task_options(app, settings, &model, system.chars().count() + user.chars().count(), 0);
    let answer = transport(settings.provider).stream_chat(
        &http(settings),
        &model,
        &task_messages(system, user, Vec::new()),
        &Value::Bool(false),
        &options,
        control,
        &mut |delta| {
            if let crate::services::ai_service::AiChatStreamDelta::Content(delta) = delta {
                text.push_str(&delta);
                on_text(&text);
            }
            Ok(())
        },
    )?;
    let answer = if answer.trim().is_empty() { text } else { answer };
    let answer = answer.trim().to_string();
    if answer.is_empty() {
        return Err(provider_error("La IA no devolvió contenido.".to_string()));
    }
    Ok(answer)
}

/// Timeout of one AI task.
pub(crate) fn task_control() -> RequestControl {
    RequestControl::new(Some(TASK_TIMEOUT))
}

pub(crate) async fn ai_check_health(app: AppHandle, payload: AiSettingsPayload) -> Result<AiHealthDto, BackendError> {
    crate::host::async_runtime::spawn_blocking(move || check_health(&app, &with_library_settings(&app, &payload.settings.normalize()), payload.fresh))
        .await
        .map_err(|_| blocking_error())
}

pub(crate) async fn ai_list_models(app: AppHandle, payload: AiSettingsPayload) -> Result<Vec<AiModelOptionDto>, BackendError> {
    crate::host::async_runtime::spawn_blocking(move || list_models(&app, &with_library_settings(&app, &payload.settings.normalize())))
        .await
        .map_err(|_| blocking_error())?
}

/// The limits of the OpenCode Go plan: how much of each is used and left,
/// and when it resets.
pub(crate) async fn ai_opencode_usage(
    app: AppHandle,
    payload: AiSettingsPayload,
) -> Result<Vec<opencode_service::OpenCodeUsageMeter>, BackendError> {
    crate::host::async_runtime::spawn_blocking(move || opencode_usage(&with_library_settings(&app, &payload.settings.normalize_for(AiProvider::OpenCode))))
        .await
        .map_err(|_| blocking_error())?
}

/// Model a chat uses with these preferences.
pub(crate) async fn ai_resolve_model(app: AppHandle, payload: AiSettingsPayload) -> Result<String, BackendError> {
    crate::host::async_runtime::spawn_blocking(move || resolve_model(&app, &with_library_settings(&app, &payload.settings.normalize())))
        .await
        .map_err(|_| blocking_error())?
}

/// Handwritten formula to LaTeX.
pub(crate) async fn ai_recognize_inkmath(app: AppHandle, payload: InkMathPayload) -> Result<String, BackendError> {
    let image = payload.image_base64.trim().to_string();
    if image.is_empty() {
        return Err(BackendError::invalid_input("La imagen de InkMath esta vacia."));
    }
    crate::host::async_runtime::spawn_blocking(move || {
        let answer = complete(
            &app,
            &payload.settings.normalize(),
            ai_settings::INKMATH_SYSTEM_PROMPT,
            ai_settings::INKMATH_USER_PROMPT,
            vec![image],
        )?;
        ai_settings::clean_latex_answer(&answer)
            .ok_or_else(|| provider_error("La IA no devolvió una fórmula LaTeX.".to_string()))
    })
    .await
    .map_err(|_| blocking_error())?
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WebSearchCheckPayload {
    /// The `webSearch` section the settings are editing (host, port, https);
    /// none checks the saved one.
    #[serde(default)]
    settings: Option<Value>,
}

/// «Probar conexión» of Configuración → Búsqueda web: whether the SearXNG
/// server answers JSON at that host and port.
pub(crate) async fn web_search_check(app: AppHandle, payload: WebSearchCheckPayload) -> Result<web_search_service::WebSearchCheck, BackendError> {
    let section = payload.settings.unwrap_or_else(|| crate::device_preferences::section(&app, "webSearch"));
    let base_url = notia_backend_core::device_preferences::searxng_base_url(&section);
    Ok(web_search_service::check(&base_url).await)
}
