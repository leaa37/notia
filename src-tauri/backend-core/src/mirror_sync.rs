//! Rules of the copy a «Con copia» client keeps of its host's library.
//!
//! Each file is compared three ways: as the host has it, as the copy has
//! it, and as both had it after the last sync (the base). What changed on
//! one side goes to the other; what changed on both keeps the last
//! modified, whatever device it came from (a tie keeps the host's). A
//! modification wins over a deletion, so no edit is lost.
//!
//! A file on both sides that the copy never synced (no base) and that
//! differs keeps the host's: it is most likely a download that was cut
//! short (the app closed during the first copy), and its time is the
//! moment it was written, not an edit.
//!
//! The copy's side keeps its own times in the base: some file systems
//! cannot take the host's modification time.

use serde::{Deserialize, Serialize};

/// Size and modification time (ms since the epoch) of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileStamp {
    pub size: u64,
    pub modified_ms: i64,
}

/// How a file was on both sides after the last sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncBase {
    pub remote: FileStamp,
    pub local: FileStamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncAction {
    /// Nothing changed.
    Keep,
    /// The host's file replaces the copy's.
    Download,
    /// The copy's file replaces the host's.
    Upload,
    DeleteLocal,
    DeleteRemote,
    /// Both sides already agree: only the base is recorded.
    Adopt,
    /// Deleted on both sides: the base is dropped.
    Forget,
}

fn changed(base: Option<FileStamp>, now: Option<&FileStamp>) -> bool {
    match (base, now) {
        (Some(base), Some(now)) => base != *now,
        (None, None) => false,
        _ => true,
    }
}

/// What to do with one file.
pub fn plan(base: Option<&SyncBase>, local: Option<&FileStamp>, remote: Option<&FileStamp>) -> SyncAction {
    plan_with_clock(base, local, remote, 0)
}

/// Whether both sides changed the file since the last sync and now differ:
/// a real conflict, which the copy reconciles (merge or conflict copy)
/// instead of only keeping the newest.
pub fn both_changed(base: Option<&SyncBase>, local: Option<&FileStamp>, remote: Option<&FileStamp>) -> bool {
    let (Some(base), Some(local), Some(remote)) = (base, local, remote) else {
        return false;
    };
    base.local != *local && base.remote != *remote && local != remote
}

/// [`plan`] with the copy's clock `local_to_remote_ms` behind the host's
/// (what to add to a time of the copy to read it on the host's clock): a
/// phone with its clock late does not lose every conflict.
pub fn plan_with_clock(base: Option<&SyncBase>, local: Option<&FileStamp>, remote: Option<&FileStamp>, local_to_remote_ms: i64) -> SyncAction {
    let local_changed = changed(base.map(|base| base.local), local);
    let remote_changed = changed(base.map(|base| base.remote), remote);
    match (local_changed, remote_changed) {
        (false, false) => SyncAction::Keep,
        (false, true) if remote.is_some() => SyncAction::Download,
        (false, true) => SyncAction::DeleteLocal,
        (true, false) if local.is_some() => SyncAction::Upload,
        (true, false) => SyncAction::DeleteRemote,
        (true, true) => match (local, remote) {
            (None, None) => SyncAction::Forget,
            (Some(_), None) => SyncAction::Upload,
            (None, Some(_)) => SyncAction::Download,
            (Some(local), Some(remote)) if local == remote => SyncAction::Adopt,
            // Never synced: the host's is the reference (see the module).
            (Some(_), Some(_)) if base.is_none() => SyncAction::Download,
            (Some(local), Some(remote)) if local.modified_ms.saturating_add(local_to_remote_ms) > remote.modified_ms => SyncAction::Upload,
            (Some(_), Some(_)) => SyncAction::Download,
        },
    }
}

/// Mark a copy keeps in `.notia` with the host library it belongs to.
pub const COPY_MARK_PATH: &str = ".notia/notia-copy.json";

