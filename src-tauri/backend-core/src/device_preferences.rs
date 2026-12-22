//! Preferences of this device (not of a library): the Task Manager
//! publication server, the local voice models and the SearXNG server of the
//! web search. The adapter stores them in
//! the app data directory; these rules make every stored value valid.

use serde_json::{json, Map, Value};

pub const DEFAULT_PUBLICATION_PORT: u64 = 52_471;
pub const MAX_PUBLICATION_CLIENTS: u64 = 64;
const TTS_VOICES: [&str; 9] = ["vivian", "serena", "uncle_fu", "dylan", "eric", "ryan", "aiden", "ono_anna", "sohee"];
const DEFAULT_GREETING: &str = "Hola, ¿en qué puedo ayudarte?";
const MAX_BOARDS: usize = 200;
/// The first option of each list is the default. The ink strokes of the
/// notes use the pen colors too.
pub const PEN_COLORS: [&str; 6] = ["ink", "teal", "blue", "red", "orange", "yellow"];
const PEN_SIDE_BUTTON: [&str; 3] = ["eraser", "select", "none"];
/// Who searches the web: Ollama with the library's API key (SearXNG when it
/// has none) or always SearXNG.
const WEB_SEARCH_ENGINES: [&str; 2] = ["ollama", "searxng"];
/// SearXNG server of the web search: the one of `docker-projects/searxng`
/// listens on this computer's port 8888.
pub const DEFAULT_SEARXNG_HOST: &str = "localhost";
pub const DEFAULT_SEARXNG_PORT: u64 = 8_888;
const MAX_HOST_CHARS: usize = 253;

fn text(value: &Value, key: &str) -> String {
    value.get(key).and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64).filter(|number| number.is_finite())
}

fn language(value: &Value) -> String {
    let language = text(value, "language").to_lowercase();
    let valid = !language.is_empty() && language.len() <= 16 && language.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if valid { language } else { "es".to_string() }
}

/// Published boards (lowercase, unique), port and client limit.
pub fn normalize_publication(value: &Value) -> Value {
    let mut boards = Vec::<String>::new();
    for name in value.get("publishedBoardNames").and_then(Value::as_array).into_iter().flatten() {
        let name = name.as_str().unwrap_or_default().trim().to_lowercase();
        if !name.is_empty() && name.chars().count() <= 200 && !boards.contains(&name) && boards.len() < MAX_BOARDS {
            boards.push(name);
        }
    }
    let port = value
        .get("port")
        .and_then(Value::as_u64)
        .filter(|port| (1_024..=65_535).contains(port))
        .unwrap_or(DEFAULT_PUBLICATION_PORT);
    let clients = value
        .get("maxClients")
        .and_then(Value::as_u64)
        .filter(|clients| (1..=MAX_PUBLICATION_CLIENTS).contains(clients))
        .unwrap_or(MAX_PUBLICATION_CLIENTS);
    json!({ "publishedBoardNames": boards, "port": port, "maxClients": clients })
}

/// Speech recognition switch and language (Whisper is the only model).
pub fn normalize_asr(value: &Value) -> Value {
    json!({
        "enabled": value.get("enabled").and_then(Value::as_bool) != Some(false),
        "language": language(value),
    })
}

/// Speech synthesis model, voice, speed, pause detection and greeting.
pub fn normalize_tts(value: &Value) -> Value {
    let voice = text(value, "voice").to_lowercase();
    let greeting = text(value, "greeting");
    json!({
        "model": if text(value, "model") == "1.7b" { "1.7b" } else { "0.6b" },
        "device": "cpu",
        "enabled": value.get("enabled").and_then(Value::as_bool) == Some(true),
        "voice": if TTS_VOICES.contains(&voice.as_str()) { voice } else { "serena".to_string() },
        "language": language(value),
        "speed": number(value, "speed").map_or(1.0, |speed| speed.clamp(0.7, 1.8)),
        "pauseDetectionMs": number(value, "pauseDetectionMs").map_or(1_200, |ms| ms.round().clamp(600.0, 4_000.0) as u64),
        "greeting": if greeting.is_empty() { DEFAULT_GREETING.to_string() } else { greeting.chars().take(500).collect() },
    })
}

fn one_of<'a>(value: &Value, key: &str, allowed: &[&'a str]) -> &'a str {
    let chosen = text(value, key).to_ascii_lowercase();
    allowed.iter().copied().find(|option| *option == chosen).unwrap_or(allowed[0])
}

