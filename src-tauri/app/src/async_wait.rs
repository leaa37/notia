//! Waiting for async work from a plain thread.
//!
//! The agent, the tasks and the tools run on plain threads; the HTTP calls
//! (OpenCode Go, SearXNG) are async. The work runs as a task of the async
//! runtime and the thread waits for it on a channel while the request
//! control is polled: a cancel or a deadline stops the wait and tells the
//! task to stop, and no thread is held blocked on the runtime.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::Duration;

use notia_backend_core::{BackendError, BackendErrorCode, RequestControl};

use crate::services::ai_service::AiChatStreamDelta;

const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Sends the deltas of a call to the waiting thread.
type DeltaSender = Box<dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError> + Send>;

enum Message<T> {
    Delta(AiChatStreamDelta),
    Done(Result<T, BackendError>),
}

/// Runs the future `work` builds as a task of the async runtime: its deltas
/// reach `on_delta` on the calling thread, which waits on a channel while
/// the request control is polled; a cancel, a deadline or a failing
/// consumer tells the task to stop.
pub(crate) fn drive<T, F, Fut>(
    control: &RequestControl,
    on_delta: &mut dyn FnMut(AiChatStreamDelta) -> Result<(), BackendError>,
    work: F,
) -> Result<T, BackendError>
where
    T: Send + 'static,
    F: FnOnce(Arc<AtomicBool>, DeltaSender) -> Fut,
    Fut: Future<Output = Result<T, BackendError>> + Send + 'static,
{
    control.check()?;
    let (sender, receiver) = mpsc::channel();
    let cancellation = Arc::new(AtomicBool::new(false));
    let deltas = sender.clone();
    let task = work(
        Arc::clone(&cancellation),
        Box::new(move |delta| deltas.send(Message::Delta(delta)).map_err(|_| BackendError::cancelled())),
    );
    crate::host::async_runtime::spawn(async move {
        let _ = sender.send(Message::Done(task.await));
    });
    let stop = |error: BackendError| {
        cancellation.store(true, Ordering::Release);
        Err(error)
    };
    loop {
        match receiver.recv_timeout(POLL_INTERVAL) {
            Ok(Message::Delta(delta)) => {
                if let Err(error) = control.check().and_then(|()| on_delta(delta)) {
                    return stop(error);
                }
            }
            Ok(Message::Done(result)) => {
                control.check()?;
                return result;
            }
            Err(RecvTimeoutError::Timeout) => {
                if let Err(error) = control.check() {
                    return stop(error);
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(BackendError::new(BackendErrorCode::Internal, "La llamada se cerró sin una respuesta.", true));
            }
        }
    }
}

/// Waits for a short request (OpenCode Go's model list, the plan's usage)
/// from a thread outside the async runtime: the request runs as a task and
/// the thread waits on a channel.
pub(crate) fn wait<T, Fut>(request: Fut) -> Result<T, BackendError>
where
    T: Send + 'static,
    Fut: Future<Output = Result<T, BackendError>> + Send + 'static,
{
    wait_with_control(&RequestControl::new(None), request)
}

/// [`wait`] for a request of a run: its cancel or deadline stops the wait.
pub(crate) fn wait_with_control<T, Fut>(control: &RequestControl, request: Fut) -> Result<T, BackendError>
where
    T: Send + 'static,
    Fut: Future<Output = Result<T, BackendError>> + Send + 'static,
{
    drive(control, &mut |_| Ok(()), move |_, _| request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancelled_request_stops_the_call_without_waiting_for_it() {
        let control = RequestControl::new(Some(Duration::from_secs(30)));
        let canceller = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            canceller.cancel();
        });
        let (sender, receiver) = mpsc::channel();
        let started = std::time::Instant::now();
        let result: Result<(), BackendError> = drive(&control, &mut |_| Ok(()), move |cancellation, _| async move {
            // A call that only ends when it is told to stop.
            while !cancellation.load(Ordering::Acquire) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            let _ = sender.send(());
            Ok(())
        });
        assert_eq!(result.unwrap_err().code, BackendErrorCode::Cancelled);
        assert!(started.elapsed() < Duration::from_secs(5));
        // The worker heard the stop.
        assert!(receiver.recv_timeout(Duration::from_secs(5)).is_ok());
    }

    #[test]
    fn deltas_reach_the_caller_and_the_result_comes_back() {
        let control = RequestControl::new(Some(Duration::from_secs(30)));
        let mut seen = Vec::new();
        let result = drive(
            &control,
            &mut |delta| {
                if let AiChatStreamDelta::Content(text) = delta {
                    seen.push(text);
                }
                Ok(())
            },
            |_, mut emit| async move {
                emit(AiChatStreamDelta::Content("ho".into()))?;
                emit(AiChatStreamDelta::Content("la".into()))?;
                Ok(7)
            },
        );
        assert_eq!(result.unwrap(), 7);
        assert_eq!(seen, ["ho", "la"]);
        assert_eq!(wait(async { Ok("lista") }).unwrap(), "lista");
    }
}
