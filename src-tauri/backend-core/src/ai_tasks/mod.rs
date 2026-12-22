//! AI tasks: requests too long for one turn. The agent creates a task (only
//! the agent, from a chat of the app or Telegram), and Notia works it out of
//! the turn in three phases, each a run of the agent with its own prompt
//! file of `.agent/promps`:
//!
//! 1. the **planner** turns the goal into steps;
//! 2. the **executor** runs once per step until every step is done;
//! 3. the **review** checks the work and approves it, or asks for more
//!    steps, which the executor runs before another review.
//!
//! A step the plan (or a review) tags `[agente: contador.md]` is worked by
//! that prompt file of `.agent/promps` instead of the executor's, when the
//! goal or the person's rules ask for it (`step_agents`, `resolve_agents`).
//!
//! A step that depends on something that has not happened yet (a reply by
//! mail, a date) leaves the task waiting until it happens (`waits`).
//!
//! This module holds the model, what comes next, how the answers of the
//! planner and the review are read, the requests of each phase, the
//! workflow drawn as Mermaid and the agent's tools. The adapter
//! (`app/src/ai_task_runner.rs`) stores the tasks in the library's SQLite
//! database for a week and runs them.

pub mod chat;
pub mod prompts;
pub mod tools;
pub mod turn;
pub mod views;
pub mod waits;
pub mod workflow;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

use crate::error::{BackendError, BackendErrorCode};
use crate::tool_routing::RouterAgent;

pub use waits::AiTaskWait;

/// Default prompt files of the three phases, written to `.agent/promps`
/// when missing; the person may edit them.
pub const PLANNER_PROMPT: &str = include_str!("../defaults/agent_prompt_planner.md");
pub const EXECUTOR_PROMPT: &str = include_str!("../defaults/agent_prompt_executor.md");
pub const REVIEW_PROMPT: &str = include_str!("../defaults/agent_prompt_review.md");

/// A task is kept a week after it was created, then deleted.
pub const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
pub const MAX_STEPS: usize = 30;
/// Reviews that ask to rework before the task stops for the person.
pub const MAX_REWORK_REVIEWS: usize = 5;
/// Times a task plans again by itself what is missing after a step fails,
/// before it fails for the person.
pub const MAX_RECOVERIES: u32 = 2;
/// Characters of each step's report in the result of a review that wrote
/// none.
const MAX_DIGEST_REPORT_CHARS: usize = 800;
/// Characters of the failed step's report the planner reads.
const MAX_RECOVERY_REPORT_CHARS: usize = 1_500;
pub const MAX_TITLE_CHARS: usize = 120;
pub const MAX_GOAL_CHARS: usize = 12_000;
pub const MAX_STEP_TITLE_CHARS: usize = 200;
pub const MAX_STEP_DETAIL_CHARS: usize = 2_000;
/// Characters kept of a step's report and of the result.
pub const MAX_REPORT_CHARS: usize = 60_000;
/// Characters of one indication of the person, and how many a step or the
/// task keeps (the oldest go first).
pub const MAX_GUIDANCE_CHARS: usize = 2_000;
pub const MAX_GUIDANCE: usize = 20;
/// Note a step keeps when the person paused it while it worked.
pub const PAUSED_STEP_NOTE: &str = "La persona pausó la tarea a mitad de este paso. Antes de repetir algo, verificá qué quedó hecho (datos cambiados, mensajes enviados) y seguí desde ahí.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiTaskStatus {
    Planning,
    Running,
    Reviewing,
    AwaitingApproval,
    /// A step waits for something to happen (`waits`); no runner holds it.
    Waiting,
    Completed,
    Failed,
    Cancelled,
    /// Notia closed while the task worked; it can be resumed.
    Interrupted,
    /// The person paused it, now or before a step; no runner holds it and
    /// it goes on from the same step when resumed.
    Paused,
}

