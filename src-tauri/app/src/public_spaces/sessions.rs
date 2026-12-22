//! The Owner's sessions on the wiki sites. They live in the app's data
//! folder (`public-spaces/owner-sessions.json`), so closing or restarting
//! Notia does not sign the Owner out. Only a hash of each token is kept: the
//! file does not open a session by itself. With "Recordarme" a session lasts
//! `REMEMBERED_LIFETIME` and the cookie survives the browser; without it,
//! `SESSION_LIFETIME` and the cookie ends with the browser. The file also
//! keeps the username the Owner asked to remember, per library, to fill the
//! form; never the password, which stays in the browser's password manager.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::host::{AppHandle, Manager};

use super::PublicSpacesState;

/// A session without "Recordarme".
pub(super) const SESSION_LIFETIME: Duration = Duration::from_secs(12 * 60 * 60);
/// A session with "Recordarme".
pub(super) const REMEMBERED_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_SESSIONS: usize = 16;
const TOKEN_HEX_LENGTH: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Session {
    space_id: String,
    /// Milliseconds since the epoch.
    expires_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// By the hash of the token.
    #[serde(default)]
    sessions: HashMap<String, Session>,
    /// The username to fill the form with, by library.
    #[serde(default)]
    usernames: HashMap<String, String>,
}

/// What the state holds: the file, read the first time it is needed.
#[derive(Default)]
pub(crate) struct OwnerSessions {
    stored: Option<Stored>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or(0)
}

fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn file(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_data_dir().ok().map(|directory| directory.join("public-spaces").join("owner-sessions.json"))
}

fn load(app: &AppHandle) -> Stored {
    file(app).and_then(|path| std::fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Written aside and then moved; a failure only costs signing in again
/// after a restart, so it does not stop the session in memory.
fn persist(app: &AppHandle, stored: &Stored) {
    let Some(target) = file(app) else {
        return;
    };
    let Ok(bytes) = serde_json::to_vec(stored) else {
        return;
    };
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = target.with_extension("json.tmp");
    if std::fs::write(&temporary, bytes).is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
    }
    if std::fs::rename(&temporary, &target).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Runs `change` over the stored sessions, without the expired ones, and
/// writes them back when it says so.
fn with_stored<T>(app: &AppHandle, change: impl FnOnce(&mut Stored) -> (T, bool)) -> Option<T> {
    let state = app.state::<PublicSpacesState>();
    let mut guard = state.owner_sessions.lock().ok()?;
    let stored = guard.stored.get_or_insert_with(|| load(app));
    let now = now_ms();
    let before = stored.sessions.len();
    stored.sessions.retain(|_, session| session.expires_at > now);
    let (value, changed) = change(stored);
    if changed || stored.sessions.len() != before {
        persist(app, stored);
    }
    Some(value)
}

/// Opens a session of the space `space_id`; returns its token. `remember`
/// lengthens it and keeps `username` for the library's form (or forgets it).
pub(super) fn open(app: &AppHandle, space_id: &str, library_id: &str, username: &str, remember: bool) -> Option<String> {
    let mut bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let lifetime = if remember { REMEMBERED_LIFETIME } else { SESSION_LIFETIME };
    let session = Session { space_id: space_id.to_string(), expires_at: now_ms() + lifetime.as_millis() as u64 };
    with_stored(app, |stored| {
        if stored.sessions.len() >= MAX_SESSIONS {
            // The session closest to its end gives its place.
            if let Some(oldest) = stored.sessions.iter().min_by_key(|(_, session)| session.expires_at).map(|(hash, _)| hash.clone()) {
                stored.sessions.remove(&oldest);
            }
        }
        stored.sessions.insert(token_hash(&token), session);
        if remember {
            stored.usernames.insert(library_id.to_string(), username.to_string());
        } else {
            stored.usernames.remove(library_id);
        }
        (token.clone(), true)
    })
}

/// Whether `token` is a live session of the space `space_id`.
pub(super) fn is_open(app: &AppHandle, space_id: &str, token: Option<&str>) -> bool {
    let Some(token) = token.filter(|token| token.len() == TOKEN_HEX_LENGTH) else {
        return false;
    };
    let hash = token_hash(token);
    with_stored(app, |stored| (stored.sessions.get(&hash).is_some_and(|session| session.space_id == space_id), false)).unwrap_or(false)
}

pub(super) fn close(app: &AppHandle, token: Option<&str>) {
    if let Some(token) = token {
        let hash = token_hash(token);
        let _ = with_stored(app, |stored| ((), stored.sessions.remove(&hash).is_some()));
    }
}

/// The sessions of spaces that are no longer published end.
pub(super) fn close_outside(app: &AppHandle, space_ids: &[String]) {
    let _ = with_stored(app, |stored| {
        let before = stored.sessions.len();
        stored.sessions.retain(|_, session| space_ids.contains(&session.space_id));
        ((), stored.sessions.len() != before)
    });
}

/// The username the Owner asked to remember for the library `library_id`.
pub(super) fn remembered_username(app: &AppHandle, library_id: &str) -> Option<String> {
    with_stored(app, |stored| (stored.usernames.get(library_id).cloned(), false)).flatten()
}

#[cfg(test)]
pub(super) fn forget_loaded(app: &AppHandle) {
    if let Ok(mut guard) = app.state::<PublicSpacesState>().owner_sessions.lock() {
        guard.stored = None;
    }
}
