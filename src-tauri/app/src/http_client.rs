//! HTTP clients for requests to the internet (weather, holidays, AI,
//! Telegram, mail, finance, images).
//!
//! Every client is built from [`client_builder`]. With the `rustls` feature,
//! a plain `reqwest::Client::builder()` checks certificates with
//! `rustls-platform-verifier`, which on Android needs a JNI initialization
//! with the app's `Context`; without it the first HTTPS request aborts the
//! whole process. On Android the clients trust Mozilla's root certificates
//! bundled in the binary instead; Windows, Linux and macOS keep the
//! platform's certificate store.
//!
//! The client of the host (`host_client`) brings its own TLS configuration
//! with the pinned certificate and does not use this builder.

use std::sync::OnceLock;

/// Builder for a client that talks to the internet on every platform.
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    #[cfg(target_os = "android")]
    {
        with_bundled_roots(reqwest::Client::builder())
    }
    #[cfg(not(target_os = "android"))]
    {
        reqwest::Client::builder()
    }
}

/// Trusts only the bundled root certificates, without the platform verifier.
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
fn with_bundled_roots(builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    builder.tls_certs_only(bundled_roots().iter().cloned())
}

#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
fn bundled_roots() -> &'static [reqwest::Certificate] {
    static ROOTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        webpki_root_certs::TLS_SERVER_ROOT_CERTS
            .iter()
            .filter_map(|certificate| reqwest::Certificate::from_der(certificate.as_ref()).ok())
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn bundled_roots_are_all_loaded() {
        assert_eq!(bundled_roots().len(), webpki_root_certs::TLS_SERVER_ROOT_CERTS.len());
        assert!(!bundled_roots().is_empty());
    }

    #[test]
    fn the_android_client_builds_without_the_platform_verifier() {
        assert!(with_bundled_roots(reqwest::Client::builder()).build().is_ok());
        assert!(client_builder().build().is_ok());
    }

    /// Needs internet: `cargo test --lib http_client -- --ignored`.
    #[test]
    #[ignore]
    fn the_bundled_roots_complete_a_real_https_request() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let client = with_bundled_roots(reqwest::Client::builder()).build().expect("client");
        let response = runtime.block_on(client.get("https://api.open-meteo.com/v1/forecast?latitude=0&longitude=0").send());
        assert!(response.is_ok(), "{response:?}");
    }

    /// `Client::builder()` or `Client::new()` as its own name, not the end
    /// of another type such as `HttpClient::new()`.
    fn builds_a_reqwest_client(line: &str) -> bool {
        ["Client::builder()", "Client::new()"].iter().any(|call| {
            line.match_indices(call).any(|(start, _)| {
                !line[..start].chars().next_back().is_some_and(|before| before.is_alphanumeric() || before == '_')
            })
        })
    }

    #[test]
    fn detects_only_reqwest_client_constructors() {
        assert!(builds_a_reqwest_client("let c = reqwest::Client::builder()"));
        assert!(builds_a_reqwest_client("Client::new()"));
        assert!(!builds_a_reqwest_client("HttpClient::new()"));
        assert!(!builds_a_reqwest_client("crate::http_client::client_builder()"));
    }

    /// A direct `Client::builder()` crashes Notia on Android: every client
    /// for the internet goes through `client_builder`.
    #[test]
    fn no_client_is_built_outside_the_shared_builder() {
        fn visit(dir: &Path, found: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).expect("source folder") {
                let path = entry.expect("source entry").path();
                if path.is_dir() {
                    visit(&path, found);
                    continue;
                }
                if path.extension().and_then(|extension| extension.to_str()) != Some("rs") {
                    continue;
                }
                let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
                // This module wraps it; the host's client pins its own TLS.
                if name == "http_client.rs" || name == "host_client.rs" {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("source file");
                for (index, line) in text.lines().enumerate() {
                    if builds_a_reqwest_client(line) {
                        found.push(format!("{}:{}", path.display(), index + 1));
                    }
                }
            }
        }
        let mut found = Vec::new();
        visit(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut found);
        assert!(found.is_empty(), "clientes HTTP fuera de http_client::client_builder: {found:?}");
    }
}