impl AiTaskStatus {
    pub fn id(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Running => "running",
            Self::Reviewing => "reviewing",
            Self::AwaitingApproval => "awaiting-approval",
            Self::Waiting => "waiting",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::Paused => "paused",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        [
            Self::Planning,
            Self::Running,
            Self::Reviewing,
            Self::AwaitingApproval,
            Self::Waiting,
            Self::Completed,
            Self::Failed,
            Self::Cancelled,
            Self::Interrupted,
            Self::Paused,
        ]
        .into_iter()
        .find(|status| status.id() == id)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Planning => "Planificando",
            Self::Running => "Ejecutando",
            Self::Reviewing => "En revisión",
            Self::AwaitingApproval => "Esperando aprobación",
            Self::Waiting => "Esperando",
            Self::Completed => "Completada",
            Self::Failed => "Falló",
            Self::Cancelled => "Cancelada",
            Self::Interrupted => "Interrumpida",
            Self::Paused => "Pausada",
        }
    }

    /// It has not ended: a runner works on it, or it waits.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Planning | Self::Running | Self::Reviewing | Self::AwaitingApproval | Self::Waiting)
    }

    /// It stopped before ending well and can go on from where it was, or it
    /// waits and can go on without waiting more.
    pub fn is_resumable(self) -> bool {
        matches!(self, Self::Failed | Self::Cancelled | Self::Interrupted | Self::Waiting | Self::Paused)
    }

    /// A runner works on it now: it can be paused.
    pub fn is_pausable(self) -> bool {
        matches!(self, Self::Planning | Self::Running | Self::Reviewing | Self::AwaitingApproval)
    }
}

/// The three agents of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiTaskPhase {
    Planner,
    Executor,
    Review,
}

impl AiTaskPhase {
    pub const ALL: [AiTaskPhase; 3] = [AiTaskPhase::Planner, AiTaskPhase::Executor, AiTaskPhase::Review];

    /// Its prompt file in `.agent/promps`.
    pub fn prompt_file(self) -> &'static str {
        match self {
            Self::Planner => "planificador.md",
            Self::Executor => "ejecutor.md",
            Self::Review => "review.md",
        }
    }

    pub fn default_prompt(self) -> &'static str {
        match self {
            Self::Planner => PLANNER_PROMPT,
            Self::Executor => EXECUTOR_PROMPT,
            Self::Review => REVIEW_PROMPT,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Planner => "Planificador",
            Self::Executor => "Ejecutor",
            Self::Review => "Review",
        }
    }

    /// The prompt file that works a run of the phase: a step's own agent,
    /// or the phase's file.
    pub fn run_prompt_file(self, step: Option<&AiTaskStep>) -> String {
        match (self, step.and_then(|step| step.agent.as_deref())) {
            (Self::Executor, Some(agent)) => agent.to_string(),
            _ => self.prompt_file().to_string(),
        }
    }

    /// The phase may change data: the planner and the review only read.
    pub fn writes(self) -> bool {
        self == Self::Executor
    }
}

/// Where the agent created the task: approvals and the result go back there
/// (Telegram), or stay in the panel (the app).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AiTaskOrigin {
    App,
    Telegram,
}

