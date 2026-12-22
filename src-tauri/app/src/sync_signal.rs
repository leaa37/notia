//! Signal of local changes that the host or the copy must sync.
//!
//! Every change this process makes to the library counts here: a row that
//! enters the outbox (`database::configure_connection` registers the hook),
//! a file written through SAF on Android, or a file the folder watcher saw
//! on Windows and Linux. The count only grows.
//!
//! - **On a host**, `GET /api/sync/wait` holds the request of a copy until
//!   the count moves (long polling): the copy syncs as soon as the host
//!   changes, without waiting for its next check.
//! - **On a copy**, a task of the host link waits for the count to move,
//!   lets a burst of writes settle (`SETTLE`) and starts a sync: a change
//!   reaches the host in seconds.
//!
//! The same long polling carries a second count, of the host's requests for
//! the phones' location (`request_location`): it wakes the waiting copies
//! without counting as a change of the library, and a phone that shares its
//! location answers with a fix (`device_location`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// How long a burst of writes settles before the copy syncs it.
pub(crate) const SETTLE: Duration = Duration::from_millis(1200);

static GENERATION: AtomicU64 = AtomicU64::new(0);
static LOCATION_REQUESTS: AtomicU64 = AtomicU64::new(0);
static LOCK: Mutex<()> = Mutex::new(());
static CHANGED: Condvar = Condvar::new();

/// The same signal for async tasks, which wait without holding a thread.
fn changed_async() -> &'static tokio::sync::Notify {
    static NOTIFY: std::sync::OnceLock<tokio::sync::Notify> = std::sync::OnceLock::new();
    NOTIFY.get_or_init(tokio::sync::Notify::new)
}

thread_local! {
    /// The sync's own thread: what it writes came from the other side.
    static MUTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Changes made from now on by the calling thread do not count: the sync
/// marks its thread, so what it brings from the host does not travel back.
pub(crate) fn mute_this_thread() {
    MUTED.with(|muted| muted.set(true));
}

/// Counts a change of the library and wakes whoever waits for one.
pub(crate) fn note_change() {
    if MUTED.with(std::cell::Cell::get) {
        return;
    }
    GENERATION.fetch_add(1, Ordering::SeqCst);
    // Taking the lock orders the increment with a waiter that just checked.
    drop(LOCK.lock());
    CHANGED.notify_all();
    changed_async().notify_waiters();
}

/// The host asks its phones for their location now: the copies waiting on
/// `/api/sync/wait` hear it at once.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn request_location() {
    LOCATION_REQUESTS.fetch_add(1, Ordering::SeqCst);
    drop(LOCK.lock());
    CHANGED.notify_all();
}

/// How many location requests this process made.
pub(crate) fn location_requests() -> u64 {
    LOCATION_REQUESTS.load(Ordering::SeqCst)
}

/// How many changes this process counted.
pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::SeqCst)
}

/// Waits until the count differs from `seen`, the location requests from
/// `seen_requests` (when given), or `timeout` passes, and returns both
/// counts. Counts that already differ return at once. The host's long
/// polling uses it; Android is never a host.
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
pub(crate) fn wait_change(seen: u64, seen_requests: Option<u64>, timeout: Duration) -> (u64, u64) {
    let deadline = Instant::now() + timeout;
    let mut guard = LOCK.lock().unwrap_or_else(|error| error.into_inner());
    loop {
        let (current, requests) = (generation(), location_requests());
        let now = Instant::now();
        if current != seen || seen_requests.is_some_and(|seen| seen != requests) || now >= deadline {
            return (current, requests);
        }
        guard = CHANGED.wait_timeout(guard, deadline - now).unwrap_or_else(|error| error.into_inner()).0;
    }
}

/// [`wait_change`] for an async task: waits without holding a thread.
pub(crate) async fn changed(seen: u64, timeout: Duration) -> u64 {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        // Registered before looking, so a change in between still wakes it.
        let mut notified = std::pin::pin!(changed_async().notified());
        notified.as_mut().enable();
        let current = generation();
        if current != seen || tokio::time::Instant::now() >= deadline {
            return current;
        }
        let _ = tokio::time::timeout_at(deadline, notified).await;
    }
}

