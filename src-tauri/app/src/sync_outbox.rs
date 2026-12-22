//! Change capture of the library database (outbox) and the exchange of its
//! changes between a host and its copies (`host_sync`, `host_mirror`).
//!
//! - **Capture.** Triggers on every library table write each `INSERT`,
//!   `UPDATE` and `DELETE` to `_sync_outbox` with the row as JSON
//!   (`payload`), this database's `client_id` and the time in ms. Only the
//!   last change of each row stays: a newer one replaces the entry. The
//!   time of the last change of each row is kept in `_sync_versions`, also
//!   for deleted rows, to decide conflicts.
//! - **Copy.** Its outbox is the queue of what changed on this device: it
//!   is sent to the host ([`pending`]) and purged once the host confirms it
//!   ([`acknowledge`]).
//! - **Host.** Its outbox is the feed the copies pull from: every change
//!   gets a growing `id`, and a copy asks for what came after the last one
//!   it took ([`feed_since`]). Changes the host takes from a copy enter the
//!   feed with that copy's `client_id` and time, so the other copies get
//!   them too.
//! - **Conflicts** ([`apply_remote`]): a change replaces the row only when
//!   it is newer than the last change this database knows for that row; a
//!   tie keeps the row (applying twice changes nothing). Times come from
//!   each device's clock.
//! - **No echo.** While remote changes are applied, the row `applying` of
//!   `_sync_state` exists inside that transaction and the triggers skip it:
//!   only the writer that applies sees it, and it never outlives the
//!   transaction.
//! - **First copy** ([`snapshot_page`]): the host reads its tables page by
//!   page; the copy wipes its tables and applies every row in one
//!   transaction ([`replace_all`]). No database file travels.
//!
//! Rows are applied with foreign keys off: the other side already applied
//! its cascades, and they travel as their own changes.

use std::collections::{HashMap, HashSet};

use base64::Engine;
use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Tables of migration 41. The ids are seeded by [`ensure_capture`], which
/// first keeps the `database_id` a database from before had.
pub(crate) const SCHEMA: &str = "CREATE TABLE IF NOT EXISTS _sync_outbox (
         id INTEGER PRIMARY KEY AUTOINCREMENT,
         table_name TEXT NOT NULL,
         entity_id TEXT NOT NULL,
         action TEXT NOT NULL CHECK (action IN ('INSERT', 'UPDATE', 'DELETE')),
         payload TEXT,
         client_id TEXT NOT NULL,
         created_at INTEGER NOT NULL
     );
     CREATE INDEX IF NOT EXISTS idx_sync_outbox_entity ON _sync_outbox(table_name, entity_id);
     CREATE TABLE IF NOT EXISTS _sync_versions (
         table_name TEXT NOT NULL,
         entity_id TEXT NOT NULL,
         changed_at INTEGER NOT NULL,
         PRIMARY KEY (table_name, entity_id)
     );
     CREATE TABLE IF NOT EXISTS _sync_state (
         key TEXT PRIMARY KEY,
         value TEXT NOT NULL
     );";

/// Migration 42: what a sync could not reconcile on this device. A row that
/// did not fit (a unique value of this side) and a change of this device
/// that a newer one from the other side replaced before it was sent stay
/// here instead of disappearing; Settings lists them.
pub(crate) const CONFLICTS_SCHEMA: &str = "CREATE TABLE IF NOT EXISTS _sync_conflicts (
         id INTEGER PRIMARY KEY AUTOINCREMENT,
         table_name TEXT NOT NULL,
         entity_id TEXT NOT NULL,
         reason TEXT NOT NULL CHECK (reason IN ('constraint', 'replaced')),
         mine TEXT,
         theirs TEXT,
         at INTEGER NOT NULL
     );";

/// Conflicts kept per database; older ones are dropped.
const KEPT_CONFLICTS: i64 = 500;

/// Tables whose rows never travel: the sync tables, the schema version, the
/// file index each device builds, the per-device operation journal, the
/// lease of scheduled actions (renewed every minute by the host) and the
/// row log of before migration 41, while it is imported.
const UNTRACKED: &[&str] = &[
    "_sync_outbox",
    "_sync_versions",
    "_sync_state",
    "_sync_conflicts",
    "notia_schema_migrations",
    "notia_row_changes",
    "notia_sync_meta",
    "library_inventory",
    "library_inventory_staging",
    "library_inventory_state",
    "backend_operation_journal",
    "ai_action_meta",
];
/// Version of the triggers: another body gets other names.
const TRIGGER_PREFIX: &str = "notia_outbox_v1_";
/// Version of the triggers' bodies: a change makes `ensure_capture` write
/// them again (2: updates keep `base`).
const CAPTURE_VERSION: &str = "b2";
/// Migration 43: the row before this device's first unsent change.
pub(crate) const BASE_COLUMN: &str = "ALTER TABLE _sync_outbox ADD COLUMN base TEXT;";
/// Triggers of the row log of before migration 41.
const LEGACY_TRIGGER_PATTERN: &str = "notia_track_%";
const NOW_MS: &str = "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)";
const NOT_APPLYING: &str = "NOT EXISTS (SELECT 1 FROM _sync_state WHERE key = 'applying')";
const CLIENT_ID: &str = "(SELECT value FROM _sync_state WHERE key = 'client_id')";
/// Columns per `json_object` call (SQLite allows 127 arguments).
const PAYLOAD_CHUNK: usize = 40;
/// Encoded BLOB values: `{ "$hex": "…" }` from the triggers and
/// `{ "$blob": "<base64>" }` from Rust.
const HEX_KEY: &str = "$hex";
const BLOB_KEY: &str = "$blob";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum ChangeAction {
    Insert,
    Update,
    Delete,
}

impl ChangeAction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "INSERT" => Some(Self::Insert),
            "UPDATE" => Some(Self::Update),
            "DELETE" => Some(Self::Delete),
            _ => None,
        }
    }
}

/// One change of one row, as the outbox keeps it and as it travels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutboxEntry {
    /// Position in the outbox of the database that sent it.
    pub(crate) id: i64,
    pub(crate) table_name: String,
    /// The primary key as a JSON array, in its order.
    pub(crate) entity_id: String,
    pub(crate) action: ChangeAction,
    /// The row; `None` for a deletion.
    pub(crate) payload: Option<Map<String, Value>>,
    /// The database where the change was made.
    pub(crate) client_id: String,
    /// When it was made (ms since the epoch, that device's clock).
    pub(crate) created_at: i64,
    /// The row as it was before this device's first unsent change of it
    /// (migration 43), so the other side can tell which columns changed on
    /// each side and keep both (`merge_rows`). `None` for an insertion or
    /// a deletion, or from an older device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) base: Option<Map<String, Value>>,
}

/// Changes of the host's feed after an id, in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct FeedBatch {
    pub(crate) changes: Vec<OutboxEntry>,
    /// The id to ask from next time.
    pub(crate) last_id: i64,
    /// More changes are waiting after `last_id`.
    pub(crate) more: bool,
}

