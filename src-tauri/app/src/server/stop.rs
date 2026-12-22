//! Servers that wait in a blocking `accept` instead of asking every 100 ms
//! whether a connection came. Stopping one marks it and connects to its own
//! port, so the waiting `accept` returns and the loop sees the mark.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Pause after a failed `accept` (no descriptors left, for example), so a
/// persistent failure never spins. Normal waits never sleep.
const ACCEPT_ERROR_PAUSE: Duration = Duration::from_millis(50);

#[derive(Default)]
struct Inner {
    stopped: AtomicBool,
    /// Where the loop listens, to wake it.
    address: Mutex<Option<SocketAddr>>,
}

/// The stop of a server; cheap to clone, every clone stops the same one.
#[derive(Clone, Default)]
pub(crate) struct StopSignal(Arc<Inner>);

impl StopSignal {
    pub(crate) fn is_stopped(&self) -> bool {
        self.0.stopped.load(Ordering::SeqCst)
    }

    /// Marks the server stopped and wakes its `accept`.
    pub(crate) fn stop(&self) {
        self.0.stopped.store(true, Ordering::SeqCst);
        let address = *self.0.address.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(address) = address {
            let _ = TcpStream::connect_timeout(&reachable(address), Duration::from_millis(500));
        }
    }
}

/// The address a local connection reaches for a listener bound to `address`.
fn reachable(address: SocketAddr) -> SocketAddr {
    let ip = match address.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(ip) if ip.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    SocketAddr::new(ip, address.port())
}

/// Hands each connection to `serve` until `stop` is stopped. The thread
/// sleeps in `accept` meanwhile: no periodic wake-ups.
pub(crate) fn accept_until(listener: &TcpListener, stop: &StopSignal, mut serve: impl FnMut(TcpStream)) {
    let _ = listener.set_nonblocking(false);
    if let Ok(address) = listener.local_addr() {
        *stop.0.address.lock().unwrap_or_else(|error| error.into_inner()) = Some(address);
    }
    while !stop.is_stopped() {
        match listener.accept() {
            // The connection that woke a stopped loop is not served.
            Ok(_) if stop.is_stopped() => break,
            Ok((stream, _)) => serve(stream),
            Err(_) if stop.is_stopped() => break,
            Err(_) => std::thread::sleep(ACCEPT_ERROR_PAUSE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_wakes_the_waiting_accept_and_no_connection_is_served_after_it() {
        let listener = TcpListener::bind("0.0.0.0:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        let stop = StopSignal::default();
        let served = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let loop_stop = stop.clone();
        let counted = Arc::clone(&served);
        let thread = std::thread::spawn(move || accept_until(&listener, &loop_stop, |_| {
            counted.fetch_add(1, Ordering::SeqCst);
        }));
        let mut connected = None;
        for _ in 0..50 {
            connected = TcpStream::connect(("127.0.0.1", port)).ok();
            if connected.is_some() {
                break;
            }
            std::thread::yield_now();
        }
        assert!(connected.is_some());
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while served.load(Ordering::SeqCst) == 0 && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert_eq!(served.load(Ordering::SeqCst), 1);
        let started = std::time::Instant::now();
        stop.stop();
        thread.join().expect("loop");
        assert!(started.elapsed() < Duration::from_secs(2), "the stop woke the accept");
        assert_eq!(served.load(Ordering::SeqCst), 1, "the wake-up is not served");
    }
}