/// Pen settings for handwriting over notes: ink color by name, tip size in
/// px (1 to 16), smoothing and the hardware options. The tool (selector,
/// pen, highlighter, eraser) is chosen in the editor's pen bar and is not
/// kept.
pub fn normalize_pen(value: &Value) -> Value {
    json!({
        "color": one_of(value, "color", &PEN_COLORS),
        "thickness": number(value, "thickness").map_or(4, |thickness| thickness.round().clamp(1.0, 16.0) as u64),
        "smoothing": number(value, "smoothing").map_or(40, |smoothing| smoothing.round().clamp(0.0, 100.0) as u64),
        "pressure": value.get("pressure").and_then(Value::as_bool) != Some(false),
        "palmRejection": value.get("palmRejection").and_then(Value::as_bool) != Some(false),
        "penOnly": value.get("penOnly").and_then(Value::as_bool) == Some(true),
        "sideButton": one_of(value, "sideButton", &PEN_SIDE_BUTTON),
    })
}

/// Every section normalized; missing sections take their defaults. Older
/// versions stored speech recognition under `qwen3Asr`; it is read until the
/// next save writes `speechRecognition`.
pub fn normalize_device_preferences(value: &Value) -> Value {
    let empty = Value::Object(Map::new());
    let section = |key: &str| value.get(key).unwrap_or(&empty).clone();
    let speech_recognition = value.get("speechRecognition").or_else(|| value.get("qwen3Asr")).unwrap_or(&empty);
    json!({
        "taskManagerPublication": normalize_publication(&section("taskManagerPublication")),
        "speechRecognition": normalize_asr(speech_recognition),
        "qwen3Tts": normalize_tts(&section("qwen3Tts")),
        "editorPage": crate::page_setup::normalize_editor_page(&section("editorPage")),
        "pen": normalize_pen(&section("pen")),
        "audioDevices": crate::audio_devices::normalize_audio_devices(&section("audioDevices")),
        "meetingAiContext": crate::meeting_ai::normalize_context_choices(&section("meetingAiContext")),
        "publicSpaces": crate::public_spaces::normalize_public_spaces(&section("publicSpaces")),
        "background": normalize_background(&section("background")),
        "meetingSecondPass": normalize_meeting_second_pass(&section("meetingSecondPass")),
        "webSearch": normalize_web_search(&section("webSearch")),
        "locationSharing": normalize_location_sharing(&section("locationSharing")),
    })
}

/// Web search: `engine` (`ollama`, with the library's API key, while it has
/// one; or `searxng` always) and the SearXNG server: host (a name or an IP, without
/// scheme, port or path), port and whether it is served over https. What
/// the person pasted whole (`http://192.168.1.20:8888/`) is split into its
/// parts; anything else invalid takes the default.
pub fn normalize_web_search(value: &Value) -> Value {
    let raw = text(value, "host");
    let (https_typed, rest) = match raw.split_once("://") {
        Some((scheme, rest)) => (scheme.eq_ignore_ascii_case("https"), rest),
        None => (false, raw.as_str()),
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let (host, typed_port) = split_port(authority);
    let host = host.to_ascii_lowercase();
    let host = if valid_host(&host) { host } else { DEFAULT_SEARXNG_HOST.to_string() };
    let port = value
        .get("port")
        .and_then(Value::as_u64)
        .or(typed_port)
        .filter(|port| (1..=65_535).contains(port))
        .unwrap_or(DEFAULT_SEARXNG_PORT);
    let https = value.get("https").and_then(Value::as_bool).unwrap_or(https_typed);
    let engine = one_of(value, "engine", &WEB_SEARCH_ENGINES);
    json!({ "engine": engine, "host": host, "port": port, "https": https })
}

/// `host` and the port typed after it (`localhost:8888`, `[::1]:8888`).
fn split_port(authority: &str) -> (&str, Option<u64>) {
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') || host.ends_with(']') => (host, Some(port)),
        _ => (authority, None),
    };
    (host, port.and_then(|port| port.parse().ok()))
}

