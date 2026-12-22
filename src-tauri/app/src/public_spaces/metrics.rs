//! Where the metrics of each wiki's readers live: one JSON file per space in
//! the app's data folder (`public-spaces/metrics/<hash>.json`), read the
//! first time it is needed and kept in memory. A reading is written at most
//! every `WRITE_INTERVAL`, so a reader who opens many pages does not write
//! the disk each time; the Owner's look at the metrics writes what waited.
//! The rules are in `backend-core::public_spaces::metrics`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::backend::public_spaces::metrics::{Reading, SpaceMetrics};
use crate::backend::BackendError;
use crate::host::{AppHandle, Manager};

use super::PublicSpacesState;

const WRITE_INTERVAL: Duration = Duration::from_secs(5);

/// A space's metrics in memory, and whether the file is behind them.
#[derive(Default)]
pub(crate) struct LoadedMetrics {
    metrics: SpaceMetrics,
    written_at: Option<Instant>,
    unwritten: bool,
}

/// The metrics of every space read so far, by space id.
pub(crate) type MetricsCache = HashMap<String, LoadedMetrics>;

pub(super) fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as i64).unwrap_or(0)
}

fn file(app: &AppHandle, space_id: &str) -> Option<PathBuf> {
    let digest = Sha256::digest(space_id.as_bytes());
    let name: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    app.path().app_data_dir().ok().map(|directory| directory.join("public-spaces").join("metrics").join(format!("{name}.json")))
}

fn load(app: &AppHandle, space_id: &str) -> SpaceMetrics {
    file(app, space_id).and_then(|path| std::fs::read(path).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Written aside and then moved. A failure keeps the reading in memory for
/// the next write; metrics never stop the site.
fn persist(app: &AppHandle, space_id: &str, loaded: &mut LoadedMetrics) {
    loaded.written_at = Some(Instant::now());
    let (Some(target), Ok(bytes)) = (file(app, space_id), serde_json::to_vec(&loaded.metrics)) else {
        return;
    };
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = target.with_extension("json.tmp");
    if std::fs::write(&temporary, bytes).is_err() {
        log::warn!("[notia:public-spaces] the readers' metrics could not be written");
        return;
    }
    if std::fs::rename(&temporary, &target).is_err() {
        let _ = std::fs::remove_file(&temporary);
        log::warn!("[notia:public-spaces] the readers' metrics could not be written");
        return;
    }
    loaded.unwritten = false;
}

/// Runs `change` over the metrics of `space_id`, read from disk the first
/// time.
fn with_loaded<T>(app: &AppHandle, space_id: &str, change: impl FnOnce(&mut LoadedMetrics) -> T) -> Option<T> {
    let state = app.state::<PublicSpacesState>();
    let mut cache = state.metrics.lock().ok()?;
    let loaded = cache.entry(space_id.to_string()).or_insert_with(|| LoadedMetrics { metrics: load(app, space_id), ..LoadedMetrics::default() });
    Some(change(loaded))
}

/// Counts a reader's reading of the space `space_id`.
pub(super) fn record(app: &AppHandle, space_id: &str, reading: Reading<'_>) -> Result<(), &'static str> {
    with_loaded(app, space_id, |loaded| {
        loaded.metrics.record(reading)?;
        loaded.unwritten = true;
        if loaded.written_at.is_none_or(|written| written.elapsed() >= WRITE_INTERVAL) {
            persist(app, space_id, loaded);
        }
        Ok(())
    })
    .unwrap_or(Ok(()))
}

/// The metrics of the space `space_id` over its `published` pages, with
/// the readers whose tag or note holds `query`.
pub(super) fn view(app: &AppHandle, space_id: &str, published: &[String], query: &str) -> Value {
    with_loaded(app, space_id, |loaded| {
        if loaded.unwritten {
            persist(app, space_id, loaded);
        }
        loaded.metrics.view(published, query)
    })
    .unwrap_or_else(|| SpaceMetrics::default().view(published, query))
}

/// The Owner's note of the reader `id`, written at once.
pub(super) fn set_note(app: &AppHandle, space_id: &str, id: &str, note: &str) -> Result<(), BackendError> {
    with_loaded(app, space_id, |loaded| {
        loaded.metrics.set_note(id, note).map_err(BackendError::invalid_input)?;
        loaded.unwritten = true;
        persist(app, space_id, loaded);
        if loaded.unwritten {
            return Err(BackendError::new(crate::backend::BackendErrorCode::Storage, "No se pudo guardar la nota.", true));
        }
        Ok(())
    })
    .unwrap_or_else(|| Err(BackendError::new(crate::backend::BackendErrorCode::Storage, "No se pudo guardar la nota.", true)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_metrics_outlive_the_app() {
        let (app, _space, folder) = super::super::owner::tests::setup();
        let reading = |visitor: &'static str, at: i64| Reading { visitor, time_zone: Some("America/Argentina/Cordoba"), user_agent: None, touch: false, page: Some("Wiki/uno.md"), at };
        record(&app, "wiki", reading("0123456789abcdef0123", 0)).expect("recorded");
        // The second reading waits in memory; looking at the metrics writes it.
        record(&app, "wiki", reading("fedcba98765432100123", 1)).expect("recorded");
        assert!(record(&app, "wiki", reading("mal", 2)).is_err());
        let published = vec!["Wiki/uno.md".to_string(), "Wiki/dos.md".to_string()];
        assert_eq!(view(&app, "wiki", &published, "")["visitors"], 2);
        set_note(&app, "wiki", "0123456789abcdef0123", "Ana").expect("note");
        assert!(set_note(&app, "wiki", "no-esta-0123456789", "Ana").is_err());
        // Another space has its own.
        assert_eq!(view(&app, "otra", &published, "")["visitors"], 0);
        // A new start reads the file.
        app.state::<PublicSpacesState>().metrics.lock().expect("cache").clear();
        let view = view(&app, "wiki", &published, "ana");
        assert_eq!(view["visitors"], 2);
        assert_eq!(view["readers"][0]["note"], "Ana");
        assert_eq!(view["readers"][0]["coverage"], 50);
        assert_eq!(view["places"][0]["country"], "AR");
        let _ = std::fs::remove_dir_all(folder.parent().expect("root"));
    }
}
