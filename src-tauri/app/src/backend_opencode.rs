//! OpenCode Go transport of the provider adapter.
//!
//! It takes the calls of the agent, the tasks and the one-shot calls
//! ([`ChatTransport`]) and sends them to OpenCode Go
//! (`services::opencode_service`). The HTTP call is a task of the async
//! runtime and the calling thread waits for it on a channel while the
//! request control is polled ([`crate::async_wait`]): a cancel or a deadline
//! stops it, on every platform, and no thread is held blocked on the
//! runtime.

use notia_backend_core::{BackendError, RequestControl};
use serde_json::Value;

use crate::async_wait::drive;
use crate::backend_ai::ChatTransport;
use crate::services::ai_service::{AiChatMessage, AiChatResult, AiChatStreamDelta, AiHttpSettings};
use crate::services::opencode_service;

/// Longest call without tools; the request control may stop it sooner.
const CHAT_TIMEOUT_SECS: u64 = 600;

/// Transport to OpenCode Go. `session` is the conversation Go sees: one per
/// provider, so the rounds of a turn share it (and its prompt cache).
pub struct OpenCodeTransport {
    session: String,
}

impl OpenCodeTransport {
    pub fn new() -> Self {
        Self { session: format!("ses_notia{}", uuid::Uuid::new_v4().simple()) }
    }

    /// One call: the model's capabilities decide what the body carries.
    #[allow(clippy::too_many_arguments)]
    fn call(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: Value,
        tools: &Value,
        think: &Value,
        options: &Value,
        stream: bool,
        timeout_secs: u64,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    ) -> Result<Value, BackendError> {
        let api_key = settings.api_key.clone();
        let session = self.session.clone();
        let (model, tools, think, options) = (model.trim().to_string(), tools.clone(), think.clone(), options.clone());
        if model.is_empty() {
            return Err(BackendError::invalid_input("Elegí un modelo de OpenCode Go en Configuración → IA."));
        }
        drive(control, on_delta, move |cancellation, mut emit| async move {
            let capabilities = opencode_service::model_capabilities(&api_key, &model).await;
            let body = opencode_service::request_body(&model, &messages, &tools, &think, &options, capabilities.as_ref(), stream);
            opencode_service::chat(&api_key, &session, &body, timeout_secs, cancellation, &mut emit).await
        })
    }
}

impl Default for OpenCodeTransport {
    fn default() -> Self {
        Self::new()
    }
}

fn serialized(messages: &[AiChatMessage]) -> Result<Value, BackendError> {
    serde_json::to_value(messages).map_err(|_| BackendError::invalid_input("Los mensajes no se pudieron preparar para OpenCode Go."))
}

fn answer_of(payload: &Value) -> String {
    payload.pointer("/message/content").and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

impl ChatTransport for OpenCodeTransport {
    fn chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &[AiChatMessage],
        think: &Value,
        options: &Value,
        control: &RequestControl,
    ) -> Result<AiChatResult, BackendError> {
        let payload = self.call(settings, model, serialized(messages)?, &Value::Null, think, options, false, CHAT_TIMEOUT_SECS, control, &mut |_| Ok(()))?;
        Ok(AiChatResult { answer: answer_of(&payload) })
    }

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
    ) -> Result<Value, BackendError> {
        self.call(settings, model, messages.clone(), tools, think, options, false, timeout_secs, control, &mut |_| Ok(()))
    }

    fn stream_chat(
        &self,
        settings: &AiHttpSettings,
        model: &str,
        messages: &[AiChatMessage],
        think: &Value,
        options: &Value,
        control: &RequestControl,
        on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    ) -> Result<String, BackendError> {
        let payload = self.call(settings, model, serialized(messages)?, &Value::Null, think, options, true, CHAT_TIMEOUT_SECS, control, on_delta)?;
        Ok(answer_of(&payload))
    }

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
        self.call(settings, model, messages.clone(), tools, think, options, true, timeout_secs, control, on_delta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_transport_is_its_own_session() {
        let (first, second) = (OpenCodeTransport::new(), OpenCodeTransport::new());
        assert!(first.session.starts_with("ses_notia"));
        assert_ne!(first.session, second.session);
    }
}
