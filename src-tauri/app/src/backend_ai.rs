//! Provider adapter of the agent for the Tauri host.
//!
//! The backend core only knows `AgentProvider`. This module translates that
//! contract to the calls of a [`ChatTransport`] (Ollama's, in
//! `backend_ollama`, and OpenCode Go's, in `backend_opencode`) without
//! exposing Tauri types to the core: messages, tools, the image model,
//! streaming and the tool calls a model wrote as text. Ollama has its own
//! agent provider, which also takes care of the context size and of the
//! separate image model; [`ChosenProvider`] is the one the library chose.

use notia_backend_core::{
    AgentProvider, BackendError, BackendErrorCode, ProviderMessage, ProviderMessageRole,
    ProviderRequest, ProviderResponse, ProviderStreamDelta, ProviderToolCall, RequestControl,
};
use notia_backend_core::ai_settings::AiProvider;
use notia_backend_core::tool_call_recovery;
use serde_json::{json, Value};

use crate::backend_ollama::{NativeOllamaTransport, OllamaAgentProvider};
use crate::backend_opencode::OpenCodeTransport;
use crate::services::ai_service::{
    AiChatMessage, AiChatResult, AiChatStreamDelta, AiHttpSettings, AiToolCall, AiToolCallFunction,
};

const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 600;

#[derive(Clone)]
pub struct AiProviderConfig {
    settings: AiHttpSettings,
    model: String,
    /// Model of the calls that carry images; empty uses `model`.
    image_model: String,
    think: Value,
    tool_timeout_secs: u64,
}

impl AiProviderConfig {
    pub fn new(
        settings: AiHttpSettings,
        model: impl Into<String>,
        think: Value,
    ) -> Result<Self, BackendError> {
        Self::with_tool_timeout(settings, model, think, DEFAULT_TOOL_TIMEOUT_SECS)
    }

    pub fn with_tool_timeout(
        settings: AiHttpSettings,
        model: impl Into<String>,
        think: Value,
        tool_timeout_secs: u64,
    ) -> Result<Self, BackendError> {
        if !(1..=600).contains(&tool_timeout_secs) {
            return Err(BackendError::invalid_input(
                "El tiempo de espera de herramientas debe estar entre 1 y 600 segundos.",
            ));
        }
        Ok(Self {
            settings,
            model: model.into(),
            image_model: String::new(),
            think,
            tool_timeout_secs,
        })
    }

    /// Sends the calls that carry images to `model` (an empty one keeps the
    /// general model): the general model may not read them.
    pub fn with_image_model(mut self, model: impl Into<String>) -> Self {
        self.image_model = model.into();
        self
    }

    /// Model of one call, by whether any of its messages carries images.
    fn model_for(&self, messages: &[ProviderMessage]) -> &str {
        let has_images = messages.iter().any(|message| !message.images.is_empty());
        notia_backend_core::ai_settings::model_for_call(&self.model, &self.image_model, has_images)
    }
}

/// Port used by the provider adapter. The calls carry the internal message
/// shape ([`AiChatMessage`], tool calls under `message.tool_calls`); the
/// OpenCode Go transport translates it to Chat Completions and Ollama's
/// sends it as it is. Tests use a deterministic mock at this boundary.
pub trait ChatTransport: Send + Sync {
    /// `options` carry the call's sampling (`temperature`) and, for Ollama,
    /// its model options (`num_ctx`); `Value::Null` sends none.
    fn chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &[AiChatMessage],
        think: &Value,
        options: &Value,
        control: &RequestControl,
    ) -> Result<AiChatResult, BackendError>;

    #[allow(clippy::too_many_arguments)]
    fn tool_chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &Value,
        tools: &Value,
        think: &Value,
        options: &Value,
        timeout_secs: u64,
        control: &RequestControl,
    ) -> Result<Value, BackendError>;

    #[allow(clippy::too_many_arguments)]
    fn stream_chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &[AiChatMessage],
        think: &Value,
        options: &Value,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    ) -> Result<String, BackendError>;

    /// A tool round streamed: content and thinking arrive as deltas and the
    /// result has the shape of `tool_chat` (`{"message": {...}}`). A
    /// transport without it asks the round without streaming.
    #[allow(clippy::too_many_arguments)]
    fn stream_tool_chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &Value,
        tools: &Value,
        think: &Value,
        options: &Value,
        timeout_secs: u64,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    ) -> Result<Value, BackendError> {
        let _ = on_delta;
        self.tool_chat(settings, model, messages, tools, think, options, timeout_secs, control)
    }
}