/// Library files the copy keeps: the whole library, with the agent's
/// folder and `.notia` (configuration, link cache, the handwriting of the
/// notes). Hidden files and folders inside it do not travel. The database
/// never travels as a file: its rows travel apart (`sync_outbox`), and the
/// file, its WAL (`-wal`, `-shm`) and its backups stay on each device,
/// because a database file copied while it is open (with WAL, the file and
/// its journal apart) would arrive corrupt. The copy's mark stays on the
/// copy.
pub fn is_synced_path(path: &str) -> bool {
    let mut segments = path.split('/');
    let Some(first) = segments.next() else {
        return false;
    };
    let rest: Vec<&str> = segments.collect();
    let visible = rest.iter().all(|segment| !segment.is_empty() && !segment.starts_with('.'));
    match first {
        ".notia" => {
            visible
                && rest.first().is_some_and(|name| !name.starts_with("notia.db"))
                && path != COPY_MARK_PATH
        }
        ".agent" => visible && !rest.is_empty(),
        first => !first.is_empty() && !first.starts_with('.') && visible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stamp(size: u64, modified_ms: i64) -> FileStamp {
        FileStamp { size, modified_ms }
    }

    #[test]
    fn a_late_clock_does_not_lose_a_newer_edit() {
        let base = SyncBase { remote: stamp(1, 100), local: stamp(1, 100) };
        // The copy edited at 900 on its clock, 2000 ms late; the host at 1500.
        let (local, remote) = (stamp(2, 900), stamp(3, 1500));
        assert_eq!(plan(Some(&base), Some(&local), Some(&remote)), SyncAction::Download);
        assert_eq!(plan_with_clock(Some(&base), Some(&local), Some(&remote), 2000), SyncAction::Upload);
        assert!(both_changed(Some(&base), Some(&local), Some(&remote)));
        assert!(!both_changed(Some(&base), Some(&stamp(1, 100)), Some(&remote)));
    }

    #[test]
    fn one_sided_changes_travel_to_the_other_side() {
        let base = SyncBase { remote: stamp(1, 100), local: stamp(1, 900) };
        assert_eq!(plan(Some(&base), Some(&stamp(1, 900)), Some(&stamp(1, 100))), SyncAction::Keep);
        assert_eq!(plan(Some(&base), Some(&stamp(1, 900)), Some(&stamp(2, 200))), SyncAction::Download);
        assert_eq!(plan(Some(&base), Some(&stamp(1, 900)), None), SyncAction::DeleteLocal);
        assert_eq!(plan(Some(&base), Some(&stamp(3, 950)), Some(&stamp(1, 100))), SyncAction::Upload);
        assert_eq!(plan(Some(&base), None, Some(&stamp(1, 100))), SyncAction::DeleteRemote);
        // New files.
        assert_eq!(plan(None, None, Some(&stamp(1, 100))), SyncAction::Download);
        assert_eq!(plan(None, Some(&stamp(1, 100)), None), SyncAction::Upload);
    }

    #[test]
    fn changes_on_both_sides_keep_the_last_modified() {
        let base = SyncBase { remote: stamp(1, 100), local: stamp(1, 100) };
        assert_eq!(plan(Some(&base), Some(&stamp(2, 300)), Some(&stamp(3, 200))), SyncAction::Upload);
        assert_eq!(plan(Some(&base), Some(&stamp(2, 200)), Some(&stamp(3, 300))), SyncAction::Download);
        // A tie keeps the host's.
        assert_eq!(plan(Some(&base), Some(&stamp(2, 300)), Some(&stamp(3, 300))), SyncAction::Download);
        // An edit beats a deletion.
        assert_eq!(plan(Some(&base), Some(&stamp(2, 300)), None), SyncAction::Upload);
        assert_eq!(plan(Some(&base), None, Some(&stamp(3, 300))), SyncAction::Download);
        assert_eq!(plan(Some(&base), None, None), SyncAction::Forget);
        // The same file on both sides only records the base.
        assert_eq!(plan(None, Some(&stamp(5, 500)), Some(&stamp(5, 500))), SyncAction::Adopt);
    }

    #[test]
    fn a_file_the_copy_never_synced_keeps_the_hosts() {
        // A download cut short: newer (written now) and maybe incomplete.
        assert_eq!(plan(None, Some(&stamp(2, 900)), Some(&stamp(5, 100))), SyncAction::Download);
        assert_eq!(plan(None, Some(&stamp(5, 900)), Some(&stamp(5, 100))), SyncAction::Download);
        // Once synced, the last modified wins again.
        let base = SyncBase { remote: stamp(5, 100), local: stamp(5, 900) };
        assert_eq!(plan(Some(&base), Some(&stamp(6, 950)), Some(&stamp(7, 120))), SyncAction::Upload);
    }

    #[test]
    fn the_copy_keeps_the_whole_library_but_the_database_and_hidden_files() {
        for kept in [
            "Notas/idea.md",
            "a.png",
            ".agent/memory/thoughts.md",
            ".notia/notiaConfig.json",
            ".notia/linkCache.md",
            ".notia/ink/Cursos/Ingles/anotaciones.md.json",
        ] {
            assert!(is_synced_path(kept), "{kept}");
        }
        for skipped in [
            ".notia/notia.db",
            ".notia/notia.db-wal",
            ".notia/notia.db-shm",
            ".notia/notia.db.building",
            ".notia/notia.db.backup-before-august-recovery-20260902",
            ".notia/notia.db.pre-v26.sqlite",
            ".notia/notia-copy.json",
            ".notia/.linkCache.md.notia-tmp-1",
            ".notia/ink/.notia-sync-1.tmp",
            ".notia",
            ".agent",
            ".git/config",
            "Notas/.oculto.md",
            ".agent/.tmp",
            ".obsidian/app.json",
            "",
        ] {
            assert!(!is_synced_path(skipped), "{skipped}");
        }
    }
}
