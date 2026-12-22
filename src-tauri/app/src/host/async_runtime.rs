//! Process-wide async runtime. The Tauri host hands this same runtime to
//! Tauri, so commands and background work share one pool of threads.

use std::future::Future;
use std::sync::OnceLock;

use tokio::runtime::{Handle, Runtime};
pub use tokio::task::JoinHandle;

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("notia-async")
            .build()
            .expect("failed to start the Notia async runtime")
    })
}

/// Handle of the shared runtime, for hosts that also run async work.
pub fn handle() -> Handle {
    runtime().handle().clone()
}

pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(future)
}

pub fn spawn_blocking<F, T>(task: F) -> JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    runtime().spawn_blocking(task)
}

/// Runs a future to completion on the current thread. Must not be called
/// from inside an async task.
pub fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

/// Runs `tick` after `first` and then every `interval`, on the runtime's
/// blocking pool: a scheduler without a thread of its own sleeping between
/// ticks. A tick that panics is logged and the next one still runs; the
/// next wait starts when a tick ends, so ticks never overlap.
pub fn every<F>(name: &'static str, first: std::time::Duration, interval: std::time::Duration, tick: F)
where
    F: Fn() + Send + Sync + 'static,
{
    let tick = std::sync::Arc::new(tick);
    spawn(async move {
        tokio::time::sleep(first).await;
        loop {
            let run = std::sync::Arc::clone(&tick);
            if spawn_blocking(move || run()).await.is_err() {
                log::error!("[notia:scheduler] a tick of {name} failed");
            }
            tokio::time::sleep(interval).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn a_blocking_task_may_block_on_the_runtime() {
        let value = super::block_on(super::spawn_blocking(|| super::block_on(async { 7 }))).expect("task");
        assert_eq!(value, 7);
    }

    #[test]
    fn a_scheduler_ticks_again_and_survives_a_panic() {
        let ticks = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&ticks);
        let (sender, receiver) = std::sync::mpsc::channel();
        let sender = std::sync::Mutex::new(sender);
        super::every("test", Duration::from_millis(1), Duration::from_millis(5), move || {
            if counted.fetch_add(1, Ordering::SeqCst) == 0 {
                panic!("first tick");
            }
            let _ = sender.lock().map(|sender| sender.send(()));
        });
        for _ in 0..2 {
            receiver.recv_timeout(Duration::from_secs(5)).expect("the scheduler kept ticking after a panic");
        }
    }
}