impl AiTaskOrigin {
    pub fn label(self) -> &'static str {
        match self {
            Self::App => "Notia",
            Self::Telegram => "Telegram",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StepStatus {
    Pending,
    Running,
    /// It waits for something to happen before it goes on.
    Waiting,
    Done,
    Failed,
}

impl StepStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pendiente",
            Self::Running => "En curso",
            Self::Waiting => "Esperando",
            Self::Done => "Hecho",
            Self::Failed => "Falló",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTaskStep {
    /// `s1`, `s2`… in the order they were planned.
    pub id: String,
    /// 0 for the first plan; each review that asks to rework adds steps of
    /// the next round.
    pub round: u32,
    pub title: String,
    pub detail: String,
    pub status: StepStatus,
    /// The prompt file of `.agent/promps` that works the step instead of
    /// the executor's, when the plan named one (`[agente: contador.md]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The workflow the step runs (`[workflow: x]` in the plan).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow: Option<StepWorkflow>,
    /// The output of the workflow the step ran, for the inputs of the
    /// workflows of the next steps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_output: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub report: Option<String>,
    /// What the executor did before each wait of the step, and how each
    /// wait ended.
    #[serde(default)]
    pub notes: Vec<String>,
    /// The task pauses when it reaches this step, before working it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pause_before: bool,
    /// What the person told the agent about this step; every run of the
    /// step reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guidance: Vec<String>,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
    #[serde(default)]
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTaskReview {
    /// The round of steps it checked.
    pub round: u32,
    pub approved: bool,
    pub feedback: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalKind {
    Confirmation,
    Clarification,
    Plan,
}

/// What a phase waits for from the person: a change to confirm, a question
/// to answer or a plan to approve.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTaskApproval {
    pub id: String,
    pub phase: AiTaskPhase,
    #[serde(default)]
    pub step_id: Option<String>,
    pub kind: ApprovalKind,
    pub title: String,
    /// The change (its preview) or the plan, as text.
    #[serde(default)]
    pub detail: String,
    /// The choices of a question.
    #[serde(default)]
    pub options: Vec<String>,
    pub created_at_ms: i64,
    /// The Telegram message that asked, to mark it answered.
    #[serde(default)]
    pub telegram_message_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTask {
    pub id: String,
    pub title: String,
    pub goal: String,
    pub origin: AiTaskOrigin,
    /// The Owner's Telegram chat of a task created there.
    #[serde(default)]
    pub telegram_chat_id: Option<i64>,
    /// The saved chat of the app the task was asked in (its logical path):
    /// how the task ended is written there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_chat: Option<String>,
    /// The person chose «Confirmar todos» when the task was created: its
    /// changes are applied without asking (questions are still asked).
    pub approve_all: bool,
    pub status: AiTaskStatus,
    /// The phase that works now.
    #[serde(default)]
    pub phase: Option<AiTaskPhase>,
    #[serde(default)]
    pub steps: Vec<AiTaskStep>,
    /// Its goal changed (`resume_ai_task` with `goal`): the planner plans
    /// what is still missing after the steps already done.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replan: bool,
    /// Times it planned again by itself after a step failed
    /// (`MAX_RECOVERIES`); a resume by the person starts the count again.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub recoveries: u32,
    /// Why the last step failed, for the planner that plans around it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery: Option<String>,
    #[serde(default)]
    pub reviews: Vec<AiTaskReview>,
    /// What the agent asked a new review to check (`review_ai_task`).
    #[serde(default)]
    pub review_request: Option<String>,
    /// What the person told the agents about the whole task; every phase
    /// reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub guidance: Vec<String>,
    #[serde(default)]
    pub pending: Option<AiTaskApproval>,
    /// What a step waits for, while the task waits or after the executor
    /// asked for it in the run that works now.
    #[serde(default)]
    pub wait: Option<AiTaskWait>,
    /// How the last wait ended, for the executor's next run of the step.
    #[serde(default)]
    pub wake: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub finished_at_ms: Option<i64>,
}

/// What the runner does next with a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextWork {
    Plan,
    /// The index of the first step not done.
    Execute(usize),
    Review,
    Done,
}

impl AiTask {
    /// A new task, waiting for its plan.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        title: &str,
        goal: &str,
        origin: AiTaskOrigin,
        telegram_chat_id: Option<i64>,
        approve_all: bool,
        now_ms: i64,
    ) -> Self {
        Self {
            id,
            title: clipped(title, MAX_TITLE_CHARS),
            goal: goal.trim().to_string(),
            origin,
            telegram_chat_id,
            origin_chat: None,
            approve_all,
            status: AiTaskStatus::Planning,
            phase: Some(AiTaskPhase::Planner),
            steps: Vec::new(),
            replan: false,
            recoveries: 0,
            recovery: None,
            reviews: Vec::new(),
            review_request: None,
            guidance: Vec::new(),
            pending: None,
            wait: None,
            wake: None,
            result: None,
            error: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            finished_at_ms: None,
        }
    }

    /// The round of the newest steps.
    pub fn current_round(&self) -> u32 {
        self.steps.iter().map(|step| step.round).max().unwrap_or(0)
    }

    pub fn next_work(&self) -> NextWork {
        if self.steps.is_empty() || self.replan {
            return NextWork::Plan;
        }
        if let Some(index) = self.steps.iter().position(|step| step.status != StepStatus::Done) {
            return NextWork::Execute(index);
        }
        let round = self.current_round();
        let approved = self.reviews.iter().any(|review| review.round == round && review.approved);
        if approved && self.review_request.is_none() {
            NextWork::Done
        } else {
            NextWork::Review
        }
    }

    /// Steps done, and all of them.
    pub fn progress(&self) -> (usize, usize) {
        (self.steps.iter().filter(|step| step.status == StepStatus::Done).count(), self.steps.len())
    }

    /// The plan the planner returned, as the steps of the first round. A
    /// task planned again after its goal changed keeps the steps already
    /// done and adds the new ones after them, in a new round (so a review
    /// of the old goal does not approve them).
    pub fn set_plan(&mut self, planned: Vec<PlannedStep>) {
        self.recovery = None;
        if !self.replan {
            self.steps = numbered_steps(planned, 0, 0);
            return;
        }
        self.replan = false;
        let start = self.steps.iter().filter_map(|step| step.id.strip_prefix('s')?.parse::<usize>().ok()).max().unwrap_or(0);
        let round = self.current_round() + 1;
        self.steps.extend(numbered_steps(planned, round, start));
    }

    /// Points the task at a new `goal` (when given) and plans it again,
    /// from the person's correction: the steps already done stay, with their
    /// reports, and the planner adds only what is missing. `restart` also
    /// forgets the steps and reviews, so the task starts over. Whatever the
    /// old plan waited for or asked is dropped.
    pub fn replan(&mut self, goal: Option<&str>, restart: bool) {
        if let Some(goal) = goal {
            self.goal = goal.trim().to_string();
        }
        if restart {
            self.steps.clear();
            self.reviews.clear();
        } else {
            self.steps.retain(|step| step.status == StepStatus::Done);
        }
        self.replan = !self.steps.is_empty();
        self.recovery = None;
        self.status = AiTaskStatus::Planning;
        self.phase = Some(AiTaskPhase::Planner);
        self.review_request = None;
        self.pending = None;
        self.wait = None;
        self.wake = None;
        self.result = None;
        self.error = None;
        self.finished_at_ms = None;
    }

    /// A step failed with `error`: the task plans again what is missing,
    /// keeping the steps done, with why it failed so the planner takes
    /// another way. False when it already did `MAX_RECOVERIES` times.
    pub fn recover(&mut self, index: usize, error: &str) -> bool {
        if self.recoveries >= MAX_RECOVERIES {
            return false;
        }
        let step = &self.steps[index];
        let error = error.trim();
        let mut note = format!("El paso {} «{}» falló: {error}", index + 1, step.title);
        if let Some(report) = step.report.as_deref().map(str::trim).filter(|report| !report.is_empty() && *report != error) {
            note.push_str(&format!("\nLo que informó: {}", clipped(report, MAX_RECOVERY_REPORT_CHARS)));
        }
        let recoveries = self.recoveries + 1;
        self.replan(None, false);
        self.recoveries = recoveries;
        self.recovery = Some(note);
        true
    }

    /// What the steps done did, for a review that wrote no result: the
    /// report of the only one, or each one under its title, clipped.
    fn steps_digest(&self) -> Option<String> {
        let reports = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| step.status == StepStatus::Done)
            .filter_map(|(index, step)| Some((index, step, step.report.as_deref().map(str::trim).filter(|report| !report.is_empty())?)))
            .collect::<Vec<_>>();
        match reports.as_slice() {
            [] => None,
            [(_, _, report)] => Some(report.to_string()),
            many => Some(
                many.iter()
                    .map(|(index, step, report)| format!("**{}. {}**\n{}", index + 1, step.title, clipped(report, MAX_DIGEST_REPORT_CHARS)))
                    .collect::<Vec<_>>()
                    .join("\n\n"),
            ),
        }
    }

    /// Index of a step by its id.
    pub fn step_index(&self, step_id: &str) -> Result<usize, BackendError> {
        self.steps
            .iter()
            .position(|step| step.id == step_id)
            .ok_or_else(|| BackendError::new(BackendErrorCode::NotFound, "La tarea no tiene ese paso.", false))
    }

    /// Pauses the task where it is: the step at work goes back to pending,
    /// with a note so its next run checks what it already did, and whatever
    /// the run asked the person is dropped.
    pub fn pause(&mut self) {
        if let Some(step) = self.steps.iter_mut().find(|step| step.status == StepStatus::Running) {
            step.status = StepStatus::Pending;
            if step.notes.last().map(String::as_str) != Some(PAUSED_STEP_NOTE) {
                step.notes.push(PAUSED_STEP_NOTE.to_string());
            }
        }
        self.status = AiTaskStatus::Paused;
        self.phase = None;
        self.pending = None;
        self.error = None;
    }

    /// Marks (or unmarks) a step to pause the task when it gets there. A
    /// step already done is not reached again.
    pub fn set_pause_before(&mut self, step_id: &str, pause: bool) -> Result<(), BackendError> {
        let index = self.step_index(step_id)?;
        let step = &mut self.steps[index];
        if pause && step.status == StepStatus::Done {
            return Err(BackendError::invalid_input("Ese paso ya está hecho: elegí uno que falte."));
        }
        step.pause_before = pause;
        Ok(())
    }

    /// The step whose pause stops the task now, taking the mark off so it
    /// goes on when resumed.
    pub fn take_pause_before(&mut self, index: usize) -> bool {
        std::mem::take(&mut self.steps[index].pause_before)
    }

    /// Changes what a step asks for. A step done goes back to pending, so
    /// it is worked again with the new request; its report stays for the
    /// next run.
    pub fn edit_step(&mut self, step_id: &str, title: Option<&str>, detail: Option<&str>) -> Result<(), BackendError> {
        if title.is_none() && detail.is_none() {
            return Err(BackendError::invalid_input("Decí qué cambia del paso: title o detail."));
        }
        let index = self.step_index(step_id)?;
        let step = &mut self.steps[index];
        if let Some(title) = title.map(str::trim).filter(|title| !title.is_empty()) {
            step.title = clipped(title, MAX_STEP_TITLE_CHARS);
        }
        if let Some(detail) = detail {
            step.detail = clipped(detail, MAX_STEP_DETAIL_CHARS);
        }
        if step.status == StepStatus::Done {
            step.status = StepStatus::Pending;
            step.finished_at_ms = None;
        }
        Ok(())
    }

    /// Keeps an indication of the person for a step, or for the whole task.
    pub fn add_guidance(&mut self, step_id: Option<&str>, text: &str) -> Result<(), BackendError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(BackendError::invalid_input("La indicación está vacía."));
        }
        if text.chars().count() > MAX_GUIDANCE_CHARS {
            return Err(BackendError::invalid_input(format!("La indicación tiene más de {MAX_GUIDANCE_CHARS} caracteres.")));
        }
        let list = match step_id {
            Some(step_id) => {
                let index = self.step_index(step_id)?;
                &mut self.steps[index].guidance
            }
            None => &mut self.guidance,
        };
        list.push(text.to_string());
        if list.len() > MAX_GUIDANCE {
            list.remove(0);
        }
        Ok(())
    }

    /// Ends the review of the current round. An approval completes the task
    /// with its result; a rework adds the steps it asks for (or one that
    /// asks to fix what it said), until `MAX_REWORK_REVIEWS`.
    pub fn apply_review(&mut self, outcome: ReviewOutcome, now_ms: i64) -> ReviewEffect {
        let round = self.current_round();
        self.review_request = None;
        self.reviews.push(AiTaskReview { round, approved: outcome.approved, feedback: outcome.feedback.clone(), at_ms: now_ms });
        if outcome.approved {
            // A review without a result leaves the work itself: the report of
            // the only step, or what each step did. Its comments may be a
            // question to the person («si querés que siga así, confirmá»)
            // instead of the list asked, and the last step alone tells only
            // its part (2026-12-05).
            let result = Some(outcome.result)
                .filter(|result| !result.trim().is_empty())
                .or_else(|| self.steps_digest())
                .unwrap_or(outcome.feedback);
            self.result = Some(clipped_report(&result));
            return ReviewEffect::Approved;
        }
        let reworks = self.reviews.iter().filter(|review| !review.approved).count();
        if reworks >= MAX_REWORK_REVIEWS {
            return ReviewEffect::Exhausted;
        }
        let steps = if outcome.steps.is_empty() {
            vec![PlannedStep {
                title: "Corregir lo que pidió la revisión".to_string(),
                detail: clipped(&outcome.feedback, MAX_STEP_DETAIL_CHARS),
                agent: None,
                workflow: None,
            }]
        } else {
            outcome.steps
        };
        let start = self.steps.len();
        self.steps.extend(numbered_steps(steps, round + 1, start));
        ReviewEffect::Rework
    }
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// What a review did to the task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewEffect {
    Approved,
    Rework,
    /// It asked to rework too many times: the task stops for the person.
    Exhausted,
}