/// The transport of one call to `provider`.
pub fn transport(provider: AiProvider) -> Box<dyn ChatTransport> {
    match provider {
        AiProvider::Ollama => Box::new(NativeOllamaTransport),
        AiProvider::OpenCode => Box::new(OpenCodeTransport::new()),
    }
}

/// The agent's provider, as the library chose it.
pub enum ChosenProvider {
    Ollama(OllamaAgentProvider),
    OpenCode(AiAgentProvider),
}

impl ChosenProvider {
    fn agent(&self) -> &dyn AgentProvider {
        match self {
            Self::Ollama(provider) => provider,
            Self::OpenCode(provider) => provider,
        }
    }
}

impl AgentProvider for ChosenProvider {
    fn chat(&self, request: &ProviderRequest, control: &RequestControl) -> Result<ProviderResponse, BackendError> {
        self.agent().chat(request, control)
    }

    fn stream_chat(
        &self,
        request: &ProviderRequest,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(ProviderStreamDelta) -> Result<(), BackendError>,
    ) -> Result<ProviderResponse, BackendError> {
        self.agent().stream_chat(request, control, on_delta)
    }

    fn tool_chat(&self, request: &ProviderRequest, control: &RequestControl) -> Result<ProviderResponse, BackendError> {
        self.agent().tool_chat(request, control)
    }
}

pub struct AiAgentProvider<T = OpenCodeTransport> {
    config: AiProviderConfig,
    transport: T,
}

impl<T> AiAgentProvider<T> {
    pub fn with_transport(config: AiProviderConfig, transport: T) -> Self {
        Self { config, transport }
    }

    /// Sampling of one call: a low temperature for the routing call, so the
    /// same message gets the same route; the model's own otherwise.
    fn call_options(&self, request: &ProviderRequest) -> Value {
        if request.classifying {
            json!({ "temperature": notia_backend_core::ai_settings::CLASSIFYING_TEMPERATURE })
        } else {
            Value::Null
        }
    }
}

/// A tool round whose answer could not be read.
fn invalid_round(message: String) -> BackendError {
    BackendError::new(BackendErrorCode::ProviderUnavailable, message, true)
}

impl<T: ChatTransport> AiAgentProvider<T> {
    /// The `think` of a call: the configured one, or off for a call asked
    /// again after the model answered nothing (`without_thinking`).
    fn think_for(&self, request: &ProviderRequest) -> Value {
        if request.without_thinking {
            json!(false)
        } else {
            self.config.think.clone()
        }
    }
}

impl<T: ChatTransport> AgentProvider for AiAgentProvider<T> {
    fn chat(
        &self,
        request: &ProviderRequest,
        control: &RequestControl,
    ) -> Result<ProviderResponse, BackendError> {
        control.check()?;
        let messages = translate_messages(&request.messages);
        let model = self.config.model_for(&request.messages);
        let answer = self.transport.chat(
            &self.config.settings,
            model,
            &messages,
            &self.think_for(request),
            &self.call_options(request),
            control,
        )?;
        control.check()?;
        Ok(ProviderResponse {
            message: ProviderMessage {
                role: ProviderMessageRole::Assistant,
                content: tool_call_recovery::clean_answer_text(&answer.answer),
                images: Vec::new(),
                tool_calls: Vec::new(),
                tool_name: None,
            },
        })
    }

