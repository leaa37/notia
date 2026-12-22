//! Lanes that run the commands of the interface off the WebView's thread.
//!
//! Each lane is a queue with its own thread: the commands of one lane run in
//! the order they arrived (notes, recording chunks and Finanzas edits rely
//! on it), and the commands of different lanes run at the same time, so a
//! slow listing of the library never holds a Gimnasio or Agenda read. A lane
//! with nothing to do for a while lets its thread end; the next command
//! starts another one.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A job of a lane.
pub type Job = Box<dyn FnOnce() + Send>;

/// How long a lane's thread waits for another command before ending.
const IDLE: Duration = Duration::from_secs(30);

/// A command slower than this is written in the log with its name and lane,
/// never its arguments, to find what stalls the interface on a phone.
pub const SLOW_COMMAND: Duration = Duration::from_millis(1500);

struct Lane {
    sender: Sender<Job>,
    generation: u64,
}

#[derive(Default)]
struct Lanes {
    open: HashMap<&'static str, Lane>,
    next_generation: u64,
}

fn lanes() -> &'static Mutex<Lanes> {
    static LANES: OnceLock<Mutex<Lanes>> = OnceLock::new();
    LANES.get_or_init(Default::default)
}

/// Runs `job` on `lane`, after the jobs that lane already holds. Without a
/// thread (the system refused one) the job runs on the calling thread.
pub fn run(lane: &'static str, job: impl FnOnce() + Send + 'static) {
    let job: Job = Box::new(job);
    let Ok(mut guard) = lanes().lock() else {
        job();
        return;
    };
    let job = match guard.open.get(lane) {
        Some(open) => match open.sender.send(job) {
            Ok(()) => return,
            // Its thread ended: start another one below.
            Err(error) => error.0,
        },
        None => job,
    };
    let (sender, receiver) = mpsc::channel::<Job>();
    guard.next_generation += 1;
    let generation = guard.next_generation;
    let spawned = std::thread::Builder::new()
        .name(format!("notia-cmd-{lane}"))
        .spawn(move || serve(lane, generation, receiver));
    if spawned.is_err() {
        drop(guard);
        log::error!("[notia:host] the thread of the lane {lane} did not start");
        job();
        return;
    }
    // The receiver is alive: the thread just started.
    let _ = sender.send(job);
    guard.open.insert(lane, Lane { sender, generation });
}

fn serve(lane: &'static str, generation: u64, receiver: Receiver<Job>) {
    loop {
        match receiver.recv_timeout(IDLE) {
            Ok(job) => job(),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                // Senders hold the lock while they send: under it, an empty
                // queue stays empty until the lane is gone.
                let Ok(mut guard) = lanes().lock() else { return };
                match receiver.try_recv() {
                    Ok(job) => {
                        drop(guard);
                        job();
                    }
                    Err(_) => {
                        if guard.open.get(lane).is_some_and(|open| open.generation == generation) {
                            guard.open.remove(lane);
                        }
                        return;
                    }
                }
            }
        }
    }
}

/// Times `job` and writes it in the log when it is slow. Only the command's
/// name and lane are written: never its arguments, paths or content.
pub fn timed<T>(command: &str, lane: &str, job: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = job();
    let elapsed = started.elapsed();
    if elapsed >= SLOW_COMMAND {
        log::warn!("[notia:perf] command {command} took {} ms on lane {lane}", elapsed.as_millis());
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::sync::{Arc, Barrier};

    #[test]
    fn a_lane_keeps_the_order_of_its_commands() {
        let (sender, receiver) = channel();
        for index in 0..50 {
            let sender = sender.clone();
            run("test-order", move || {
                sender.send(index).unwrap();
            });
        }
        let received: Vec<i32> = (0..50).map(|_| receiver.recv_timeout(Duration::from_secs(5)).unwrap()).collect();
        assert_eq!(received, (0..50).collect::<Vec<_>>());
    }

    #[test]
    fn a_slow_lane_does_not_hold_another_one() {
        let gate = Arc::new(Barrier::new(2));
        let (sender, receiver) = channel();
        {
            let gate = gate.clone();
            // Waits until the other lane ran: with one thread it never would.
            run("test-slow", move || {
                gate.wait();
            });
        }
        run("test-fast", move || {
            sender.send(()).unwrap();
            gate.wait();
        });
        receiver.recv_timeout(Duration::from_secs(5)).expect("the fast lane ran while the slow one waited");
    }

    #[test]
    fn a_panicking_job_leaves_its_lane_working() {
        run("test-panic", || {
            let _ = std::panic::catch_unwind(|| panic!("boom"));
        });
        let (sender, receiver) = channel();
        run("test-panic", move || sender.send(1).unwrap());
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)).unwrap(), 1);
    }
}