/// A step as the planner or the review wrote it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlannedStep {
    pub title: String,
    pub detail: String,
    /// The agent the plan named for the step, as written; `resolve_agents`
    /// keeps it only when it is one of the offered agents.
    pub agent: Option<String>,
    /// The workflow the plan named for the step (`[workflow: x {…}]`);
    /// `resolve_workflows` keeps it only when the workflow exists.
    pub workflow: Option<StepWorkflow>,
}

/// The workflow a step runs, with the inputs the plan wrote for it. Rust
/// runs it without the model when every required input is known (written
/// here, or an output of an earlier step's workflow); otherwise the
/// executor runs it with `run_workflow`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepWorkflow {
    pub name: String,
    #[serde(default, skip_serializing_if = "serde_json::Map::is_empty")]
    pub inputs: serde_json::Map<String, serde_json::Value>,
}

/// Keeps the workflow of each step only when it is one of `known`.
pub fn resolve_workflows(steps: &mut [PlannedStep], known: &[String]) {
    for step in steps {
        step.workflow = step.workflow.take().filter(|workflow| known.iter().any(|name| *name == workflow.name));
    }
}

/// The inputs of the workflow a step runs, when every required one is
/// known: the ones the plan wrote, then the outputs of the latest earlier
/// step whose workflow gave one of that name. `None` when one is missing:
/// the executor runs the step.
pub fn step_workflow_inputs(task: &AiTask, index: usize, inputs: &[crate::workflows::PortSpec]) -> Option<serde_json::Map<String, serde_json::Value>> {
    let step = task.steps.get(index)?;
    let mut values = step.workflow.as_ref()?.inputs.clone();
    for input in inputs {
        if values.get(&input.name).is_some_and(|value| !value.is_null()) {
            continue;
        }
        let earlier = task.steps[..index]
            .iter()
            .rev()
            .filter(|step| step.status == StepStatus::Done)
            .find_map(|step| step.workflow_output.as_ref()?.get(&input.name).filter(|value| !value.is_null()).cloned());
        match earlier {
            Some(value) => {
                values.insert(input.name.clone(), value);
            }
            None if input.required => return None,
            None => {}
        }
    }
    Some(values)
}