/// Registers on `connection` the hook that counts the rows entering the
/// outbox. Rows that a sync applies never enter it (`sync_outbox`), so the
/// count only moves for this device's own changes; a purge of confirmed
/// rows (deletes) does not count.
pub(crate) fn watch_outbox(connection: &rusqlite::Connection) {
    connection.update_hook(Some(|action: rusqlite::hooks::Action, _database: &str, table: &str, _row: i64| {
        if table == "_sync_outbox" && action != rusqlite::hooks::Action::SQLITE_DELETE {
            note_change();
        }
    }));
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) use folder::{changed_since, journal_position, note_file_change, stop_watching, watch_folder};

/// The library folder watched on Windows and Linux: a host's library or a
/// client's copy. Files the app writes in many places (notes, the Task
/// Manager, the assistant's tools) and those another program writes are
/// all seen here.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
mod folder {
    use std::collections::{BTreeSet, HashMap, VecDeque};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, OnceLock};

    use notify::{RecommendedWatcher, RecursiveMode, Watcher};

    /// One watched folder: a host's library, or a client's copy (a process
    /// is one or the other; tests run several at once).
    struct Watched {
        _watcher: RecommendedWatcher,
        journal: Journal,
    }

    /// Paths of the watched folder that changed, with the count each change
    /// left: a host answers «what changed after revision N» from here
    /// (`host_sync_manifest` with `since`) instead of listing everything.
    struct Journal {
        /// The journal holds every change after this revision.
        complete_after: u64,
        entries: VecDeque<(u64, String)>,
    }

    impl Journal {
        fn new() -> Self {
            Self { complete_after: super::generation(), entries: VecDeque::new() }
        }
    }

    fn watched() -> &'static Mutex<HashMap<PathBuf, Watched>> {
        static WATCHED: OnceLock<Mutex<HashMap<PathBuf, Watched>>> = OnceLock::new();
        WATCHED.get_or_init(Default::default)
    }

    /// Changes kept per folder; older ones make an older revision ask for
    /// everything.
    const KEPT_CHANGES: usize = 50_000;
    /// Folders watched at once; the oldest one stops beyond it.
    const MAX_WATCHED: usize = 8;

    /// Id of this process's journals: a revision of another run of the
    /// host is never read against this one.
    pub(crate) fn epoch() -> &'static str {
        static EPOCH: OnceLock<String> = OnceLock::new();
        EPOCH.get_or_init(|| uuid::Uuid::new_v4().simple().to_string())
    }

    fn relative(root: &Path, path: &Path) -> Option<String> {
        let relative = path.strip_prefix(root).ok()?;
        let text = relative.to_string_lossy().replace('\\', "/");
        (!text.is_empty()).then_some(text)
    }

    /// Notes that `path` (relative to the watched `root`) changed, and
    /// counts it as a change.
    pub(crate) fn note_file_change(root: &Path, path: &str) {
        super::note_change();
        journal(root, path);
    }

    /// Keeps `path` in the journal of `root` without counting a change: a
    /// file the sync itself wrote is still listed again next time.
    fn journal(root: &Path, path: &str) {
        let revision = super::generation();
        let mut watched = watched().lock().unwrap_or_else(|error| error.into_inner());
        let Some(folder) = watched.get_mut(root) else {
            return;
        };
        let journal = &mut folder.journal;
        journal.entries.push_back((revision, path.to_string()));
        while journal.entries.len() > KEPT_CHANGES {
            if let Some((dropped, _)) = journal.entries.pop_front() {
                journal.complete_after = dropped;
            }
        }
    }

    /// `(epoch, revision)` of the journal of `root` now, when it is watched.
    pub(crate) fn journal_position(root: &Path) -> Option<(String, u64)> {
        let watched = watched().lock().unwrap_or_else(|error| error.into_inner());
        watched.contains_key(root).then(|| (epoch().to_string(), super::generation()))
    }

    /// The paths of `root` that changed after `revision` of `epoch`, or
    /// `None` when the journal cannot tell (another run, too old, or the
    /// folder was not watched then).
    pub(crate) fn changed_since(root: &Path, epoch_seen: &str, revision: u64) -> Option<BTreeSet<String>> {
        if epoch_seen != epoch() {
            return None;
        }
        let watched = watched().lock().unwrap_or_else(|error| error.into_inner());
        let journal = &watched.get(root)?.journal;
        if revision < journal.complete_after || revision > super::generation() {
            return None;
        }
        Some(journal.entries.iter().filter(|(at, _)| *at > revision).map(|(_, path)| path.clone()).collect())
    }

    /// The journal of `root` starts empty, complete from now: the watcher
    /// lost events, so it cannot tell what changed before.
    fn restart_journal(root: &Path) {
        let mut watched = watched().lock().unwrap_or_else(|error| error.into_inner());
        if let Some(folder) = watched.get_mut(root) {
            folder.journal = Journal::new();
        }
    }

    /// Watches `root` (once). `ignore` tells whether a change seen now is
    /// the sync's own (a download into the copy) and must not count.
    pub(crate) fn watch_folder(root: &Path, ignore: impl Fn() -> bool + Send + 'static) {
        let mut watched = watched().lock().unwrap_or_else(|error| error.into_inner());
        if watched.contains_key(root) {
            return;
        }
        let base = root.to_path_buf();
        let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
            let Ok(event) = event else {
                restart_journal(&base);
                return;
            };
            if event.need_rescan() {
                restart_journal(&base);
                super::note_change();
                return;
            }
            if event.kind.is_access() {
                return;
            }
            let own = !ignore();
            for path in &event.paths {
                if counts(&base, path) {
                    if let Some(relative) = relative(&base, path) {
                        if own {
                            note_file_change(&base, &relative);
                        } else {
                            journal(&base, &relative);
                        }
                    }
                }
            }
        });
        let Ok(mut watcher) = watcher else {
            log::warn!("[notia:sync] the library folder cannot be watched");
            return;
        };
        if watcher.watch(root, RecursiveMode::Recursive).is_err() {
            log::warn!("[notia:sync] the library folder cannot be watched");
            return;
        }
        if watched.len() >= MAX_WATCHED {
            if let Some(first) = watched.keys().next().cloned() {
                watched.remove(&first);
            }
        }
        watched.insert(root.to_path_buf(), Watched { _watcher: watcher, journal: Journal::new() });
    }

    /// Stops watching `root`.
    pub(crate) fn stop_watching(root: &Path) {
        watched().lock().unwrap_or_else(|error| error.into_inner()).remove(root);
    }

    /// The database counts by its outbox, not by its files: a connection
    /// closing folds the WAL without changing any row.
    fn counts(root: &Path, path: &Path) -> bool {
        let Some(text) = relative(root, path) else {
            return false;
        };
        crate::backend::mirror_sync::is_synced_path(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_async_waiter_learns_of_a_change_without_a_thread_of_its_own() {
        let seen = generation();
        let waiter = crate::host::async_runtime::spawn(changed(seen, Duration::from_secs(5)));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        note_change();
        let current = crate::host::async_runtime::block_on(waiter).expect("waiter");
        assert_ne!(current, seen);
        assert!(started.elapsed() < Duration::from_secs(2), "the change woke the task");
        // A count that already moved answers at once; none times out.
        let now = generation();
        assert_eq!(crate::host::async_runtime::block_on(changed(seen, Duration::from_secs(5))), now);
        assert_eq!(crate::host::async_runtime::block_on(changed(now, Duration::from_millis(30))), generation());
    }

    #[test]
    fn a_row_entering_the_outbox_wakes_the_waiter() {
        let connection = rusqlite::Connection::open_in_memory().expect("database");
        crate::database::migrate(&connection).expect("migrate");
        watch_outbox(&connection);
        let seen = generation();
        let waiter = std::thread::spawn(move || wait_change(seen, None, Duration::from_secs(5)).0);
        std::thread::sleep(Duration::from_millis(50));
        connection
            .execute(
                "INSERT INTO finance_cards (id,name,created_at,updated_at) VALUES ('a','A','x','x')",
                [],
            )
            .expect("insert");
        assert_ne!(waiter.join().expect("waiter"), seen);
    }

    #[test]
    fn waiting_without_changes_ends_at_the_timeout() {
        let started = Instant::now();
        let seen = generation();
        // Another test may count a change meanwhile; the wait still ends.
        let _ = wait_change(seen, None, Duration::from_millis(80));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_location_request_wakes_the_copies_without_counting_as_a_change() {
        let seen = location_requests();
        // Another test may count a change meanwhile, which also ends a wait.
        let waiter = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let requests = wait_change(generation(), Some(seen), Duration::from_secs(5)).1;
                if requests != seen || Instant::now() > deadline {
                    return requests;
                }
            }
        });
        std::thread::sleep(Duration::from_millis(50));
        request_location();
        assert_ne!(waiter.join().expect("waiter"), seen);
        // A copy that does not send the count (an older one) is not woken.
        let started = Instant::now();
        let (_, requests) = wait_change(u64::MAX, None, Duration::from_millis(1));
        assert!(requests > seen && started.elapsed() < Duration::from_secs(5));
    }
}
