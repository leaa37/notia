//! Calls of the same action that arrive together (a burst, like several
//! alerts of one scan) wait a moment and run as one turn, so the Owner gets
//! one message instead of one per call (`backend::webhooks::BATCH_QUIET`).

use std::time::Instant;

use super::{listener, lock, WebhookState};
use crate::backend::webhooks::{WebhookCallPrompt, BATCH_MAX_WAIT, BATCH_QUIET, MAX_BATCH_CALLS};
use crate::host::{AppHandle, Manager};

/// The calls of a burst not yet queued.
pub(crate) struct Batch {
    library_id: String,
    prompt: WebhookCallPrompt,
    call_ids: Vec<String>,
    prompts: Vec<String>,
    first: Instant,
    last: Instant,
}

/// Adds a call to its action's burst; the first call of a burst starts the
/// wait that queues it.
pub(super) fn add(app: &AppHandle, library_id: &str, action_id: &str, prompt: WebhookCallPrompt, call_id: String, text: String) {
    let key = format!("{library_id}:{action_id}");
    let state = app.state::<WebhookState>();
    let now = Instant::now();
    let full = {
        let mut batches = lock(&state.batches);
        match batches.get_mut(&key) {
            Some(batch) => {
                batch.call_ids.push(call_id);
                batch.prompts.push(text);
                batch.last = now;
                batch.call_ids.len() >= MAX_BATCH_CALLS
            }
            None => {
                batches.insert(key.clone(), Batch { library_id: library_id.to_string(), prompt, call_ids: vec![call_id], prompts: vec![text], first: now, last: now });
                let app = app.clone();
                let key = key.clone();
                // The wait is a timer of the shared runtime, not a sleeping
                // thread; the run is queued from a blocking task.
                crate::host::async_runtime::spawn(async move {
                    wait_quiet(&app, &key).await;
                    let _ = crate::host::async_runtime::spawn_blocking(move || take_and_flush(&app, &key)).await;
                });
                false
            }
        }
    };
    if full {
        take_and_flush(app, &key);
    }
}

/// Waits until the burst is quiet (or waited enough); a burst already
/// queued (it filled up) ends the wait.
async fn wait_quiet(app: &AppHandle, key: &str) {
    loop {
        let due = {
            let state = app.state::<WebhookState>();
            let batches = lock(&state.batches);
            let Some(batch) = batches.get(key) else { return };
            (batch.last + BATCH_QUIET).min(batch.first + BATCH_MAX_WAIT)
        };
        if Instant::now() >= due {
            return;
        }
        tokio::time::sleep_until(due.into()).await;
    }
}

fn take_and_flush(app: &AppHandle, key: &str) {
    let Some(batch) = lock(&app.state::<WebhookState>().batches).remove(key) else { return };
    if batch.call_ids.len() > 1 {
        log::info!("[notia:webhook] {} llamadas de «{}» juntas en un turno", batch.call_ids.len(), batch.prompt.action);
    }
    let _ = listener::flush(app, &batch.library_id, batch.prompt, batch.call_ids, batch.prompts);
}
