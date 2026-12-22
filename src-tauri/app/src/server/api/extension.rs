//! What Notia's Chrome extensions (`chrome-ext/`) share on the Host mode
//! server. They are used on this computer or on another of the same local
//! network (the same Wi-Fi), so they do not sign in: the network is the
//! boundary. Every request of theirs must
//! - reach a Host mode server,
//! - be a `POST`,
//! - come from an extension page (`Origin: chrome-extension://…`, which no
//!   web page can send), and
//! - come from this computer or a private address of the local network
//!   (`network::is_local_network`); a public address is refused even when a
//!   router forwards the port.
//!
//! Each address has its own rate window.

use std::net::IpAddr;

use super::super::network::is_local_network;
use super::{error_body, too_many_attempts, ApiServer, ServerKind};

/// Requests an address may send per minute: a batch of speech every second
/// or so, and the fills and offers of the pages being opened.
const REQUESTS_PER_MINUTE: usize = 600;

fn origin_is_extension(request: &[u8]) -> bool {
    super::super::http::request_header_value(request, "origin").is_some_and(|origin| {
        origin
            .strip_prefix("chrome-extension://")
            .is_some_and(|id| !id.is_empty() && id.chars().all(|character| character.is_ascii_lowercase()))
    })
}

/// Whether `peer` (the connection's IP as text) is this computer or a device
/// of its local network.
pub(super) fn peer_is_local(peer: &str) -> bool {
    peer.parse::<IpAddr>().is_ok_and(is_local_network)
}

/// `Err` with the answer when the request is not one of an extension of the
/// local network; `scope` separates the rate window of each extension.
pub(super) fn admit(request: &[u8], method: &str, server: &ApiServer, peer: &str, scope: &str) -> Result<(), Vec<u8>> {
    if server.kind != ServerKind::Host {
        return Err(error_body("404 Not Found", "No existe."));
    }
    if method != "POST" {
        return Err(error_body("405 Method Not Allowed", "Método no permitido."));
    }
    if !peer_is_local(peer) {
        return Err(error_body("403 Forbidden", "Solo desde esta computadora o desde la misma red local."));
    }
    if !origin_is_extension(request) {
        return Err(error_body("403 Forbidden", "Origen no autorizado."));
    }
    if !server.allow(format!("{scope}:{peer}"), REQUESTS_PER_MINUTE) {
        return Err(too_many_attempts());
    }
    Ok(())
}