/// Where a page of the first copy stopped: the next row of `table` after
/// `rowid`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotCursor {
    pub(crate) table: String,
    pub(crate) rowid: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SnapshotPage {
    pub(crate) changes: Vec<OutboxEntry>,
    /// `None` after the last row.
    pub(crate) next: Option<SnapshotCursor>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ApplyReport {
    /// Rows replaced or deleted.
    pub(crate) applied: usize,
    /// Rows kept because this side changed them later (or already had it).
    pub(crate) kept: usize,
    /// Rows that could not be written (an unknown table, a constraint).
    pub(crate) failed: usize,
    /// Changes of this device that a newer one replaced before they were
    /// sent (kept in `_sync_conflicts`).
    #[serde(default)]
    pub(crate) conflicts: usize,
    /// Tables with an applied row, for the views that show them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tables: Vec<String>,
}

impl ApplyReport {
    fn touched(&mut self, table: &str) {
        if !self.tables.iter().any(|known| known == table) {
            self.tables.push(table.to_string());
        }
    }
}

/// Columns and primary key of a tracked table.
#[derive(Debug, Clone)]
struct TableInfo {
    columns: Vec<String>,
    key: Vec<String>,
}

fn quoted(identifier: &str) -> String {
    format!("\"{}\"", identifier.replace('"', "\"\""))
}

fn literal(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

fn missing_table(error: &rusqlite::Error) -> bool {
    matches!(error, rusqlite::Error::SqliteFailure(_, Some(message)) if message.starts_with("no such table"))
}

fn table_exists(connection: &Connection, table: &str) -> rusqlite::Result<bool> {
    connection
        .query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1", [table], |_| Ok(()))
        .optional()
        .map(|found| found.is_some())
}

// ---------- Capture ----------

/// Seeds the ids, imports the row log of before migration 41 and creates
/// the triggers of the tables that lack them or whose columns changed.
/// Cheap when everything is in place: a few reads of the schema.
pub(crate) fn ensure_capture(connection: &Connection) -> rusqlite::Result<()> {
    connection.execute("INSERT OR IGNORE INTO _sync_state (key, value) VALUES ('client_id', lower(hex(randomblob(16))))", [])?;
    if table_exists(connection, "notia_row_changes")? || table_exists(connection, "notia_sync_meta")? {
        import_legacy_log(connection)?;
    }
    connection.execute("INSERT OR IGNORE INTO _sync_state (key, value) VALUES ('database_id', lower(hex(randomblob(16))))", [])?;
    let triggers: HashSet<String> = connection
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE 'notia_outbox_%'")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let signatures: HashMap<String, String> = connection
        .prepare("SELECT substr(key, 9), value FROM _sync_state WHERE key LIKE 'capture:%'")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for table in table_names(connection)? {
        let Some(info) = table_info(connection, &table)? else {
            continue;
        };
        let signature = format!("{TRIGGER_PREFIX}{CAPTURE_VERSION}:{}", info.columns.join(","));
        let in_place = trigger_names(&table).iter().all(|name| triggers.contains(name));
        if in_place && signatures.get(&table) == Some(&signature) {
            continue;
        }
        connection.execute_batch(&triggers_sql(&table, &info))?;
        connection.execute(
            "INSERT OR REPLACE INTO _sync_state (key, value) VALUES (?1, ?2)",
            params![format!("capture:{table}"), signature],
        )?;
    }
    Ok(())
}

/// Moves the row log of before migration 41 (`notia_row_changes`) to the
/// outbox: the time of each row to `_sync_versions`, the rows not yet sent
/// to the outbox with the row as it is now, and the `database_id` to
/// `_sync_state`. Then drops the log and its triggers.
fn import_legacy_log(connection: &Connection) -> rusqlite::Result<()> {
    let transaction = connection.unchecked_transaction()?;
    let legacy_triggers: Vec<String> = transaction
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND name LIKE ?1")?
        .query_map([LEGACY_TRIGGER_PATTERN], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for trigger in legacy_triggers {
        transaction.execute_batch(&format!("DROP TRIGGER IF EXISTS {};", quoted(&trigger)))?;
    }
    if table_exists(&transaction, "notia_sync_meta")? {
        transaction.execute(
            "INSERT OR REPLACE INTO _sync_state (key, value)
             SELECT 'database_id', value FROM notia_sync_meta WHERE key = 'database_id'",
            [],
        )?;
        transaction.execute_batch("DROP TABLE notia_sync_meta;")?;
    }
    if table_exists(&transaction, "notia_row_changes")? {
        transaction.execute(
            "INSERT OR REPLACE INTO _sync_versions (table_name, entity_id, changed_at)
             SELECT table_name, row_key, changed_ms FROM notia_row_changes",
            [],
        )?;
        let pending: Vec<(String, String, i64)> = transaction
            .prepare("SELECT table_name, row_key, changed_ms FROM notia_row_changes WHERE pending = 1 ORDER BY seq")?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let client_id = client_id(&transaction)?;
        let mut tables = Tables::new(&transaction);
        for (table, entity_id, changed_at) in pending {
            let Some(info) = tables.get(&table)?.cloned() else {
                continue;
            };
            let Some(key) = parse_key(&entity_id, &info) else {
                continue;
            };
            let row = read_row(&transaction, &table, &info, &key)?;
            let action = if row.is_some() { ChangeAction::Update } else { ChangeAction::Delete };
            let entry = OutboxEntry { id: 0, table_name: table, entity_id, action, payload: row, client_id: client_id.clone(), created_at: changed_at, base: None };
            enqueue(&transaction, &entry)?;
        }
        transaction.execute_batch("DROP TABLE notia_row_changes;")?;
    }
    transaction.commit()
}

/// Tables of the library whose rows may travel.
fn table_names(connection: &Connection) -> rusqlite::Result<Vec<String>> {
    let names: Vec<String> = connection
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(names.into_iter().filter(|name| !UNTRACKED.contains(&name.as_str())).collect())
}

fn trigger_names(table: &str) -> [String; 3] {
    ["insert", "update", "delete"].map(|event| format!("{TRIGGER_PREFIX}{table}_{event}"))
}

/// Columns and key of a table whose rows may travel: it has a primary key
/// of text or integer columns (`json_array` cannot hold a BLOB, and a
/// failing trigger would fail the app's own write).
fn table_info(connection: &Connection, table: &str) -> rusqlite::Result<Option<TableInfo>> {
    if UNTRACKED.contains(&table) {
        return Ok(None);
    }
    let mut columns = Vec::new();
    let mut key: Vec<(i64, String, String)> = Vec::new();
    let mut statement = connection.prepare("SELECT name, upper(type), pk FROM pragma_table_info(?1)")?;
    let mut rows = statement.query([table])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let declared: String = row.get(1)?;
        let position: i64 = row.get(2)?;
        if position > 0 {
            key.push((position, name.clone(), declared));
        }
        columns.push(name);
    }
    key.sort();
    let trackable = |declared: &str| ["INT", "TEXT", "CHAR", "CLOB"].iter().any(|kind| declared.contains(kind));
    if key.is_empty() || key.iter().any(|(_, _, declared)| !trackable(declared)) {
        return Ok(None);
    }
    Ok(Some(TableInfo { columns, key: key.into_iter().map(|(_, name, _)| name).collect() }))
}

/// `json_array(<alias>.<key>, …)`: the entity id, the same text on every
/// side because SQLite writes it.
fn key_sql(alias: &str, key: &[String]) -> String {
    let values: Vec<String> = key.iter().map(|column| format!("{alias}.{}", quoted(column))).collect();
    format!("json_array({})", values.join(", "))
}

/// The row as a JSON object; a BLOB becomes `{ "$hex": "…" }`.
fn payload_sql(alias: &str, columns: &[String]) -> String {
    let objects: Vec<String> = columns
        .chunks(PAYLOAD_CHUNK)
        .map(|chunk| {
            let pairs: Vec<String> = chunk
                .iter()
                .map(|column| {
                    let value = format!("{alias}.{}", quoted(column));
                    format!("{}, CASE WHEN typeof({value}) = 'blob' THEN json_object('{HEX_KEY}', hex({value})) ELSE {value} END", literal(column))
                })
                .collect();
            format!("json_object({})", pairs.join(", "))
        })
        .collect();
    objects.into_iter().reduce(|merged, next| format!("json_patch({merged}, {next})")).unwrap_or_else(|| "json_object()".into())
}

fn triggers_sql(table: &str, info: &TableInfo) -> String {
    let [insert, update, delete] = trigger_names(table).map(|name| quoted(&name));
    let (new_key, old_key) = (key_sql("NEW", &info.key), key_sql("OLD", &info.key));
    let new_row = payload_sql("NEW", &info.columns);
    let old_row = payload_sql("OLD", &info.columns);
    let name = literal(table);
    let target = quoted(table);
    // The previous entry of the row is deleted and a new one inserted (a new
    // id). Not `INSERT OR REPLACE`: inside a trigger, the conflict policy of
    // the app's own statement (an upsert, `OR IGNORE`) replaces the trigger's.
    let log = |key: &str, action: ChangeAction, payload: &str, when: &str| {
        format!(
            "DELETE FROM _sync_outbox WHERE table_name = {name} AND entity_id = {key}{when};
             INSERT INTO _sync_outbox (table_name, entity_id, action, payload, client_id, created_at)
                 SELECT {name}, {key}, '{action}', {payload}, {CLIENT_ID}, {NOW_MS} WHERE 1{when};
             DELETE FROM _sync_versions WHERE table_name = {name} AND entity_id = {key}{when};
             INSERT INTO _sync_versions (table_name, entity_id, changed_at) SELECT {name}, {key}, {NOW_MS} WHERE 1{when};",
            action = action.as_str(),
        )
    };
    let key_changed = format!(" AND {old_key} IS NOT {new_key}");
    // An update keeps the row as it was before the first unsent change
    // (`base`): the earlier entry's when there is one, otherwise OLD. The
    // new entry goes in first, so the earlier one can be read, and then the
    // earlier ones of the row are deleted.
    let update_log = format!(
        "INSERT INTO _sync_outbox (table_name, entity_id, action, payload, client_id, created_at, base)
             SELECT {name}, {new_key}, 'UPDATE', {new_row}, {CLIENT_ID}, {NOW_MS},
                 CASE WHEN EXISTS (SELECT 1 FROM _sync_outbox WHERE table_name = {name} AND entity_id = {new_key})
                      THEN (SELECT base FROM _sync_outbox WHERE table_name = {name} AND entity_id = {new_key} ORDER BY id DESC LIMIT 1)
                      ELSE {old_row} END;
         DELETE FROM _sync_outbox WHERE table_name = {name} AND entity_id = {new_key}
             AND id < (SELECT MAX(id) FROM _sync_outbox WHERE table_name = {name} AND entity_id = {new_key});
         DELETE FROM _sync_versions WHERE table_name = {name} AND entity_id = {new_key};
         INSERT INTO _sync_versions (table_name, entity_id, changed_at) SELECT {name}, {new_key}, {NOW_MS};"
    );
    format!(
        "DROP TRIGGER IF EXISTS {insert}; DROP TRIGGER IF EXISTS {update}; DROP TRIGGER IF EXISTS {delete};
         CREATE TRIGGER {insert} AFTER INSERT ON {target} WHEN {NOT_APPLYING} BEGIN {insert_log} END;
         CREATE TRIGGER {update} AFTER UPDATE ON {target} WHEN {NOT_APPLYING} BEGIN {old_log} {update_log} END;
         CREATE TRIGGER {delete} AFTER DELETE ON {target} WHEN {NOT_APPLYING} BEGIN {delete_log} END;",
        insert_log = log(&new_key, ChangeAction::Insert, &new_row, ""),
        old_log = log(&old_key, ChangeAction::Delete, "NULL", &key_changed),
        update_log = update_log,
        delete_log = log(&old_key, ChangeAction::Delete, "NULL", ""),
    )
}

// ---------- Ids ----------

fn state_value(connection: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    connection
        .query_row("SELECT value FROM _sync_state WHERE key = ?1", [key], |row| row.get(0))
        .optional()
        .or_else(|error| if missing_table(&error) { Ok(None) } else { Err(error) })
}

/// The id of this database in the changes it makes.
pub(crate) fn client_id(connection: &Connection) -> rusqlite::Result<String> {
    state_value(connection, "client_id")?.ok_or(rusqlite::Error::QueryReturnedNoRows)
}

/// The id of this database, kept by its copies: another id means the host
/// replaced its database. Reads a database from before migration 41 too
/// (opened without migrating it).
pub(crate) fn database_id(connection: &Connection) -> rusqlite::Result<Option<String>> {
    if let Some(id) = state_value(connection, "database_id")? {
        return Ok(Some(id));
    }
    connection
        .query_row("SELECT value FROM notia_sync_meta WHERE key='database_id'", [], |row| row.get(0))
        .optional()
        .or_else(|error| if missing_table(&error) { Ok(None) } else { Err(error) })
}

/// The last id given to an outbox entry (0 without changes).
pub(crate) fn last_id(connection: &Connection) -> rusqlite::Result<i64> {
    connection
        .query_row("SELECT seq FROM sqlite_sequence WHERE name='_sync_outbox'", [], |row| row.get(0))
        .optional()
        .map(Option::unwrap_or_default)
        .or_else(|error| if missing_table(&error) { Ok(0) } else { Err(error) })
}

// ---------- Values ----------

fn to_json(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(number) => Value::from(number),
        ValueRef::Real(number) => serde_json::Number::from_f64(number).map_or(Value::Null, Value::Number),
        ValueRef::Text(text) => Value::String(String::from_utf8_lossy(text).into_owned()),
        ValueRef::Blob(bytes) => {
            let mut blob = Map::new();
            blob.insert(BLOB_KEY.into(), Value::String(base64::engine::general_purpose::STANDARD.encode(bytes)));
            Value::Object(blob)
        }
    }
}

fn hex_bytes(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|index| u8::from_str_radix(text.get(index..index + 2)?, 16).ok()).collect()
}