    fn stream_chat(
        &self,
        request: &ProviderRequest,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(ProviderStreamDelta) -> Result<(), BackendError>,
    ) -> Result<ProviderResponse, BackendError> {
        control.check()?;
        if !request.tools.is_empty() {
            return self.stream_tool_round(request, control, on_delta);
        }
        let messages = translate_messages(&request.messages);
        let model = self.config.model_for(&request.messages);
        let answer = self.transport.stream_chat(
            &self.config.settings,
            model,
            &messages,
            &self.think_for(request),
            &self.call_options(request),
            control,
            &mut |delta| {
                control.check()?;
                on_delta(match delta {
                    AiChatStreamDelta::Thinking(value) => ProviderStreamDelta::Thinking(value),
                    AiChatStreamDelta::Content(value) => ProviderStreamDelta::Content(value),
                })
            },
        )?;
        control.check()?;
        // A streamed answer may carry leaked thinking or a call written as
        // text; an answer that was only markup comes back empty so the agent
        // asks the round again with its tools.
        Ok(ProviderResponse {
            message: ProviderMessage {
                role: ProviderMessageRole::Assistant,
                content: tool_call_recovery::clean_answer_text(&answer),
                images: Vec::new(),
                tool_calls: Vec::new(),
                tool_name: None,
            },
        })
    }

    fn tool_chat(
        &self,
        request: &ProviderRequest,
        control: &RequestControl,
    ) -> Result<ProviderResponse, BackendError> {
        control.check()?;
        let messages =
            serde_json::to_value(translate_messages(&request.messages)).map_err(|_| {
                BackendError::invalid_input("Los mensajes no se pudieron preparar para la IA.")
            })?;
        let tools = translate_tools(&request.tools);
        let model = self.config.model_for(&request.messages);
        let response = self.transport.tool_chat(
            &self.config.settings,
            model,
            &messages,
            &tools,
            &self.think_for(request),
            &self.call_options(request),
            self.config.tool_timeout_secs,
            control,
        )?;
        control.check()?;
        let tool_names = request.tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>();
        translate_tool_response(response, &tool_names).map_err(invalid_round)
    }
}

impl<T: ChatTransport> AiAgentProvider<T> {
    /// A round with tools, streamed: the agent can keep calling tools after
    /// its first result instead of only being able to answer, and the text
    /// the model writes before its calls reaches the person as it arrives.
    fn stream_tool_round(
        &self,
        request: &ProviderRequest,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(ProviderStreamDelta) -> Result<(), BackendError>,
    ) -> Result<ProviderResponse, BackendError> {
        let messages =
            serde_json::to_value(translate_messages(&request.messages)).map_err(|_| {
                BackendError::invalid_input("Los mensajes no se pudieron preparar para la IA.")
            })?;
        let tools = translate_tools(&request.tools);
        let model = self.config.model_for(&request.messages);
        let response = self.transport.stream_tool_chat(
            &self.config.settings,
            model,
            &messages,
            &tools,
            &self.think_for(request),
            &self.call_options(request),
            self.config.tool_timeout_secs,
            control,
            &mut |delta| {
                control.check()?;
                on_delta(match delta {
                    AiChatStreamDelta::Thinking(value) => ProviderStreamDelta::Thinking(value),
                    AiChatStreamDelta::Content(value) => ProviderStreamDelta::Content(value),
                })
            },
        )?;
        control.check()?;
        let tool_names = request.tools.iter().map(|tool| tool.name.as_str()).collect::<Vec<_>>();
        translate_tool_response(response, &tool_names).map_err(invalid_round)
    }
}

