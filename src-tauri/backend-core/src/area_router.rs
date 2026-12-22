//! The router mid-run: when the agent finds it lacks tools and says what it
//! needs (`change_tool_areas` with `need`), a short call to the routing
//! model picks the areas that cover it (`tool_routing::reroute_prompt`), so
//! the run continues with the tools it was missing instead of failing.

use std::sync::Arc;
use std::time::Duration;

use super::agent::{AgentProvider, ProviderMessage, ProviderMessageRole, ProviderRequest};
use super::context::BackendRequestContext;
use super::control::RequestControl;
use super::tool_routing::{parse_router_answer, reroute_prompt, ToolArea};

/// Longest wait for the routing model; past it, the words of the need decide.
pub const REROUTE_TIMEOUT: Duration = Duration::from_secs(30);

/// Routing model, called without tools or thinking.
#[derive(Clone)]
pub struct AreaRouter(pub Arc<dyn AgentProvider>);

impl std::fmt::Debug for AreaRouter {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("AreaRouter")
    }
}

impl AreaRouter {
    /// The offered areas that cover `need`; `None` when the model did not
    /// answer in time or legibly, or named none.
    pub fn areas_for(
        &self,
        context: &BackendRequestContext,
        control: &RequestControl,
        request: &str,
        need: &str,
        current: &[ToolArea],
        offered: &[ToolArea],
    ) -> Option<Vec<ToolArea>> {
        let (system, user) = reroute_prompt(offered, current, request, need);
        let message = |role, content: String| ProviderMessage { role, content, images: Vec::new(), tool_calls: Vec::new(), tool_name: None };
        let provider_request = ProviderRequest {
            context: context.clone(),
            messages: vec![message(ProviderMessageRole::System, system), message(ProviderMessageRole::User, user)],
            tools: Vec::new(),
            // A routing call: no thinking, the same answer each time.
            without_thinking: true,
            classifying: true,
        };
        let answer = self.0.chat(&provider_request, &control.with_timeout(REROUTE_TIMEOUT)).ok()?;
        parse_router_answer(&answer.message.content, offered, &[]).areas.filter(|areas| !areas.is_empty())
    }
}