fn from_json(value: &Value) -> Option<SqlValue> {
    Some(match value {
        Value::Null => SqlValue::Null,
        Value::Bool(flag) => SqlValue::Integer(i64::from(*flag)),
        Value::Number(number) => match number.as_i64() {
            Some(integer) => SqlValue::Integer(integer),
            None => SqlValue::Real(number.as_f64()?),
        },
        Value::String(text) => SqlValue::Text(text.clone()),
        Value::Object(object) => match (object.get(HEX_KEY), object.get(BLOB_KEY)) {
            (Some(Value::String(hex)), None) => SqlValue::Blob(hex_bytes(hex)?),
            (None, Some(Value::String(encoded))) => SqlValue::Blob(base64::engine::general_purpose::STANDARD.decode(encoded).ok()?),
            _ => return None,
        },
        Value::Array(_) => return None,
    })
}

/// `json_array(?from, …)` with as many values as the key has.
fn key_expression(count: usize, from: usize) -> String {
    let placeholders: Vec<String> = (0..count).map(|index| format!("?{}", from + index)).collect();
    format!("json_array({})", placeholders.join(", "))
}

fn key_filter(info: &TableInfo) -> String {
    info.key
        .iter()
        .enumerate()
        .map(|(index, column)| format!("{} IS ?{}", quoted(column), index + 1))
        .collect::<Vec<_>>()
        .join(" AND ")
}

/// The key values of an entity id, when they still fit the table.
fn parse_key(entity_id: &str, info: &TableInfo) -> Option<Vec<SqlValue>> {
    let values: Vec<Value> = serde_json::from_str(entity_id).ok()?;
    if values.len() != info.key.len() {
        return None;
    }
    values.iter().map(from_json).collect()
}

fn read_row(connection: &Connection, table: &str, info: &TableInfo, key: &[SqlValue]) -> rusqlite::Result<Option<Map<String, Value>>> {
    let columns: Vec<String> = info.columns.iter().map(|column| quoted(column)).collect();
    let sql = format!("SELECT {} FROM {} WHERE {}", columns.join(", "), quoted(table), key_filter(info));
    connection
        .query_row(&sql, params_from_iter(key.iter()), |row| {
            let mut values = Map::new();
            for (index, column) in info.columns.iter().enumerate() {
                values.insert(column.clone(), to_json(row.get_ref(index)?));
            }
            Ok(values)
        })
        .optional()
}

/// Tables of this database, read once per call.
struct Tables<'a> {
    connection: &'a Connection,
    known: HashMap<String, Option<TableInfo>>,
    names: Option<HashSet<String>>,
}

impl<'a> Tables<'a> {
    fn new(connection: &'a Connection) -> Self {
        Self { connection, known: HashMap::new(), names: None }
    }

    /// A tracked table of this database by its name (never a name built
    /// from what another device sent).
    fn get(&mut self, table: &str) -> rusqlite::Result<Option<&TableInfo>> {
        if self.names.is_none() {
            self.names = Some(table_names(self.connection)?.into_iter().collect());
        }
        if !self.names.as_ref().is_some_and(|names| names.contains(table)) {
            return Ok(None);
        }
        if !self.known.contains_key(table) {
            let info = table_info(self.connection, table)?;
            self.known.insert(table.to_string(), info);
        }
        Ok(self.known.get(table).and_then(Option::as_ref))
    }
}

// ---------- Outbox ----------

fn entry_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<OutboxEntry> {
    let action: String = row.get(3)?;
    let payload: Option<String> = row.get(4)?;
    let base: Option<String> = row.get(7)?;
    let invalid = |what: &str| rusqlite::Error::InvalidColumnType(0, what.to_string(), rusqlite::types::Type::Text);
    Ok(OutboxEntry {
        id: row.get(0)?,
        table_name: row.get(1)?,
        entity_id: row.get(2)?,
        action: ChangeAction::parse(&action).ok_or_else(|| invalid("action"))?,
        payload: payload.map(|text| serde_json::from_str(&text)).transpose().map_err(|_| invalid("payload"))?,
        client_id: row.get(5)?,
        created_at: row.get(6)?,
        base: base.and_then(|text| serde_json::from_str(&text).ok()),
    })
}

const ENTRY_COLUMNS: &str = "id, table_name, entity_id, action, payload, client_id, created_at, base";

/// Writes `entry` as the only entry of its row, with a new id.
/// The payload of this device's unsent change of a row, if there is one
/// (`Some(None)` for a deletion).
fn pending_payload(connection: &Connection, table: &str, entity_id: &str) -> rusqlite::Result<Option<Option<String>>> {
    connection
        .query_row(
            "SELECT payload FROM _sync_outbox WHERE table_name = ?1 AND entity_id = ?2 ORDER BY id DESC LIMIT 1",
            params![table, entity_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
}

/// Keeps what a sync could not reconcile (see [`CONFLICTS_SCHEMA`]).
fn note_conflict(
    connection: &Connection,
    table: &str,
    entity_id: &str,
    reason: &str,
    mine: Option<&str>,
    theirs: Option<&Map<String, Value>>,
) -> rusqlite::Result<()> {
    let theirs = theirs.map(|row| Value::Object(row.clone()).to_string());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as i64)
        .unwrap_or_default();
    connection.execute(
        "INSERT INTO _sync_conflicts (table_name, entity_id, reason, mine, theirs, at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![table, entity_id, reason, mine, theirs, now],
    )?;
    connection.execute(
        "DELETE FROM _sync_conflicts WHERE id <= (SELECT MAX(id) FROM _sync_conflicts) - ?1",
        [KEPT_CONFLICTS],
    )?;
    Ok(())
}

/// A conflict of rows, for Settings.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RowConflict {
    pub(crate) id: i64,
    pub(crate) table_name: String,
    pub(crate) entity_id: String,
    pub(crate) reason: String,
    pub(crate) mine: Option<String>,
    pub(crate) theirs: Option<String>,
    pub(crate) at: i64,
}

/// The conflicts this database keeps, newest first.
pub(crate) fn conflicts(connection: &Connection, limit: usize) -> rusqlite::Result<Vec<RowConflict>> {
    connection
        .prepare("SELECT id, table_name, entity_id, reason, mine, theirs, at FROM _sync_conflicts ORDER BY id DESC LIMIT ?1")?
        .query_map([limit as i64], |row| {
            Ok(RowConflict {
                id: row.get(0)?,
                table_name: row.get(1)?,
                entity_id: row.get(2)?,
                reason: row.get(3)?,
                mine: row.get(4)?,
                theirs: row.get(5)?,
                at: row.get(6)?,
            })
        })?
        .collect()
}

/// Forgets a conflict the person already looked at.
pub(crate) fn dismiss_conflict(connection: &Connection, id: i64) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM _sync_conflicts WHERE id = ?1", [id]).map(|_| ())
}

