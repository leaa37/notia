//! HTTPS + WebSocket server of Notia for desktop hosts (Windows and Linux):
//! request handling, certificate, network addresses and rate limits shared
//! by the Task Manager publication and the headless mode.
//!
//! On Android only the part that serves the window from the backend's own
//! process is used (`android_process`, `daemon::serve_with`, `api` with the
//! token); the rest of the Host mode builds but never runs there.
#![cfg_attr(target_os = "android", allow(dead_code, unused_imports, unused_variables))]

pub mod android_process;
pub(crate) mod api;
mod assets;
pub mod daemon;
pub(crate) mod daemon_dialogs;
pub(crate) mod events;
#[cfg(not(target_os = "android"))]
pub mod headless;
pub(crate) mod http;
pub(crate) mod network;
mod owner;
pub(crate) mod rate;
pub(crate) mod stop;
pub(crate) mod tls;

/// Hub every event of the application reaches, for the clients of the
/// Host mode and the headless server (see `events::TeeEvents`).
pub(crate) struct SharedEventHub(pub(crate) std::sync::Arc<events::EventHub>);
