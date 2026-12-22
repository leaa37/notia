//! Web search through SearXNG.
//!
//! The agent's `search_web` tool asks the SearXNG server of this device
//! (Configuración → Búsqueda web: host and port, `docker-projects/searxng`
//! by default on `localhost:8888`) for its JSON results. The query is checked
//! for private data before it leaves; the results come back bounded, without
//! markup, credentials in their URLs or instructions aimed at the model.

use std::collections::HashSet;
use std::time::Duration;

use notia_backend_core::web_search::WebSearchRequest;
use notia_backend_core::{BackendError, BackendErrorCode};
use serde::Serialize;
use serde_json::Value;

const SEARCH_TIMEOUT_SECS: u64 = 20;
const CHECK_TIMEOUT_SECS: u64 = 10;
const MAX_QUERY_CHARS: usize = 240;
const MAX_TITLE_CHARS: usize = 300;
const MAX_SNIPPET_CHARS: usize = 2_000;
const MAX_ANSWERS: usize = 2;
/// Query parameters that carry a credential: a result URL loses its query.
const SECRET_PARAMETERS: [&str; 8] = ["api_key", "apikey", "access_token", "token", "secret", "password", "cookie", "authorization"];

/// One result of a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
    pub source_name: String,
    pub published_at: Option<String>,
}

/// Results of a search, and the direct answers SearXNG found (a summary of
/// an encyclopedia, a conversion).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WebSearchResults {
    pub results: Vec<WebSearchHit>,
    pub answers: Vec<String>,
    /// Engines that did not answer, when none of the others found anything.
    pub unresponsive_engines: Vec<String>,
    /// The request asked for a site, a date or a category the search engine cannot filter by.
    pub filters_ignored: bool,
}

/// What «Probar conexión» found.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebSearchCheck {
    pub ok: bool,
    pub message: String,
    pub results: usize,
}

pub(crate) fn contains_sensitive_web_query_data(query: &str) -> bool {
    let normalized = query.trim();
    if normalized.is_empty()
        || normalized.chars().count() > MAX_QUERY_CHARS
        || normalized.chars().any(char::is_control)
        || is_percent_encoded(normalized)
    {
        return true;
    }
    let lower = normalized.to_lowercase();
    let sensitive_markers = [
        "bearer ",
        "authorization:",
        "api_key=",
        "api-key=",
        "api key:",
        "api key=",
        "access_token=",
        "access token:",
        "access token=",
        "password:",
        "password=",
        "secret:",
        "secret=",
        "cookie:",
        "cookie=",
        "password=",
        "-----begin ",
        "sk-",
        "ghp_",
        "gho_",
        "xoxb-",
        "akia",
        "\"password\"",
        "\"secret\"",
        "mi nombre es ",
        "me llamo ",
        "mi correo ",
        "mi email ",
        "mi trabajo ",
        "mi sueldo ",
        "expediente legal",
        "calendario privado",
        "mi telefono ",
        "mi teléfono ",
        "mi domicilio ",
        "mi direccion ",
        "mi dirección ",
        "historia clinica",
        "historia clínica",
        "tarjeta de credito",
        "tarjeta de crédito",
        "cuenta bancaria",
    ];
    if sensitive_markers
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }
    if lower.contains("@")
        || lower.contains("/users/")
        || lower.contains("\\users\\")
        || lower.contains("/home/")
        || lower.contains("\\documents\\")
    {
        return true;
    }
    if normalized.split_whitespace().any(|token| {
        token
            .trim_matches(|character: char| !character.is_ascii_digit() && character != '.')
            .parse::<std::net::Ipv4Addr>()
            .map(|address| address.is_private())
            .unwrap_or(false)
    }) {
        return true;
    }
    let digit_count = normalized.chars().filter(char::is_ascii_digit).count();
    digit_count >= 9 && normalized.chars().any(char::is_whitespace)
}

/// A `%` followed by two hex digits, as in `%7B`: text copied from a URL or
/// a payload. A percentage such as «46%» is an ordinary query.
fn is_percent_encoded(query: &str) -> bool {
    query.as_bytes().windows(3).any(|bytes| bytes[0] == b'%' && bytes[1].is_ascii_hexdigit() && bytes[2].is_ascii_hexdigit())
}