fn enqueue(connection: &Connection, entry: &OutboxEntry) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM _sync_outbox WHERE table_name = ?1 AND entity_id = ?2", params![entry.table_name, entry.entity_id])?;
    let payload = entry.payload.as_ref().map(|row| Value::Object(row.clone()).to_string());
    connection.execute(
        "INSERT INTO _sync_outbox (table_name, entity_id, action, payload, client_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![entry.table_name, entry.entity_id, entry.action.as_str(), payload, entry.client_id, entry.created_at],
    )?;
    Ok(())
}

/// Up to `limit` changes of this device the host has not confirmed, in order.
pub(crate) fn pending(connection: &Connection, limit: usize) -> rusqlite::Result<Vec<OutboxEntry>> {
    connection
        .prepare(&format!("SELECT {ENTRY_COLUMNS} FROM _sync_outbox ORDER BY id LIMIT ?1"))?
        .query_map([limit as i64], entry_from_row)?
        .collect()
}

/// The host took the entries up to `up_to`: they leave the outbox. A row
/// changed again meanwhile has a newer entry, which stays.
pub(crate) fn acknowledge(connection: &Connection, up_to: i64) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM _sync_outbox WHERE id <= ?1", [up_to]).map(|_| ())
}

/// Whether this device has changes the host has not confirmed.
#[cfg(test)]
pub(crate) fn has_pending(connection: &Connection) -> rusqlite::Result<bool> {
    connection.query_row("SELECT EXISTS(SELECT 1 FROM _sync_outbox)", [], |row| row.get(0))
}

// ---------- Host ----------

/// Up to `limit` changes of the feed after `since`, in order, without the
/// ones made by `requester` (it already has them).
pub(crate) fn feed_since(connection: &Connection, since: i64, limit: usize, requester: Option<&str>) -> rusqlite::Result<FeedBatch> {
    let scanned: Vec<OutboxEntry> = connection
        .prepare(&format!("SELECT {ENTRY_COLUMNS} FROM _sync_outbox WHERE id > ?1 ORDER BY id LIMIT ?2"))?
        .query_map(params![since, limit as i64 + 1], entry_from_row)?
        .collect::<Result<_, _>>()?;
    let more = scanned.len() > limit;
    let scanned: Vec<OutboxEntry> = scanned.into_iter().take(limit).collect();
    let last_id = scanned.last().map_or(since, |entry| entry.id);
    let changes = scanned.into_iter().filter(|entry| Some(entry.client_id.as_str()) != requester).collect();
    Ok(FeedBatch { changes, last_id, more })
}