pub(crate) fn translate_messages(messages: &[ProviderMessage]) -> Vec<AiChatMessage> {
    messages
        .iter()
        .map(|message| AiChatMessage {
            role: match message.role {
                ProviderMessageRole::System => "system",
                ProviderMessageRole::User => "user",
                ProviderMessageRole::Assistant => "assistant",
                ProviderMessageRole::Tool => "tool",
            }
            .to_string(),
            content: message.content.clone(),
            // Vision attachments are part of the backend protocol. Do not
            // silently drop them when crossing the provider adapter boundary.
            images: message.images.clone(),
            tool_calls: message
                .tool_calls
                .iter()
                .map(|call| AiToolCall {
                    function: AiToolCallFunction {
                        name: call.name.clone(),
                        arguments: call.arguments.clone(),
                    },
                })
                .collect(),
            tool_name: message.tool_name.clone(),
        })
        .collect()
}

pub(crate) fn translate_tools(tools: &[notia_backend_core::ToolDefinition]) -> Value {
    Value::Array(
        tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    }
                })
            })
            .collect(),
    )
}

/// Structured response of a tool round. When the server returned no
/// `tool_calls` but the model wrote them as text (or inside its thinking),
/// the calls to `tool_names` are recovered and the markup removed.
pub(crate) fn translate_tool_response(payload: Value, tool_names: &[&str]) -> Result<ProviderResponse, String> {
    if payload
        .get("error")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.trim().is_empty())
    {
        return Err("La IA devolvió un error al procesar la solicitud.".to_string());
    }

    let message = payload
        .get("message")
        .and_then(Value::as_object)
        .ok_or_else(|| "La respuesta de herramientas de la IA no es válida.".to_string())?;
    let content = message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let tool_calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .map(|calls| {
            calls
                .iter()
                .enumerate()
                .map(|(index, call)| {
                    let function =
                        call.get("function")
                            .and_then(Value::as_object)
                            .ok_or_else(|| {
                                "La respuesta de herramientas de la IA no es válida.".to_string()
                            })?;
                    let name = function
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            "La respuesta de herramientas de la IA no es válida.".to_string()
                        })?;
                    Ok(ProviderToolCall {
                        id: call
                            .get("id")
                            .and_then(Value::as_str)
                            .map(str::trim)
                            .filter(|value| !value.is_empty())
                            .map(ToOwned::to_owned)
                            .unwrap_or_else(|| format!("call-{}", index + 1)),
                        name: name.to_string(),
                        arguments: function
                            .get("arguments")
                            .cloned()
                            .unwrap_or_else(|| json!({})),
                    })
                })
                .collect::<Result<Vec<_>, String>>()
        })
        .transpose()?
        .unwrap_or_default();

    let (content, tool_calls) = if tool_calls.is_empty() {
        let thinking = message.get("thinking").and_then(Value::as_str).unwrap_or_default();
        let recovered = tool_call_recovery::recover_tool_calls(&format!("{thinking}\n{content}"), tool_names)
            .into_iter()
            .enumerate()
            .map(|(index, call)| ProviderToolCall {
                id: format!("recovered-call-{}", index + 1),
                name: call.name,
                arguments: call.arguments,
            })
            .collect::<Vec<_>>();
        (tool_call_recovery::clean_answer_text(&content), recovered)
    } else {
        // The text next to the calls is the agent's note: reasoning leaked
        // into it (up to a stray `</think>`) is not part of it.
        (tool_call_recovery::clean_answer_text(&content), tool_calls)
    };

    Ok(ProviderResponse {
        message: ProviderMessage {
            role: ProviderMessageRole::Assistant,
            content,
            images: Vec::new(),
            tool_calls,
            tool_name: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use notia_backend_core::{
        BackendActor, BackendChannel, BackendRequestContext, BackendScope, ProviderMessage,
        ProviderMessageRole, ToolDefinition,
    };

    const TOOL_RESPONSE_FIXTURE: &str = include_str!("fixtures/tool-response.json");

    struct MockTransport {
        seen_messages: Arc<Mutex<Vec<AiChatMessage>>>,
        seen_tools: Arc<Mutex<Option<Value>>>,
        seen_options: Arc<Mutex<Option<Value>>>,
        response: Value,
    }

    impl ChatTransport for MockTransport {
        fn chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            messages: &[AiChatMessage],
            _: &Value,
            _: &Value,
            _: &RequestControl,
        ) -> Result<AiChatResult, BackendError> {
            *self.seen_messages.lock().expect("messages lock") = messages.to_vec();
            Ok(AiChatResult {
                answer: "respuesta mock".to_string(),
            })
        }

        fn tool_chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            messages: &Value,
            tools: &Value,
            _: &Value,
            options: &Value,
            _: u64,
            _: &RequestControl,
        ) -> Result<Value, BackendError> {
            *self.seen_messages.lock().expect("messages lock") =
                serde_json::from_value(messages.clone()).expect("messages fixture");
            *self.seen_tools.lock().expect("tools lock") = Some(tools.clone());
            *self.seen_options.lock().expect("options lock") = Some(options.clone());
            Ok(self.response.clone())
        }

        fn stream_chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            messages: &[AiChatMessage],
            _: &Value,
            _: &Value,
            _: &RequestControl,
            on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
        ) -> Result<String, BackendError> {
            *self.seen_messages.lock().expect("messages lock") = messages.to_vec();
            on_delta(AiChatStreamDelta::Thinking("pensando".to_string()))?;
            on_delta(AiChatStreamDelta::Content("respuesta".to_string()))?;
            Ok("respuesta".to_string())
        }
    }

    /// Streams a tool round: a note, then a call.
    struct StreamingToolTransport {
        seen_tools: Arc<Mutex<Option<Value>>>,
    }

    impl ChatTransport for StreamingToolTransport {
        fn chat(&self, _: &AiHttpSettings, _: &str, _: &[AiChatMessage], _: &Value, _: &Value, _: &RequestControl) -> Result<AiChatResult, BackendError> {
            unreachable!()
        }

        fn tool_chat(&self, _: &AiHttpSettings, _: &str, _: &Value, _: &Value, _: &Value, _: &Value, _: u64, _: &RequestControl) -> Result<Value, BackendError> {
            unreachable!()
        }

        fn stream_chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            _: &[AiChatMessage],
            _: &Value,
            _: &Value,
            _: &RequestControl,
            _: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
        ) -> Result<String, BackendError> {
            unreachable!("a round with tools streams with its tools")
        }

        fn stream_tool_chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            _: &Value,
            tools: &Value,
            _: &Value,
            _: &Value,
            _: u64,
            _: &RequestControl,
            on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
        ) -> Result<Value, BackendError> {
            *self.seen_tools.lock().expect("tools lock") = Some(tools.clone());
            on_delta(AiChatStreamDelta::Content("Voy a leer la nota.".to_string()))?;
            Ok(json!({"message": {
                "role": "assistant",
                "content": "Voy a leer la nota.",
                "tool_calls": [{"function": {"name": "read_note", "arguments": {"path": "a.md"}}}]
            }}))
        }
    }

    /// Records the model of each call.
    struct ModelTransport {
        models: Arc<Mutex<Vec<String>>>,
    }

    impl ChatTransport for ModelTransport {
        fn chat(&self, _: &AiHttpSettings, model: &str, _: &[AiChatMessage], _: &Value, _: &Value, _: &RequestControl) -> Result<AiChatResult, BackendError> {
            self.models.lock().expect("models lock").push(model.to_string());
            Ok(AiChatResult { answer: "ok".to_string() })
        }

        fn tool_chat(&self, _: &AiHttpSettings, model: &str, _: &Value, _: &Value, _: &Value, _: &Value, _: u64, _: &RequestControl) -> Result<Value, BackendError> {
            self.models.lock().expect("models lock").push(model.to_string());
            Ok(json!({"message": {"role": "assistant", "content": "ok"}}))
        }

        fn stream_chat(
            &self,
            _: &AiHttpSettings,
            _: &str,
            _: &[AiChatMessage],
            _: &Value,
            _: &Value,
            _: &RequestControl,
            _: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
        ) -> Result<String, BackendError> {
            unreachable!()
        }
    }

    #[test]
    fn calls_with_images_go_to_the_image_model() {
        let models = Arc::new(Mutex::new(Vec::new()));
        let provider = AiAgentProvider::with_transport(
            config().with_image_model("gemma4:vision"),
            ModelTransport { models: Arc::clone(&models) },
        );
        let control = RequestControl::new(None);
        let mut with_image = request(false);
        with_image.messages[0].images = vec!["aW1hZ2Vu".to_string()];
        provider.chat(&request(false), &control).expect("text call");
        provider.chat(&with_image, &control).expect("image call");
        let mut tools_with_image = request(true);
        tools_with_image.messages[0].images = vec!["aW1hZ2Vu".to_string()];
        provider.tool_chat(&tools_with_image, &control).expect("tool call");
        // Without an image model the general one reads the images.
        let general = AiAgentProvider::with_transport(config(), ModelTransport { models: Arc::clone(&models) });
        general.chat(&with_image, &control).expect("general call");
        assert_eq!(*models.lock().expect("models lock"), vec!["qwen3:test", "gemma4:vision", "gemma4:vision", "qwen3:test"]);
    }

    fn config() -> AiProviderConfig {
        AiProviderConfig::new(
            AiHttpSettings { ollama_url: String::new(), api_key: "secret-fixture-key".to_string() },
            "qwen3:test",
            json!("medium"),
        )
        .expect("valid config")
    }

    fn request(with_tools: bool) -> ProviderRequest {
        ProviderRequest {
            context: BackendRequestContext {
                request_id: "request-1".to_string(),
                library_id: "library-1".to_string(),
                actor: BackendActor {
                    library_user_id: "user-owner".to_string(),
                    external_identity: None,
                },
                channel: BackendChannel::App,
                scope: BackendScope::Library,
                persistence_policy: notia_backend_core::PersistencePolicy::Persistent,
            },
            messages: vec![ProviderMessage {
                role: ProviderMessageRole::User,
                content: "lee la nota".to_string(),
                images: Vec::new(),
                tool_calls: Vec::new(),
                tool_name: None,
            }],
            tools: if with_tools {
                vec![ToolDefinition {
                    name: "read_note".to_string(),
                    description: "Lee una nota".to_string(),
                    input_schema: json!({
                        "type": "object",
                        "properties": {"path": {"type": "string"}}
                    }),
                    scopes: vec![BackendScope::Library],
                    read_only: true,
                    requires_confirmation: false,
                }]
            } else {
                Vec::new()
            },
            without_thinking: false,
            classifying: false,
        }
    }

    #[test]
    fn a_streamed_round_with_tools_sends_them_and_returns_the_calls() {
        let seen_tools = Arc::new(Mutex::new(None));
        let provider = AiAgentProvider::with_transport(
            config(),
            StreamingToolTransport { seen_tools: Arc::clone(&seen_tools) },
        );
        let mut deltas = Vec::new();
        let response = provider
            .stream_chat(&request(true), &RequestControl::new(None), &mut |delta| {
                deltas.push(delta);
                Ok(())
            })
            .expect("streamed tool round");
        assert_eq!(deltas, vec![ProviderStreamDelta::Content("Voy a leer la nota.".to_string())]);
        assert_eq!(response.message.content, "Voy a leer la nota.");
        assert_eq!(response.message.tool_calls.len(), 1);
        assert_eq!(response.message.tool_calls[0].name, "read_note");
        assert_eq!(response.message.tool_calls[0].arguments, json!({"path": "a.md"}));
        let tools = seen_tools.lock().expect("tools lock").clone().expect("tools sent");
        assert_eq!(tools[0]["function"]["name"], "read_note");
    }

    #[test]
    fn translates_messages_and_tools_without_calling_the_provider() {
        let seen_messages = Arc::new(Mutex::new(Vec::new()));
        let seen_tools = Arc::new(Mutex::new(None));
        let transport = MockTransport {
            seen_messages: Arc::clone(&seen_messages),
            seen_tools: Arc::clone(&seen_tools),
            seen_options: Arc::new(Mutex::new(None)),
            response: serde_json::from_str(TOOL_RESPONSE_FIXTURE).expect("tool fixture"),
        };
        let provider = AiAgentProvider::with_transport(config(), transport);
        let response = provider
            .tool_chat(&request(true), &RequestControl::new(None))
            .expect("mock tool response");

        assert_eq!(seen_messages.lock().expect("messages lock")[0].role, "user");
        assert_eq!(
            seen_messages.lock().expect("messages lock")[0].content,
            "lee la nota"
        );
        assert_eq!(
            seen_tools
                .lock()
                .expect("tools lock")
                .as_ref()
                .expect("tools")[0]["type"],
            "function"
        );
        assert_eq!(response.message.tool_calls[0].id, "call-1");
        assert_eq!(response.message.tool_calls[0].name, "read_note");
        assert_eq!(
            response.message.tool_calls[0].arguments["path"],
            "notes/example.md"
        );
    }

    #[test]
    fn translates_stream_deltas_and_final_content() {
        let transport = MockTransport {
            seen_messages: Arc::new(Mutex::new(Vec::new())),
            seen_tools: Arc::new(Mutex::new(None)),
            seen_options: Arc::new(Mutex::new(None)),
            response: Value::Null,
        };
        let provider = AiAgentProvider::with_transport(config(), transport);
        let mut deltas = Vec::new();
        let response = provider
            .stream_chat(&request(false), &RequestControl::new(None), &mut |delta| {
                deltas.push(delta);
                Ok(())
            })
            .expect("mock stream response");

        assert_eq!(response.message.content, "respuesta");
        assert_eq!(
            deltas,
            vec![
                ProviderStreamDelta::Thinking("pensando".to_string()),
                ProviderStreamDelta::Content("respuesta".to_string()),
            ]
        );
    }

    #[test]
    fn recovers_tool_calls_written_as_text() {
        let response = translate_tool_response(
            json!({ "message": {
                "content": "Busco.\n<function=search_library><parameter=query>ticket</parameter></function>",
                "thinking": ""
            }}),
            &["search_library"],
        )
        .expect("response");
        assert_eq!(response.message.content, "Busco.");
        assert_eq!(response.message.tool_calls[0].name, "search_library");
        assert_eq!(response.message.tool_calls[0].arguments, json!({ "query": "ticket" }));

        let untouched = translate_tool_response(
            json!({ "message": { "content": "<function=other><parameter=a>1</parameter></function>" } }),
            &["search_library"],
        )
        .expect("response");
        assert!(untouched.message.tool_calls.is_empty());
    }

    #[test]
    fn the_note_next_to_tool_calls_drops_leaked_reasoning() {
        let response = translate_tool_response(
            json!({ "message": {
                "content": "El usuario quiere cargar la cena. Llamo a log_meal.</think>",
                "tool_calls": [{ "function": { "name": "log_meal", "arguments": { "name": "Puchero" } } }]
            }}),
            &["log_meal"],
        )
        .expect("response");
        assert_eq!(response.message.content, "");
        assert_eq!(response.message.tool_calls[0].name, "log_meal");
    }

    #[test]
    fn checks_control_before_transport() {
        let transport = MockTransport {
            seen_messages: Arc::new(Mutex::new(Vec::new())),
            seen_tools: Arc::new(Mutex::new(None)),
            seen_options: Arc::new(Mutex::new(None)),
            response: Value::Null,
        };
        let provider = AiAgentProvider::with_transport(config(), transport);
        let control = RequestControl::new(None);
        control.cancel();
        assert_eq!(
            provider
                .chat(&request(false), &control)
                .expect_err("cancelled request")
                .code,
            BackendErrorCode::Cancelled
        );
    }
}