/// The agents a plan may name for its steps: the prompt files of
/// `.agent/promps` except the three phases' own (the executor's is what a
/// step without an agent uses).
pub fn step_agents(agents: Vec<RouterAgent>) -> Vec<RouterAgent> {
    agents
        .into_iter()
        .filter(|agent| !AiTaskPhase::ALL.iter().any(|phase| agent.file_name.eq_ignore_ascii_case(phase.prompt_file())))
        .collect()
}

/// Keeps the agent of each step only when it is one of `agents`, written as
/// its file name; any other is dropped and the executor works the step.
pub fn resolve_agents(steps: &mut [PlannedStep], agents: &[RouterAgent]) {
    for step in steps {
        step.agent = crate::tool_routing::chosen_agent(step.agent.as_deref(), agents);
    }
}

/// What a review answered.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewOutcome {
    pub approved: bool,
    pub feedback: String,
    /// The steps to rework.
    pub steps: Vec<PlannedStep>,
    /// The result for the person, when it approves.
    pub result: String,
}

/// Identifies a phase's run in the agent request: the runtime gives it the
/// phase's tools and guidance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiTaskTurn {
    pub task_id: String,
    pub phase: AiTaskPhase,
}

fn numbered_steps(planned: Vec<PlannedStep>, round: u32, start: usize) -> Vec<AiTaskStep> {
    planned
        .into_iter()
        .take(MAX_STEPS.saturating_sub(start).max(1))
        .enumerate()
        .map(|(index, step)| AiTaskStep {
            id: format!("s{}", start + index + 1),
            round,
            title: clipped(&step.title, MAX_STEP_TITLE_CHARS),
            detail: clipped(&step.detail, MAX_STEP_DETAIL_CHARS),
            status: StepStatus::Pending,
            agent: step.agent,
            workflow: step.workflow,
            workflow_output: None,
            report: None,
            notes: Vec::new(),
            pause_before: false,
            guidance: Vec::new(),
            started_at_ms: None,
            finished_at_ms: None,
        })
        .collect()
}

/// `value` trimmed to `max` characters, with an ellipsis when cut.
pub fn clipped(value: &str, max: usize) -> String {
    let value = value.trim();
    if value.chars().count() <= max {
        return value.to_string();
    }
    format!("{}…", value.chars().take(max.saturating_sub(1)).collect::<String>().trim_end())
}

/// A step's report or the result, within `MAX_REPORT_CHARS`; a cut one
/// says so at its end, so the next steps know something is missing.
pub fn clipped_report(value: &str) -> String {
    let total = value.trim().chars().count();
    if total <= MAX_REPORT_CHARS {
        return value.trim().to_string();
    }
    let note = format!("\n\n[Informe recortado: se guardaron {MAX_REPORT_CHARS} de {total} caracteres.]");
    format!("{}{note}", clipped(value, MAX_REPORT_CHARS - note.chars().count()))
}