/// Up to `limit` rows of the tables after `after`, as changes with the time
/// this database knows for each row (0 when it knows none).
pub(crate) fn snapshot_page(connection: &Connection, after: Option<&SnapshotCursor>, limit: usize) -> rusqlite::Result<SnapshotPage> {
    let tables = table_names(connection)?;
    let client_id = client_id(connection)?;
    let start = match after {
        Some(cursor) => tables.iter().position(|table| table.as_str() >= cursor.table.as_str()).unwrap_or(tables.len()),
        None => 0,
    };
    let mut changes = Vec::new();
    for table in &tables[start..] {
        let Some(info) = table_info(connection, table)? else {
            continue;
        };
        let from = after.filter(|cursor| &cursor.table == table).map_or(0, |cursor| cursor.rowid);
        let room = limit - changes.len();
        let sql = format!(
            "SELECT t.rowid, {key}, {payload}, COALESCE(v.changed_at, 0)
             FROM {target} AS t
             LEFT JOIN _sync_versions AS v ON v.table_name = ?1 AND v.entity_id = {key}
             WHERE t.rowid > ?2 ORDER BY t.rowid LIMIT ?3",
            key = key_sql("t", &info.key),
            payload = payload_sql("t", &info.columns),
            target = quoted(table),
        );
        let rows: Vec<(i64, String, String, i64)> = connection
            .prepare(&sql)?
            .query_map(params![table, from, room as i64 + 1], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let full = rows.len() > room;
        for (rowid, entity_id, payload, created_at) in rows.into_iter().take(room) {
            let payload: Map<String, Value> = serde_json::from_str(&payload).map_err(|_| rusqlite::Error::InvalidColumnType(2, "payload".into(), rusqlite::types::Type::Text))?;
            changes.push(OutboxEntry {
                id: rowid,
                table_name: table.clone(),
                entity_id,
                action: ChangeAction::Update,
                payload: Some(payload),
                client_id: client_id.clone(),
                created_at,
                base: None,
            });
        }
        if full || changes.len() == limit {
            let rowid = changes.last().map_or(from, |entry| entry.id);
            return Ok(SnapshotPage { changes, next: Some(SnapshotCursor { table: table.clone(), rowid }) });
        }
    }
    Ok(SnapshotPage { changes, next: None })
}

// ---------- Both ----------

/// Runs `work` in a transaction with foreign keys off and the triggers
/// quiet (`applying`). `PRAGMA foreign_keys` has no effect inside a
/// transaction, so it is switched around it.
fn applying<T>(connection: &Connection, work: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
    let foreign_keys: bool = connection.query_row("PRAGMA foreign_keys", [], |row| row.get(0))?;
    connection.execute_batch("PRAGMA foreign_keys = OFF")?;
    let result = (|| -> rusqlite::Result<T> {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute("INSERT OR REPLACE INTO _sync_state (key, value) VALUES ('applying', '1')", [])?;
        let value = work(&transaction)?;
        transaction.execute("DELETE FROM _sync_state WHERE key = 'applying'", [])?;
        transaction.commit()?;
        Ok(value)
    })();
    let restored = connection.execute_batch(if foreign_keys { "PRAGMA foreign_keys = ON" } else { "PRAGMA foreign_keys = OFF" });
    let value = result?;
    restored?;
    Ok(value)
}

/// Applies the changes of the other side, newest change wins (see the
/// module). With `record` (the host), each applied change enters this
/// database's outbox with its own `client_id` and time, for the other copies.
pub(crate) fn apply_remote(connection: &Connection, changes: &[OutboxEntry], record: bool) -> rusqlite::Result<ApplyReport> {
    applying(connection, |connection| apply_each(connection, changes, record))
}

/// Replaces every row of the tables with `changes` (the host's tables, page
/// by page) in one transaction: readers see the previous rows until it
/// commits. The outbox and the known times start over.
pub(crate) fn replace_all(connection: &Connection, changes: &[OutboxEntry]) -> rusqlite::Result<ApplyReport> {
    applying(connection, |connection| {
        for table in table_names(connection)? {
            if table_info(connection, &table)?.is_some() {
                connection.execute_batch(&format!("DELETE FROM {};", quoted(&table)))?;
            }
        }
        connection.execute_batch("DELETE FROM _sync_outbox; DELETE FROM _sync_versions;")?;
        apply_each(connection, changes, false)
    })
}

/// [`replace_all`] on the database the window is using, without holding it:
/// the host's rows are applied in batches of `batch` (each a short
/// transaction, so a write of the window waits at most for one batch) and
/// rows are never removed first, so the window never sees empty tables.
/// A last short transaction removes the rows the host does not have,
/// except the ones this device changed meanwhile and has not sent.
pub(crate) fn replace_all_in_batches(connection: &Connection, changes: &[OutboxEntry], batch: usize) -> rusqlite::Result<ApplyReport> {
    applying(connection, |connection| connection.execute_batch("DELETE FROM _sync_outbox; DELETE FROM _sync_versions;"))?;
    let mut report = ApplyReport::default();
    for chunk in changes.chunks(batch.max(1)) {
        let part = applying(connection, |connection| apply_each(connection, chunk, false))?;
        report.applied += part.applied;
        report.kept += part.kept;
        report.failed += part.failed;
        report.conflicts += part.conflicts;
        for table in &part.tables {
            report.touched(table);
        }
    }
    let kept: Vec<(String, String)> = changes
        .iter()
        .filter_map(|change| {
            let key: Vec<Value> = serde_json::from_str(&change.entity_id).ok()?;
            Some((change.table_name.clone(), serde_json::to_string(&key).ok()?))
        })
        .collect();
    applying(connection, |connection| {
        connection.execute_batch("CREATE TEMP TABLE IF NOT EXISTS _reset_keys (table_name TEXT NOT NULL, entity_id TEXT NOT NULL); DELETE FROM _reset_keys;")?;
        {
            let mut insert = connection.prepare("INSERT INTO _reset_keys (table_name, entity_id) VALUES (?1, ?2)")?;
            for (table, entity_id) in &kept {
                insert.execute(params![table, entity_id])?;
            }
        }
        for table in table_names(connection)? {
            let Some(info) = table_info(connection, &table)? else { continue };
            let target = quoted(&table);
            let key = key_sql(&target, &info.key);
            connection.execute(
                &format!(
                    "DELETE FROM {target} WHERE {key} NOT IN (SELECT entity_id FROM _reset_keys WHERE table_name = ?1)
                       AND {key} NOT IN (SELECT entity_id FROM _sync_outbox WHERE table_name = ?1)"
                ),
                [&table],
            )?;
        }
        connection.execute_batch("DROP TABLE _reset_keys;")
    })?;
    Ok(report)
}

fn apply_each(connection: &Connection, changes: &[OutboxEntry], record: bool) -> rusqlite::Result<ApplyReport> {
    let mut tables = Tables::new(connection);
    let mut report = ApplyReport::default();
    for change in changes {
        let Some(info) = tables.get(&change.table_name)?.cloned() else {
            report.failed += 1;
            continue;
        };
        let Some(key) = parse_key(&change.entity_id, &info) else {
            report.failed += 1;
            continue;
        };
        // The entity id as this database writes it.
        let mut lookup = vec![SqlValue::Text(change.table_name.clone())];
        lookup.extend(key.iter().cloned());
        let entity = key_expression(key.len(), 2);
        let (entity_id, known): (String, Option<i64>) = connection.query_row(
            &format!(
                "SELECT {entity}, (SELECT changed_at FROM _sync_versions WHERE table_name = ?1 AND entity_id = {entity})"
            ),
            params_from_iter(lookup.iter()),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        // Both sides changed the row since the base: the columns (and the
        // keys of JSON columns) each side changed are kept.
        let merged = merge_both_sides(connection, &info, &key, &entity_id, change, known, record)?;
        if let Some(merged) = merged {
            if merged.overlap {
                report.conflicts += 1;
            }
            report.applied += 1;
            report.touched(&change.table_name);
            continue;
        }
        if known.is_some_and(|known| known >= change.created_at) {
            report.kept += 1;
            continue;
        }
        // A copy whose own change of this row was not sent yet: the newer
        // change from the host replaces it, and it is kept as a conflict
        // instead of travelling later only to lose.
        let replaced = if record { None } else { pending_payload(connection, &change.table_name, &entity_id)? };
        let written = match (change.action, &change.payload) {
            (ChangeAction::Delete, _) => connection
                .execute(&format!("DELETE FROM {} WHERE {}", quoted(&change.table_name), key_filter(&info)), params_from_iter(key.iter()))
                .map(|_| true),
            (_, Some(row)) => upsert(connection, &change.table_name, &info, row),
            (_, None) => Ok(false),
        };
        match written {
            Ok(true) => {}
            Ok(false) => {
                report.failed += 1;
                continue;
            }
            // A constraint of this side (another row with the same unique
            // value): the row stays as it is here.
            Err(rusqlite::Error::SqliteFailure(error, _)) if error.code == rusqlite::ErrorCode::ConstraintViolation => {
                log::error!("[notia:sync] a row of {} did not fit this database", change.table_name);
                note_conflict(connection, &change.table_name, &entity_id, "constraint", None, change.payload.as_ref())?;
                report.failed += 1;
                continue;
            }
            Err(error) => return Err(error),
        }
        if let Some(mine) = replaced {
            connection.execute(
                "DELETE FROM _sync_outbox WHERE table_name = ?1 AND entity_id = ?2",
                params![change.table_name, entity_id],
            )?;
            note_conflict(connection, &change.table_name, &entity_id, "replaced", mine.as_deref(), change.payload.as_ref())?;
            report.conflicts += 1;
        }
        connection.execute(
            "INSERT OR REPLACE INTO _sync_versions (table_name, entity_id, changed_at) VALUES (?1, ?2, ?3)",
            params![change.table_name, entity_id, change.created_at],
        )?;
        if record {
            enqueue(connection, &OutboxEntry { entity_id, ..change.clone() })?;
        }
        report.applied += 1;
        report.touched(&change.table_name);
    }
    Ok(report)
}

/// A row both sides changed, written merged.
struct MergedRow {
    /// Both changed some column (or JSON key) differently: the newer side
    /// won it, and the other version stays in `_sync_conflicts`.
    overlap: bool,
}

/// The row as the triggers write it (`payload_sql`), for comparing it with
/// a base or a change.
fn current_payload(connection: &Connection, table: &str, info: &TableInfo, key: &[SqlValue]) -> rusqlite::Result<Option<Map<String, Value>>> {
    let sql = format!("SELECT {} FROM {} AS t WHERE {}", payload_sql("t", &info.columns), quoted(table), key_filter(info));
    let text: Option<String> = connection.query_row(&sql, params_from_iter(key.iter()), |row| row.get(0)).optional()?;
    Ok(text.and_then(|text| serde_json::from_str(&text).ok()))
}

/// The base and the row of this device's unsent update of a row.
fn pending_update(connection: &Connection, table: &str, entity_id: &str) -> rusqlite::Result<Option<(Map<String, Value>, Map<String, Value>)>> {
    let entry: Option<(String, Option<String>, Option<String>)> = connection
        .query_row(
            "SELECT action, payload, base FROM _sync_outbox WHERE table_name = ?1 AND entity_id = ?2 ORDER BY id DESC LIMIT 1",
            params![table, entity_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((action, Some(payload), Some(base))) = entry else {
        return Ok(None);
    };
    if action != ChangeAction::Update.as_str() {
        return Ok(None);
    }
    let parse = |text: &str| serde_json::from_str::<Map<String, Value>>(text).ok();
    Ok(parse(&base).zip(parse(&payload)))
}

/// When this side and the incoming change both changed the row since a
/// shared base, writes it merged by columns (`merge_rows`) and returns how.
/// - **Host** (`record`): a copy's update carries its base; if the host's
///   row also moved from it, the merge is written and enters the feed as
///   the host's own change, newer than both, so every copy (also the one
///   that sent it) takes it.
/// - **Copy**: a newer change from the host meets this device's unsent
///   update; the merge is written and its outbox entry becomes the merged
///   row, newer than the host's, so it goes back up with the next push.
/// `None`: there is nothing to merge; the change follows the usual rule.
fn merge_both_sides(
    connection: &Connection,
    info: &TableInfo,
    key: &[SqlValue],
    entity_id: &str,
    change: &OutboxEntry,
    known: Option<i64>,
    record: bool,
) -> rusqlite::Result<Option<MergedRow>> {
    let (ChangeAction::Update, Some(theirs)) = (change.action, change.payload.as_ref()) else {
        return Ok(None);
    };
    let table = change.table_name.as_str();
    let newer = !known.is_some_and(|known| known >= change.created_at);
    let (base, mine) = if record {
        let Some(base) = change.base.as_ref() else { return Ok(None) };
        let Some(current) = current_payload(connection, table, info, key)? else { return Ok(None) };
        (base.clone(), current)
    } else {
        if !newer {
            return Ok(None);
        }
        let Some((base, mine)) = pending_update(connection, table, entity_id)? else { return Ok(None) };
        (base, mine)
    };
    if mine == base || theirs == &base || &mine == theirs {
        return Ok(None);
    }
    let (merged, overlap) = merge_rows(&base, &mine, theirs, newer);
    // One side's row as it is: the usual rule (newest wins) already gives it.
    if &merged == theirs || merged == mine {
        return Ok(None);
    }
    if !upsert(connection, table, info, &merged)? {
        return Ok(None);
    }
    let changed_at = known.unwrap_or_default().max(change.created_at) + 1;
    connection.execute(
        "INSERT OR REPLACE INTO _sync_versions (table_name, entity_id, changed_at) VALUES (?1, ?2, ?3)",
        params![table, entity_id, changed_at],
    )?;
    let lost = if newer { mine.clone() } else { theirs.clone() };
    let entry = OutboxEntry {
        id: 0,
        table_name: table.to_string(),
        entity_id: entity_id.to_string(),
        action: ChangeAction::Update,
        payload: Some(merged.clone()),
        client_id: client_id(connection)?,
        created_at: changed_at,
        base: (!record).then(|| theirs.clone()),
    };
    enqueue_with_base(connection, &entry)?;
    if overlap {
        let lost = Value::Object(lost).to_string();
        note_conflict(connection, table, entity_id, "replaced", Some(&lost), Some(&merged))?;
    }
    Ok(Some(MergedRow { overlap }))
}

/// `base`, `mine` and `theirs` of a row merged column by column: a column
/// only one side changed keeps that change; one both changed the same way
/// stays; one both changed differently is merged key by key when the three
/// are JSON objects (also JSON text, such as a workout in progress), and
/// otherwise the newer side (`theirs_newer`) wins it. Returns the row and
/// whether some value had to be chosen.
pub(crate) fn merge_rows(base: &Map<String, Value>, mine: &Map<String, Value>, theirs: &Map<String, Value>, theirs_newer: bool) -> (Map<String, Value>, bool) {
    let mut merged = Map::new();
    let mut overlap = false;
    let keys: std::collections::BTreeSet<&String> = mine.keys().chain(theirs.keys()).collect();
    for key in keys {
        let (value, chosen) = merge_value(base.get(key), mine.get(key), theirs.get(key), theirs_newer);
        overlap |= chosen;
        if let Some(value) = value {
            merged.insert(key.clone(), value);
        }
    }
    (merged, overlap)
}

fn merge_value(base: Option<&Value>, mine: Option<&Value>, theirs: Option<&Value>, theirs_newer: bool) -> (Option<Value>, bool) {
    if mine == theirs || theirs == base {
        return (mine.cloned(), false);
    }
    if mine == base {
        return (theirs.cloned(), false);
    }
    if let (Some(Value::Object(base)), Some(Value::Object(mine)), Some(Value::Object(theirs))) = (base, mine, theirs) {
        let (merged, overlap) = merge_rows(base, mine, theirs, theirs_newer);
        return (Some(Value::Object(merged)), overlap);
    }
    let object = |value: Option<&Value>| value.and_then(Value::as_str).and_then(|text| serde_json::from_str::<Map<String, Value>>(text).ok());
    if let (Some(base), Some(mine), Some(theirs)) = (object(base), object(mine), object(theirs)) {
        let (merged, overlap) = merge_rows(&base, &mine, &theirs, theirs_newer);
        return (Some(Value::String(Value::Object(merged).to_string())), overlap);
    }
    (if theirs_newer { theirs.cloned() } else { mine.cloned() }, true)
}

/// Writes `entry` as the only entry of its row, with its base.
fn enqueue_with_base(connection: &Connection, entry: &OutboxEntry) -> rusqlite::Result<()> {
    connection.execute("DELETE FROM _sync_outbox WHERE table_name = ?1 AND entity_id = ?2", params![entry.table_name, entry.entity_id])?;
    let payload = entry.payload.as_ref().map(|row| Value::Object(row.clone()).to_string());
    let base = entry.base.as_ref().map(|row| Value::Object(row.clone()).to_string());
    connection.execute(
        "INSERT INTO _sync_outbox (table_name, entity_id, action, payload, client_id, created_at, base) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![entry.table_name, entry.entity_id, entry.action.as_str(), payload, entry.client_id, entry.created_at, base],
    )?;
    Ok(())
}

/// Inserts or replaces the row with the columns both sides have. `false`
/// when the row lacks its key or a value cannot be read.
fn upsert(connection: &Connection, table: &str, info: &TableInfo, row: &Map<String, Value>) -> rusqlite::Result<bool> {
    let mut columns = Vec::new();
    let mut values = Vec::new();
    for column in &info.columns {
        if let Some(value) = row.get(column) {
            let Some(value) = from_json(value) else {
                return Ok(false);
            };
            columns.push(column.as_str());
            values.push(value);
        }
    }
    if info.key.iter().any(|key| !columns.contains(&key.as_str())) {
        return Ok(false);
    }
    let names: Vec<String> = columns.iter().map(|column| quoted(column)).collect();
    let placeholders: Vec<String> = (1..=columns.len()).map(|index| format!("?{index}")).collect();
    let updates: Vec<String> = columns
        .iter()
        .filter(|column| !info.key.iter().any(|key| key == *column))
        .map(|column| format!("{0} = excluded.{0}", quoted(column)))
        .collect();
    let conflict: Vec<String> = info.key.iter().map(|column| quoted(column)).collect();
    let action = if updates.is_empty() { "NOTHING".to_string() } else { format!("UPDATE SET {}", updates.join(", ")) };
    let sql = format!(
        "INSERT INTO {} ({}) VALUES ({}) ON CONFLICT ({}) DO {action}",
        quoted(table),
        names.join(", "),
        placeholders.join(", "),
        conflict.join(", "),
    );
    connection.execute(&sql, params_from_iter(values.iter()))?;
    Ok(true)
}

/// The rows of `table` by key, for tests.
#[cfg(test)]
fn dump(connection: &Connection, table: &str) -> std::collections::BTreeMap<String, Map<String, Value>> {
    let info = table_info(connection, table).expect("info").expect("tracked");
    let columns: Vec<String> = info.columns.iter().map(|column| quoted(column)).collect();
    let mut statement = connection.prepare(&format!("SELECT {} FROM {}", columns.join(", "), quoted(table))).expect("select");
    let rows = statement
        .query_map([], |row| {
            let mut values = Map::new();
            for (index, column) in info.columns.iter().enumerate() {
                values.insert(column.clone(), to_json(row.get_ref(index)?));
            }
            Ok(values)
        })
        .expect("rows")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect");
    rows.into_iter().map(|row| (Value::Array(info.key.iter().map(|key| row[key].clone()).collect()).to_string(), row)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> Connection {
        let connection = Connection::open_in_memory().expect("SQLite");
        crate::database::migrate(&connection).expect("migration");
        connection
    }

    /// A copy as a client builds it: a new database with the host's rows,
    /// nothing pending, following the host's feed from now on.
    fn copy_of(host: &Connection) -> (Connection, i64) {
        let copy = library();
        let cursor = last_id(host).expect("cursor");
        let mut after = None;
        let mut rows = Vec::new();
        loop {
            let page = snapshot_page(host, after.as_ref(), 7).expect("page");
            rows.extend(page.changes);
            match page.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        let report = replace_all(&copy, &rows).expect("replace");
        assert_eq!(report.failed, 0, "{report:?}");
        (copy, cursor)
    }

    /// Sets when a row of `table` last changed, in the outbox and in the
    /// known times.
    fn stamp(connection: &Connection, table: &str, entity_id: &str, ms: i64) {
        let changed = connection
            .execute("UPDATE _sync_versions SET changed_at = ?3 WHERE table_name = ?1 AND entity_id = ?2", params![table, entity_id, ms])
            .expect("stamp");
        assert_eq!(changed, 1, "{table} {entity_id}");
        connection
            .execute("UPDATE _sync_outbox SET created_at = ?3 WHERE table_name = ?1 AND entity_id = ?2", params![table, entity_id, ms])
            .expect("stamp outbox");
    }

    fn day(date: &str) -> String {
        format!("[\"user-owner\",\"{date}\"]")
    }

    fn water(connection: &Connection, date: &str) -> Option<i64> {
        connection
            .query_row("SELECT ml FROM health_water WHERE owner_user_id='user-owner' AND date=?1", [date], |row| row.get(0))
            .optional()
            .expect("water")
    }

    /// Pushes the copy's outbox to the host, confirms it and pulls the
    /// host's feed, as `host_mirror` does.
    fn reconcile(host: &Connection, copy: &Connection, since: i64) -> (ApplyReport, ApplyReport, i64) {
        let outgoing = pending(copy, 500).expect("pending");
        let pushed = apply_remote(host, &outgoing, true).expect("push");
        if let Some(last) = outgoing.last() {
            acknowledge(copy, last.id).expect("acknowledge");
        }
        let me = client_id(copy).expect("client");
        let batch = feed_since(host, since, 500, Some(&me)).expect("feed");
        assert!(!batch.more);
        let pulled = apply_remote(copy, &batch.changes, false).expect("pull");
        (pushed, pulled, batch.last_id)
    }

    #[test]
    fn every_library_table_is_captured_except_the_device_ones() {
        let connection = library();
        let untracked: Vec<String> = table_names(&connection)
            .expect("tables")
            .into_iter()
            .filter(|table| table_info(&connection, table).expect("info").is_none())
            .collect();
        assert!(untracked.is_empty(), "tables without a usable key: {untracked:?}");
        let count = |pattern: &str| -> i64 {
            connection
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE ?1", [pattern], |row| row.get(0))
                .expect("triggers")
        };
        assert_eq!(count("notia_outbox_v1_%") as usize, table_names(&connection).expect("tables").len() * 3);
        assert_eq!(count("notia_track_%"), 0);
        // Opening again leaves the triggers as they are.
        ensure_capture(&connection).expect("again");
        assert!(database_id(&connection).expect("id").is_some_and(|id| id.len() == 32));
        assert_eq!(client_id(&connection).expect("client").len(), 32);
    }

    #[test]
    fn the_keys_of_every_library_table_are_text() {
        // Rows made on two devices without connection never share a key:
        // every key is an id made on that device (a UUID) or a natural key
        // of text (owner and date), never a counter.
        let connection = library();
        for table in table_names(&connection).expect("tables") {
            let info = table_info(&connection, &table).expect("info").expect("tracked");
            for column in &info.key {
                let declared: String = connection
                    .query_row("SELECT upper(type) FROM pragma_table_info(?1) WHERE name = ?2", params![table, column], |row| row.get(0))
                    .expect("type");
                assert!(declared.contains("TEXT"), "{table}.{column} is {declared}");
            }
        }
    }

    #[test]
    fn the_outbox_follows_inserts_updates_key_changes_and_deletes() {
        let connection = library();
        acknowledge(&connection, last_id(&connection).expect("last")).expect("clear");
        connection
            .execute_batch(
                "INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n1', 'user-owner', 'hola', 'x', 'x');
                 UPDATE agenda_notes SET text = 'chau' WHERE id = 'n1';
                 UPDATE agenda_notes SET id = 'n2' WHERE id = 'n1';",
            )
            .expect("writes");
        let summary = |entries: Vec<OutboxEntry>| -> Vec<(String, ChangeAction, Option<String>)> {
            entries
                .into_iter()
                .map(|entry| {
                    let text = entry.payload.map(|row| row["text"].as_str().unwrap_or_default().to_string());
                    (entry.entity_id, entry.action, text)
                })
                .collect()
        };
        let mine = client_id(&connection).expect("client");
        let entries = pending(&connection, 10).expect("pending");
        assert!(entries.iter().all(|entry| entry.client_id == mine && entry.created_at > 0));
        assert_eq!(
            summary(entries),
            vec![("[\"n1\"]".into(), ChangeAction::Delete, None), ("[\"n2\"]".into(), ChangeAction::Update, Some("chau".into()))]
        );
        connection.execute("DELETE FROM agenda_notes WHERE id = 'n2'", []).expect("delete");
        connection.execute("INSERT INTO ai_action_meta (key, value) VALUES ('lease', 'x')", []).expect("lease");
        assert_eq!(
            summary(pending(&connection, 10).expect("pending")),
            vec![("[\"n1\"]".into(), ChangeAction::Delete, None), ("[\"n2\"]".into(), ChangeAction::Delete, None)],
            "deletions travel; the device tables never do"
        );
    }

    #[test]
    fn host_and_copy_keep_the_changes_of_both_and_the_newest_wins() {
        let host = library();
        host.execute_batch(
            "INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES
                 ('user-owner', '2026-10-01', 500, 1), ('user-owner', '2026-10-02', 750, 1), ('user-owner', '2026-10-03', 250, 1);
             UPDATE _sync_versions SET changed_at = 500;",
        )
        .expect("rows");
        let (copy, since) = copy_of(&host);
        assert!(!has_pending(&copy).expect("pending"), "a fresh copy has nothing to send");
        assert_eq!(dump(&host, "health_water"), dump(&copy, "health_water"));

        // Offline: each side adds a day; both change the 2nd (the copy
        // later) and the 3rd (the host later); the copy deletes the 1st.
        copy.execute_batch(
            "INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-10-04', 1000, 2);
             UPDATE health_water SET ml = 900 WHERE date = '2026-10-02';
             UPDATE health_water SET ml = 300 WHERE date = '2026-10-03';
             DELETE FROM health_water WHERE date = '2026-10-01';",
        )
        .expect("copy");
        host.execute_batch(
            "INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-10-05', 1250, 2);
             UPDATE health_water SET ml = 800 WHERE date = '2026-10-02';
             UPDATE health_water SET ml = 350 WHERE date = '2026-10-03';",
        )
        .expect("host");
        stamp(&copy, "health_water", &day("2026-10-02"), 2_000);
        stamp(&host, "health_water", &day("2026-10-02"), 1_000);
        stamp(&copy, "health_water", &day("2026-10-03"), 1_000);
        stamp(&host, "health_water", &day("2026-10-03"), 2_000);

        let (pushed, pulled, since) = reconcile(&host, &copy, since);
        assert_eq!((pushed.applied, pushed.kept, pushed.failed), (3, 1, 0), "{pushed:?}");
        assert_eq!(pulled.failed, 0, "{pulled:?}");
        for connection in [&host, &copy] {
            assert_eq!(water(connection, "2026-10-01"), None, "the copy's deletion");
            assert_eq!(water(connection, "2026-10-02"), Some(900), "the copy changed it later");
            assert_eq!(water(connection, "2026-10-03"), Some(350), "the host changed it later");
            assert_eq!(water(connection, "2026-10-04"), Some(1000), "added by the copy");
            assert_eq!(water(connection, "2026-10-05"), Some(1250), "added by the host");
        }
        assert_eq!(dump(&host, "health_water"), dump(&copy, "health_water"));
        assert!(!has_pending(&copy).expect("pending"), "confirmed changes leave the outbox; pulled ones never enter it");

        // Nothing new: nothing travels, and what the copy sent does not
        // come back to it.
        let (pushed, pulled, _) = reconcile(&host, &copy, since);
        assert_eq!((pushed.applied, pulled.applied, pulled.kept), (0, 0, 0));
    }

    #[test]
    fn applying_the_same_changes_twice_changes_nothing() {
        let host = library();
        let copy = library();
        copy.execute("INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n', 'user-owner', 'x', 'x', 'x')", [])
            .expect("note");
        let outgoing = pending(&copy, 500).expect("pending");
        let first = apply_remote(&host, &outgoing, true).expect("first");
        let fed = last_id(&host).expect("fed");
        let again = apply_remote(&host, &outgoing, true).expect("again");
        assert!(first.applied >= 1);
        assert_eq!((again.applied, again.kept), (0, outgoing.len()));
        assert_eq!(last_id(&host).expect("fed"), fed, "a repeated push adds nothing to the feed");
    }

    #[test]
    fn a_change_from_a_copy_reaches_the_other_copies_with_its_origin() {
        let host = library();
        let (first, since) = copy_of(&host);
        let (second, _) = copy_of(&host);
        first
            .execute("INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n', 'user-owner', 'desde la copia', 'x', 'x')", [])
            .expect("note");
        let sent = pending(&first, 500).expect("pending");
        apply_remote(&host, &sent, true).expect("push");
        let feed = feed_since(&host, since, 500, Some(&client_id(&second).expect("client"))).expect("feed");
        let note = feed.changes.iter().find(|entry| entry.table_name == "agenda_notes").expect("in the feed");
        assert_eq!((note.client_id.as_str(), note.created_at), (client_id(&first).expect("client").as_str(), sent[0].created_at));
        apply_remote(&second, &feed.changes, false).expect("pull");
        let text: String = second.query_row("SELECT text FROM agenda_notes WHERE id = 'n'", [], |row| row.get(0)).expect("note");
        assert_eq!(text, "desde la copia");
        assert!(!has_pending(&second).expect("pending"), "pulled rows never enter the outbox");
        let own = feed_since(&host, since, 500, Some(&client_id(&first).expect("client"))).expect("own");
        assert!(own.changes.iter().all(|entry| entry.table_name != "agenda_notes"), "the copy does not get its change back");
    }

    #[test]
    fn values_keep_their_type_and_rows_with_other_columns_still_travel() {
        let host = library();
        host.execute_batch(
            "INSERT INTO health_weights (owner_user_id, date, kg, updated_at) VALUES ('user-owner', '2026-10-01', 80.0, 1);
             CREATE TABLE extra_blobs (id TEXT PRIMARY KEY, data BLOB, only_host TEXT);",
        )
        .expect("rows");
        crate::database::migrate(&host).expect("triggers for the new table");
        // The schema comes from each side's migrations, not from the host:
        // the copy has the table too, first as the host has it, then with a
        // column of a newer version.
        let copy = library();
        copy.execute_batch("CREATE TABLE extra_blobs (id TEXT PRIMARY KEY, data BLOB, only_host TEXT);").expect("table");
        crate::database::migrate(&copy).expect("triggers for the new table");
        let since = last_id(&host).expect("cursor");
        let rows = snapshot_page(&host, None, 10_000).expect("rows").changes;
        replace_all(&copy, &rows).expect("first copy");
        copy.execute_batch("ALTER TABLE extra_blobs ADD COLUMN only_copy TEXT;").expect("column");
        crate::database::migrate(&copy).expect("triggers follow the new column");
        acknowledge(&copy, last_id(&copy).expect("last")).expect("only what follows travels");
        copy.execute("INSERT INTO extra_blobs (id, data, only_host, only_copy) VALUES ('b', ?1, 'h', 'c')", [vec![0_u8, 1, 2, 255]])
            .expect("blob");
        let entry = pending(&copy, 10).expect("pending").into_iter().find(|entry| entry.table_name == "extra_blobs").expect("blob entry");
        assert_eq!(entry.payload.as_ref().and_then(|row| row.get("only_copy")), Some(&Value::from("c")), "the new column is captured");
        copy.execute("UPDATE health_weights SET kg = 79.5 WHERE date = '2026-10-01'", []).expect("weight");
        let (pushed, _, _) = reconcile(&host, &copy, since);
        assert_eq!(pushed.applied, 2, "{pushed:?}");
        let (data, only_host): (Vec<u8>, String) = host
            .query_row("SELECT data, only_host FROM extra_blobs WHERE id = 'b'", [], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("blob on the host");
        assert_eq!((data, only_host.as_str()), (vec![0, 1, 2, 255], "h"));
        let (kind, kg): (String, f64) = host
            .query_row("SELECT typeof(kg), kg FROM health_weights WHERE date = '2026-10-01'", [], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("weight on the host");
        assert_eq!((kind.as_str(), kg), ("real", 79.5));
    }

    #[test]
    fn a_row_that_breaks_a_unique_value_of_the_other_side_is_left_out() {
        let host = library();
        let (copy, since) = copy_of(&host);
        // One budget per category and currency.
        let budget =
            "INSERT INTO finance_budgets (id, category_id, currency, amount, created_at, updated_at) VALUES (?1, 'category-other', 'ARS', '100.00', 'x', 'x')";
        copy.execute(budget, ["copia"]).expect("copy budget");
        host.execute(budget, ["host"]).expect("host budget");
        let (pushed, pulled, _) = reconcile(&host, &copy, since);
        assert_eq!((pushed.applied, pushed.failed), (0, 1), "{pushed:?}");
        assert_eq!(pulled.failed, 1, "{pulled:?}");
        let ids = |connection: &Connection| -> Vec<String> {
            connection
                .prepare("SELECT id FROM finance_budgets WHERE category_id = 'category-other'")
                .expect("query")
                .query_map([], |row| row.get(0))
                .expect("rows")
                .collect::<Result<_, _>>()
                .expect("ids")
        };
        assert_eq!((ids(&host), ids(&copy)), (vec!["host".to_string()], vec!["copia".to_string()]));
        // Neither side loses it silently: each keeps the other's row.
        for connection in [&host, &copy] {
            let kept = conflicts(connection, 10).expect("conflicts");
            assert_eq!(kept.len(), 1, "{kept:?}");
            assert_eq!((kept[0].table_name.as_str(), kept[0].reason.as_str()), ("finance_budgets", "constraint"));
            assert!(kept[0].theirs.as_deref().is_some_and(|row| row.contains("category-other")));
            dismiss_conflict(connection, kept[0].id).expect("dismiss");
            assert!(conflicts(connection, 10).expect("conflicts").is_empty());
        }
    }

    #[test]
    fn an_unsent_change_replaced_by_a_newer_one_is_kept_as_a_conflict() {
        let host = library();
        host.execute("INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-10-02', 500, 1)", [])
            .expect("row");
        let (copy, since) = copy_of(&host);
        // The copy changes the row and, before it sends it, the host's newer
        // change arrives.
        copy.execute("UPDATE health_water SET ml = 900 WHERE date = '2026-10-02'", []).expect("copy");
        host.execute("UPDATE health_water SET ml = 800 WHERE date = '2026-10-02'", []).expect("host");
        stamp(&copy, "health_water", &day("2026-10-02"), 1_000);
        stamp(&host, "health_water", &day("2026-10-02"), 2_000);
        let me = client_id(&copy).expect("client");
        let batch = feed_since(&host, since, 500, Some(&me)).expect("feed");
        let pulled = apply_remote(&copy, &batch.changes, false).expect("pull");
        assert_eq!((pulled.applied, pulled.conflicts), (1, 1), "{pulled:?}");
        assert_eq!(water(&copy, "2026-10-02"), Some(800));
        assert!(!has_pending(&copy).expect("pending"), "the replaced change does not travel");
        let kept = conflicts(&copy, 10).expect("conflicts");
        assert_eq!(kept[0].reason, "replaced");
        assert!(kept[0].mine.as_deref().is_some_and(|row| row.contains("900")));
        assert!(kept[0].theirs.as_deref().is_some_and(|row| row.contains("800")));
    }

    #[test]
    fn copying_again_in_batches_keeps_the_host_rows_and_the_unsent_ones() {
        let host = library();
        for (date, ml) in [("2026-10-01", 100), ("2026-10-02", 200), ("2026-10-03", 300)] {
            host.execute("INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', ?1, ?2, 1)", params![date, ml])
                .expect("host row");
        }
        let copy = library();
        // The copy had other rows: one the host never had and one it changed.
        copy.execute_batch(
            "INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-09-30', 50, 1);
             INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-10-02', 999, 1);
             DELETE FROM _sync_outbox;",
        )
        .expect("copy rows");
        let rows = snapshot_page(&host, None, 500).expect("snapshot").changes;
        let report = replace_all_in_batches(&copy, &rows, 2).expect("batches");
        assert!(report.applied >= 3, "{report:?}");
        assert_eq!(water(&copy, "2026-09-30"), None, "a row the host does not have goes");
        assert_eq!(water(&copy, "2026-10-02"), Some(200));
        assert_eq!(water(&copy, "2026-10-03"), Some(300));
        assert_eq!(dump(&host, "health_water"), dump(&copy, "health_water"));
    }

    #[test]
    fn columns_changed_on_each_side_are_both_kept() {
        let host = library();
        host.execute(
            "INSERT INTO health_water (owner_user_id, date, ml, updated_at) VALUES ('user-owner', '2026-10-02', 500, 1)",
            [],
        )
        .expect("row");
        let (copy, since) = copy_of(&host);
        // Offline, the copy changes the amount and the host the time.
        copy.execute("UPDATE health_water SET ml = 900 WHERE date = '2026-10-02'", []).expect("copy");
        host.execute("UPDATE health_water SET updated_at = 77 WHERE date = '2026-10-02'", []).expect("host");
        stamp(&copy, "health_water", &day("2026-10-02"), 1_000);
        stamp(&host, "health_water", &day("2026-10-02"), 2_000);
        let (pushed, _, since) = reconcile(&host, &copy, since);
        assert_eq!((pushed.applied, pushed.conflicts), (1, 0), "{pushed:?}");
        let both = |connection: &Connection| -> (i64, i64) {
            connection
                .query_row("SELECT ml, updated_at FROM health_water WHERE date = '2026-10-02'", [], |row| Ok((row.get(0)?, row.get(1)?)))
                .expect("row")
        };
        assert_eq!(both(&host), (900, 77));
        // The merge reaches the copy that sent it, too.
        let me = client_id(&copy).expect("client");
        let batch = feed_since(&host, since, 500, Some(&me)).expect("feed");
        apply_remote(&copy, &batch.changes, false).expect("pull merged");
        assert_eq!(both(&copy), (900, 77));
    }

    #[test]
    fn json_columns_merge_key_by_key() {
        let base: Map<String, Value> = serde_json::from_value(serde_json::json!({ "id": "w", "state": "{\"sets\":1,\"note\":\"\",\"rest\":60}" })).expect("base");
        let mine: Map<String, Value> = serde_json::from_value(serde_json::json!({ "id": "w", "state": "{\"sets\":2,\"note\":\"\",\"rest\":60}" })).expect("mine");
        let theirs: Map<String, Value> = serde_json::from_value(serde_json::json!({ "id": "w", "state": "{\"sets\":1,\"note\":\"rodilla\",\"rest\":90}" })).expect("theirs");
        let (merged, overlap) = merge_rows(&base, &mine, &theirs, true);
        assert!(!overlap);
        let state: Value = serde_json::from_str(merged["state"].as_str().expect("text")).expect("json");
        assert_eq!(state, serde_json::json!({ "sets": 2, "note": "rodilla", "rest": 90 }));
        let (_, overlap) = merge_rows(&base, &mine, &serde_json::from_value(serde_json::json!({ "id": "w", "state": "{\"sets\":3}" })).expect("x"), true);
        assert!(overlap);
    }

    #[test]
    fn the_host_hands_its_feed_in_order_and_in_batches() {
        let host = library();
        let start = last_id(&host).expect("start");
        for id in ["a", "b", "c"] {
            host.execute(
                "INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES (?1, 'user-owner', 'x', 'x', 'x')",
                [id],
            )
            .expect("note");
        }
        let last = last_id(&host).expect("seq");
        let first = feed_since(&host, start, 2, None).expect("first");
        assert!(first.more);
        let second = feed_since(&host, first.last_id, 2, None).expect("second");
        assert!(!second.more);
        let ids: Vec<&str> = first.changes.iter().chain(&second.changes).map(|entry| entry.entity_id.as_str()).collect();
        assert_eq!(ids, vec!["[\"a\"]", "[\"b\"]", "[\"c\"]"]);
        assert_eq!(second.last_id, last);
        assert!(feed_since(&host, last, 10, None).expect("none").changes.is_empty());
    }

    #[test]
    fn a_fresh_copy_equals_the_host_without_the_default_rows_the_host_deleted() {
        let host = library();
        let category: String = host.query_row("SELECT id FROM finance_categories LIMIT 1", [], |row| row.get(0)).expect("default category");
        host.execute("DELETE FROM finance_categories WHERE id = ?1", [&category]).expect("delete");
        let (copy, _) = copy_of(&host);
        for table in table_names(&host).expect("tables") {
            assert_eq!(dump(&host, &table), dump(&copy, &table), "{table}");
        }
        assert!(!has_pending(&copy).expect("pending"));
    }

    #[test]
    fn the_row_log_of_before_is_imported_into_the_outbox() {
        let connection = Connection::open_in_memory().expect("SQLite");
        crate::database::migrate(&connection).expect("migration");
        connection
            .execute_batch(
                "INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('kept', 'user-owner', 'nueva', 'x', 'x');
                 DELETE FROM _sync_outbox; DELETE FROM _sync_versions; DELETE FROM _sync_state WHERE key = 'database_id';
                 CREATE TABLE notia_row_changes (seq INTEGER PRIMARY KEY AUTOINCREMENT, table_name TEXT NOT NULL, row_key TEXT NOT NULL,
                     changed_ms INTEGER NOT NULL, pending INTEGER NOT NULL DEFAULT 1, UNIQUE (table_name, row_key));
                 CREATE TABLE notia_sync_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO notia_sync_meta VALUES ('database_id', 'host-database');
                 INSERT INTO notia_row_changes (table_name, row_key, changed_ms, pending) VALUES
                     ('agenda_notes', '[\"kept\"]', 111, 1), ('agenda_notes', '[\"gone\"]', 222, 1), ('agenda_notes', '[\"sent\"]', 333, 0);
                 CREATE TRIGGER notia_track_v1_agenda_notes_insert AFTER INSERT ON agenda_notes BEGIN SELECT 1; END;",
            )
            .expect("legacy log");
        ensure_capture(&connection).expect("import");
        assert_eq!(database_id(&connection).expect("id").as_deref(), Some("host-database"), "the library keeps its identity");
        let entries = pending(&connection, 10).expect("pending");
        let summary: Vec<(&str, ChangeAction, i64)> =
            entries.iter().map(|entry| (entry.entity_id.as_str(), entry.action, entry.created_at)).collect();
        assert_eq!(summary, vec![("[\"kept\"]", ChangeAction::Update, 111), ("[\"gone\"]", ChangeAction::Delete, 222)]);
        let versions: i64 = connection.query_row("SELECT COUNT(*) FROM _sync_versions", [], |row| row.get(0)).expect("versions");
        assert_eq!(versions, 3);
        for legacy in ["notia_row_changes", "notia_sync_meta"] {
            assert!(!table_exists(&connection, legacy).expect("table"), "{legacy}");
        }
        let triggers: i64 = connection
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND name LIKE 'notia_track_%'", [], |row| row.get(0))
            .expect("triggers");
        assert_eq!(triggers, 0);
    }
}