/// A host name, an IPv4 address or an IPv6 address in brackets.
fn valid_host(host: &str) -> bool {
    if let Some(inner) = host.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    !host.is_empty()
        && host.len() <= MAX_HOST_CHARS
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// Whether this device searches the web with its SearXNG server even when
/// the library has an Ollama API key.
pub fn prefers_searxng(section: &Value) -> bool {
    section.get("engine").and_then(Value::as_str) == Some("searxng")
}

/// `scheme://host:port` of the SearXNG server a `webSearch` section names.
pub fn searxng_base_url(section: &Value) -> String {
    let settings = normalize_web_search(section);
    let scheme = if settings["https"] == true { "https" } else { "http" };
    format!("{scheme}://{}:{}", settings["host"].as_str().unwrap_or(DEFAULT_SEARXNG_HOST), settings["port"])
}

/// «Mejorar las reuniones en la computadora» (Android copies): a meeting's
/// audio waits in the library for the computer's final pass. On unless the
/// person turns it off.
fn normalize_meeting_second_pass(value: &Value) -> Value {
    json!({ "onComputer": value.get("onComputer").and_then(Value::as_bool).unwrap_or(true) })
}

/// «Mantener Notia activo en segundo plano» (Android): a foreground service
/// keeps the process, its open databases and the sync alive while the
/// window is closed. Off unless the person turns it on.
/// «Backend en un proceso aparte» (Android, `separateProcess`): the backend
/// runs in its own process and the window is its client. Off by default.
fn normalize_background(value: &Value) -> Value {
    let flag = |key: &str| value.get(key).and_then(Value::as_bool).unwrap_or(false);
    json!({ "keepRunning": flag("keepRunning"), "separateProcess": flag("separateProcess") })
}

/// «Compartir la ubicación de este dispositivo» (Android copies): the phone
/// sends its position to its host. Off unless the person turns it on.
fn normalize_location_sharing(value: &Value) -> Value {
    json!({ "enabled": value.get("enabled").and_then(Value::as_bool) == Some(true) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_values_take_their_defaults() {
        let normalized = normalize_device_preferences(&json!({
            "taskManagerPublication": { "publishedBoardNames": [" Equipo ", "equipo", 3], "port": 80, "maxClients": 500 },
            "qwen3Tts": { "voice": "nadie", "speed": 9, "pauseDetectionMs": 10, "enabled": "si" },
        }));
        assert_eq!(normalized["taskManagerPublication"], json!({ "publishedBoardNames": ["equipo"], "port": 52471, "maxClients": 64 }));
        assert_eq!(normalized["qwen3Tts"]["voice"], "serena");
        assert_eq!(normalized["qwen3Tts"]["speed"], 1.8);
        assert_eq!(normalized["qwen3Tts"]["pauseDetectionMs"], 600);
        assert_eq!(normalized["qwen3Tts"]["enabled"], false);
        assert_eq!(normalized["speechRecognition"], json!({ "enabled": true, "language": "es" }));
    }

    #[test]
    fn editor_page_and_pen_take_valid_values() {
        let normalized = normalize_device_preferences(&json!({
            "editorPage": { "pageMode": true, "format": "legal", "orientation": "landscape" },
            "pen": { "tool": "Marker", "color": "violeta", "thickness": 40, "smoothing": -3, "pressure": false, "penOnly": true, "sideButton": "none" },
        }));
        assert_eq!(
            normalized["editorPage"],
            json!({ "format": "a3", "orientation": "landscape", "margins": "normal", "pageNumbers": true })
        );
        assert_eq!(
            normalized["pen"],
            json!({ "color": "ink", "thickness": 16, "smoothing": 0, "pressure": false, "palmRejection": true, "penOnly": true, "sideButton": "none" })
        );
        assert_eq!(normalize_device_preferences(&Value::Null)["pen"]["thickness"], 4);
    }

    #[test]
    fn the_searxng_server_takes_a_valid_host_and_port() {
        assert_eq!(normalize_device_preferences(&Value::Null)["webSearch"], json!({ "engine": "ollama", "host": "localhost", "port": 8888, "https": false }));
        let typed = |value: Value| normalize_web_search(&value);
        assert_eq!(typed(json!({ "host": " 192.168.1.20 ", "port": 8080 })), json!({ "engine": "ollama", "host": "192.168.1.20", "port": 8080, "https": false }));
        // A whole address is split into its parts; the port field wins.
        assert_eq!(typed(json!({ "host": "https://Buscador.Casa:9443/search?q=x" })), json!({ "engine": "ollama", "host": "buscador.casa", "port": 9443, "https": true }));
        assert_eq!(typed(json!({ "host": "localhost:9000", "port": 8888 }))["port"], 8888);
        assert_eq!(typed(json!({ "host": "[::1]:8888" }))["host"], "[::1]");
        for invalid in ["", "user@host", "host name", "-host", "a..b", "[zz]"] {
            assert_eq!(typed(json!({ "host": invalid }))["host"], "localhost", "{invalid}");
        }
        assert_eq!(typed(json!({ "port": 0 }))["port"], 8888);
        // Ollama searches unless this device chose its own server.
        assert!(!prefers_searxng(&typed(json!({ "engine": "otro" }))) && prefers_searxng(&typed(json!({ "engine": "searxng" }))));
        assert_eq!(typed(json!({ "port": 70000 }))["port"], 8888);
        assert_eq!(searxng_base_url(&json!({ "host": "searx.lan", "port": 80, "https": true })), "https://searx.lan:80");
        assert_eq!(searxng_base_url(&Value::Null), "http://localhost:8888");
    }

    #[test]
    fn speech_recognition_keeps_the_legacy_section_until_saved_again() {
        let legacy = json!({ "qwen3Asr": { "model": "1.7b", "device": "gpu", "enabled": false, "language": "en" } });
        let normalized = normalize_device_preferences(&legacy);
        assert_eq!(normalized["speechRecognition"], json!({ "enabled": false, "language": "en" }));
        assert!(normalized.get("qwen3Asr").is_none());

        let both = json!({ "speechRecognition": { "language": "pt" }, "qwen3Asr": { "language": "en" } });
        assert_eq!(normalize_device_preferences(&both)["speechRecognition"]["language"], "pt");
    }
}