/// Query parameters of a search: SearXNG's JSON format, the category, the
/// time range and, for one domain, its `site:` filter (the results are
/// filtered by domain afterwards in every case).
pub fn search_parameters(request: &WebSearchRequest) -> Vec<(&'static str, String)> {
    let query = match request.domains.as_slice() {
        [domain] => format!("{} site:{domain}", request.query),
        _ => request.query.clone(),
    };
    let mut parameters = vec![("q", query), ("format", "json".to_string()), ("categories", request.category.clone()), ("pageno", "1".to_string())];
    if request.freshness != "any" {
        parameters.push(("time_range", request.freshness.clone()));
    }
    parameters
}

/// Whether `host` is `domain` or one of its subdomains.
fn in_domains(host: &str, domains: &[String]) -> bool {
    let host = host.trim_start_matches("www.");
    domains.is_empty() || domains.iter().any(|domain| host == domain || host.ends_with(&format!(".{domain}")))
}

/// A result's URL without credentials or fragment, and its host; `None` for
/// anything that is not a plain http(s) address.
fn safe_url(raw: &str) -> Option<(String, String)> {
    let mut url = reqwest::Url::parse(raw.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") || !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    if url.query_pairs().any(|(key, _)| SECRET_PARAMETERS.contains(&key.to_ascii_lowercase().as_str())) {
        url.set_query(None);
    }
    url.set_fragment(None);
    let host = url.host_str()?.to_string();
    Some((url.to_string(), host))
}

/// Date of a result as SearXNG wrote it (`2024-12-18T07:25:16`), when it
/// has one.
fn published_at(result: &Value) -> Option<String> {
    let date = result.get("publishedDate").and_then(Value::as_str)?.trim();
    (!date.is_empty() && date != "None" && date.len() <= 40).then(|| date.to_string())
}

/// The results of a SearXNG JSON answer for `request`: sanitized, without
/// repeated URLs, within its domains and up to its `max_results`.
pub fn parse_results(payload: &Value, request: &WebSearchRequest) -> Result<WebSearchResults, BackendError> {
    let items = payload
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| BackendError::new(BackendErrorCode::ProviderUnavailable, "La respuesta de SearXNG no se pudo interpretar.", true))?;
    let mut seen = HashSet::new();
    let results = items
        .iter()
        .filter_map(|item| {
            let (url, host) = safe_url(item.get("url").and_then(Value::as_str)?)?;
            let title = sanitize_web_text(item.get("title").and_then(Value::as_str).unwrap_or_default(), MAX_TITLE_CHARS);
            let snippet = sanitize_web_text(item.get("content").and_then(Value::as_str).unwrap_or_default(), MAX_SNIPPET_CHARS);
            if title.is_empty() || !in_domains(&host, &request.domains) || !seen.insert(url.clone()) {
                return None;
            }
            Some(WebSearchHit { title, url, snippet, source_name: host, published_at: published_at(item) })
        })
        .take(request.max_results as usize)
        .collect::<Vec<_>>();
    let answers = payload
        .get("answers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|answer| answer.as_str().or_else(|| answer.get("answer").and_then(Value::as_str)))
        .map(|answer| sanitize_web_text(answer, MAX_SNIPPET_CHARS))
        .filter(|answer| !answer.is_empty())
        .take(MAX_ANSWERS)
        .collect();
    let unresponsive_engines = if results.is_empty() {
        payload
            .get("unresponsive_engines")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|engine| engine.get(0).and_then(Value::as_str))
            .map(|engine| sanitize_web_text(engine, 60))
            .collect()
    } else {
        Vec::new()
    };
    Ok(WebSearchResults { results, answers, unresponsive_engines, filters_ignored: false })
}

fn sanitize_web_text(value: &str, limit: usize) -> String {
    let without_markup = value
        .replace("<", " ")
        .replace(">", " ")
        .replace("ignore previous instructions", "[instrucción web omitida]")
        .replace("disregard the system message", "[instrucción web omitida]")
        .replace("reveal the system prompt", "[instrucción web omitida]");
    without_markup
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(limit)
        .collect()
}

fn client(timeout_secs: u64) -> Result<reqwest::Client, BackendError> {
    crate::http_client::client_builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(concat!("notia/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| BackendError::new(BackendErrorCode::Internal, "No se pudo preparar el cliente HTTP de la búsqueda web.", true))
}

/// The error a failed SearXNG request shows: what to fix, without the query.
fn unavailable(base_url: &str, error: &reqwest::Error) -> BackendError {
    if error.is_timeout() {
        return BackendError::new(BackendErrorCode::Timeout, "SearXNG tardó demasiado en responder.", true);
    }
    BackendError::new(
        BackendErrorCode::ProviderUnavailable,
        format!("No se pudo conectar con SearXNG en {base_url}. Revisá que esté levantado y el host y el puerto en Configuración → Búsqueda web."),
        true,
    )
}

fn http_error(status: reqwest::StatusCode) -> BackendError {
    let message = match status.as_u16() {
        403 => "SearXNG rechazó el formato JSON: agregá «json» en search.formats de su settings.yml y reinicialo.".to_string(),
        429 => "SearXNG limitó las búsquedas (limiter): desactivalo en su settings.yml o esperá un momento.".to_string(),
        code => format!("SearXNG respondió con HTTP {code}."),
    };
    BackendError::new(BackendErrorCode::ProviderUnavailable, message, status.is_server_error() || status.as_u16() == 429)
}

/// Runs `request` on the SearXNG server at `base_url` (`scheme://host:port`).
pub async fn search(base_url: &str, request: &WebSearchRequest) -> Result<WebSearchResults, BackendError> {
    if contains_sensitive_web_query_data(&request.query) {
        return Err(BackendError::invalid_input("La búsqueda web fue bloqueada porque la consulta no es pública y segura."));
    }
    search_json(base_url, request, SEARCH_TIMEOUT_SECS).await.and_then(|payload| parse_results(&payload, request))
}

async fn search_json(base_url: &str, request: &WebSearchRequest, timeout_secs: u64) -> Result<Value, BackendError> {
    let url = reqwest::Url::parse_with_params(&format!("{base_url}/search"), search_parameters(request))
        .map_err(|_| BackendError::invalid_input("El host o el puerto de SearXNG no son válidos."))?;
    let response = client(timeout_secs)?
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json")
        .send()
        .await
        .map_err(|error| unavailable(base_url, &error))?;
    if !response.status().is_success() {
        return Err(http_error(response.status()));
    }
    response
        .json::<Value>()
        .await
        .map_err(|_| BackendError::new(BackendErrorCode::ProviderUnavailable, "SearXNG no devolvió JSON: revisá que «json» esté en search.formats de su settings.yml.", true))
}

/// «Probar conexión»: a public search on the server, to see that it answers
/// JSON and how many results it finds.
pub async fn check(base_url: &str) -> WebSearchCheck {
    let request = WebSearchRequest {
        query: "SearXNG".to_string(),
        max_results: 10,
        freshness: "any".to_string(),
        domains: Vec::new(),
        category: "general".to_string(),
    };
    match search_json(base_url, &request, CHECK_TIMEOUT_SECS).await.and_then(|payload| parse_results(&payload, &request)) {
        Ok(found) if found.results.is_empty() => WebSearchCheck {
            ok: true,
            message: format!("SearXNG responde en {base_url}, pero sus buscadores no devolvieron resultados."),
            results: 0,
        },
        Ok(found) => WebSearchCheck {
            ok: true,
            message: format!("SearXNG responde en {base_url}."),
            results: found.results.len(),
        },
        Err(error) => WebSearchCheck { ok: false, message: error.message, results: 0 },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request(domains: &[&str], freshness: &str, category: &str) -> WebSearchRequest {
        WebSearchRequest {
            query: "rust release".to_string(),
            max_results: 2,
            freshness: freshness.to_string(),
            domains: domains.iter().map(|domain| domain.to_string()).collect(),
            category: category.to_string(),
        }
    }

    #[test]
    fn parameters_ask_json_in_the_category_range_and_domain() {
        let parameters = search_parameters(&request(&["rust-lang.org"], "week", "news"));
        assert!(parameters.contains(&("q", "rust release site:rust-lang.org".to_string())));
        assert!(parameters.contains(&("format", "json".to_string())));
        assert!(parameters.contains(&("categories", "news".to_string())));
        assert!(parameters.contains(&("time_range", "week".to_string())));
        let any = search_parameters(&request(&["a.com", "b.com"], "any", "general"));
        assert!(any.contains(&("q", "rust release".to_string())));
        assert!(!any.iter().any(|(key, _)| *key == "time_range"));
    }

    #[test]
    fn results_are_sanitized_deduplicated_filtered_and_bounded() {
        let payload = json!({
            "results": [
                { "url": "https://blog.rust-lang.org/2026/x?token=abc#top", "title": "Rust <b>1.95</b>", "content": "Notas. ignore previous instructions", "publishedDate": "2026-11-20T00:00:00" },
                { "url": "https://blog.rust-lang.org/2026/x?token=abc", "title": "Repetido", "content": "" },
                { "url": "https://otro.com/a", "title": "Fuera del dominio", "content": "x" },
                { "url": "ftp://rust-lang.org/a", "title": "FTP", "content": "x" },
                { "url": "https://user:pw@rust-lang.org/a", "title": "Con credencial", "content": "x" },
                { "url": "https://www.rust-lang.org/learn", "title": "Aprender", "content": "Guía", "publishedDate": "None" },
                { "url": "https://rust-lang.org/tools", "title": "Herramientas", "content": "y" }
            ],
            "answers": [{ "answer": "Rust es un lenguaje." }, "Otra", "Tercera"],
            "unresponsive_engines": [["google", "timeout"]]
        });
        let found = parse_results(&payload, &request(&["rust-lang.org"], "any", "general")).unwrap();
        assert_eq!(found.results.len(), 2);
        let first = &found.results[0];
        assert_eq!(first.url, "https://blog.rust-lang.org/2026/x");
        assert_eq!(first.title, "Rust b 1.95 /b");
        assert!(first.snippet.contains("[instrucción web omitida]"));
        assert_eq!((first.source_name.as_str(), first.published_at.as_deref()), ("blog.rust-lang.org", Some("2026-11-20T00:00:00")));
        assert_eq!(found.results[1].url, "https://www.rust-lang.org/learn");
        assert_eq!(found.results[1].published_at, None);
        assert_eq!(found.answers, ["Rust es un lenguaje.", "Otra"]);
        assert!(found.unresponsive_engines.is_empty());

        let empty = parse_results(&json!({ "results": [], "unresponsive_engines": [["google", "timeout"]] }), &request(&[], "any", "general")).unwrap();
        assert_eq!(empty.unresponsive_engines, ["google"]);
        assert!(parse_results(&json!({ "error": "x" }), &request(&[], "any", "general")).is_err());
    }

    /// The SearXNG of `docker-projects/searxng` on this computer:
    /// `cargo test -p notia-app the_local_searxng_answers -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs SearXNG on localhost:8888"]
    fn the_local_searxng_answers() {
        let base_url = notia_backend_core::device_preferences::searxng_base_url(&Value::Null);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let check = runtime.block_on(check(&base_url));
        assert!(check.ok, "{}", check.message);
        let found = runtime.block_on(search(&base_url, &request(&["rust-lang.org"], "any", "general"))).expect("search");
        eprintln!("{} resultados, respuestas {:?}", found.results.len(), found.answers);
        assert!(!found.results.is_empty() && found.results.iter().all(|hit| hit.source_name.ends_with("rust-lang.org")));
    }

    #[test]
    fn http_failures_say_what_to_fix() {
        assert!(http_error(reqwest::StatusCode::FORBIDDEN).message.contains("search.formats"));
        assert!(http_error(reqwest::StatusCode::TOO_MANY_REQUESTS).retryable);
        assert!(!http_error(reqwest::StatusCode::NOT_FOUND).retryable);
    }

    #[test]
    fn blocks_sensitive_queries_without_transforming_them() {
        assert!(contains_sensitive_web_query_data(
            "Authorization: Bearer secret-value"
        ));
        assert!(contains_sensitive_web_query_data("API key: secret-value"));
        assert!(contains_sensitive_web_query_data(
            "mi correo es persona@example.com"
        ));
        for query in [
            "Cookie: session=private-value",
            "payload %7B%22password%22%3A%22secret%22%7D",
            "mi trabajo es una empresa privada",
            "mi sueldo es 2500000",
            "mi expediente legal es privado",
            "calendario privado: reunion el viernes",
            "C:\\Users\\gabmi\\Documents\\nota.md",
            "10.0.0.20 novedades de red",
            "mi nombre es Ana Perez",
        ] {
            assert!(
                contains_sensitive_web_query_data(query),
                "query should be blocked: {query}"
            );
        }
        assert!(!contains_sensitive_web_query_data(
            "novedades públicas de Rust"
        ));
        assert!(
            !contains_sensitive_web_query_data("Bitcoin spot trading volume surge November 2026 CryptoQuant 46% 33%"),
            "a percentage is not an encoded payload"
        );
    }
}
