use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
#[cfg(target_os = "android")]
use crate::host::plugin::PluginHandle;
use crate::host::{
    plugin::{Builder as PluginBuilder, TauriPlugin},
    Manager, State, Wry,
};

const NOTIA_DIRECTORY: &str = ".notia";
const DATABASE_FILE_NAME: &str = "notia.db";
pub const CURRENT_SCHEMA_VERSION: i64 = 45;
/// A client's copy that never got its host's database.
pub(crate) const COPY_WITHOUT_DATABASE: &str =
    "La copia de este equipo no tiene la base de datos de la biblioteca: conectate al host para completarla.";

const DEFAULT_EXPENSE_CATEGORIES: [(&str, &str, &str); 10] = [
    (
        "default-expense-food",
        "Alimentación",
        "Supermercado, comida y bebidas.",
    ),
    (
        "default-expense-housing",
        "Vivienda",
        "Alquiler, expensas y mantenimiento del hogar.",
    ),
    (
        "default-expense-services",
        "Servicios",
        "Luz, gas, agua, internet y telefonía.",
    ),
    (
        "default-expense-transport",
        "Transporte",
        "Transporte público, combustible y mantenimiento vehicular.",
    ),
    (
        "default-expense-health",
        "Salud",
        "Consultas, medicamentos y cobertura médica.",
    ),
    (
        "default-expense-education",
        "Educación",
        "Cursos, cuotas y materiales educativos.",
    ),
    (
        "default-expense-entertainment",
        "Entretenimiento",
        "Salidas, suscripciones y actividades recreativas.",
    ),
    (
        "default-expense-clothing",
        "Indumentaria",
        "Ropa, calzado y accesorios.",
    ),
    (
        "default-expense-taxes",
        "Impuestos y comisiones",
        "Impuestos, tasas y comisiones bancarias.",
    ),
    (
        "default-expense-other",
        "Otros",
        "Gastos que no corresponden a otra categoría.",
    ),
];

pub(crate) fn ensure_default_finance_categories(
    connection: &Connection,
) -> Result<(), rusqlite::Error> {
    for (id, name, description) in DEFAULT_EXPENSE_CATEGORIES {
        connection.execute(
            "INSERT OR IGNORE INTO finance_categories (id,name,kind,parent_id,active,description,created_at,updated_at)
             SELECT ?1,?2,'expense',NULL,1,?3,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP
             WHERE NOT EXISTS (
                 SELECT 1 FROM finance_categories
                 WHERE kind='expense' AND lower(trim(name))=lower(trim(?2))
             )",
            params![id, name, description],
        )?;
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeLibraryDatabasePayload {
    pub library_path: String,
    pub android_directory_uri: Option<String>,
}

pub struct LibraryDatabaseState {
    #[cfg(target_os = "android")]
    handle: std::sync::Mutex<Option<PluginHandle<Wry>>>,
}

#[cfg(target_os = "android")]
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MobileImportResult {
    ok: bool,
    error: Option<String>,
}

// ---------- Connections kept for the next command ----------

/// A connection to a library database that goes back to a small pool when
/// dropped, so the next command of a burst (opening Finanzas asks several)
/// reuses it instead of opening and configuring another. It goes back only
/// without an open transaction; idle ones close after [`POOL_IDLE`], and
/// [`release_connections`] closes them at once before the file is replaced
/// (a connection open on Windows keeps the file from being renamed).
pub struct LibraryConnection {
    connection: Option<Connection>,
    file: String,
}

impl std::ops::Deref for LibraryConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.connection.as_ref().expect("connection kept until dropped")
    }
}

impl std::ops::DerefMut for LibraryConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        self.connection.as_mut().expect("connection kept until dropped")
    }
}

impl Drop for LibraryConnection {
    fn drop(&mut self) {
        let Some(connection) = self.connection.take() else { return };
        if !connection.is_autocommit() {
            return;
        }
        if let Ok(mut pool) = pool().lock() {
            let idle = pool.entry(std::mem::take(&mut self.file)).or_default();
            if idle.len() < POOL_PER_FILE {
                idle.push((connection, std::time::Instant::now()));
            }
        }
    }
}

impl LibraryConnection {
    fn new(connection: Connection, file: &Path) -> Self {
        Self { connection: Some(connection), file: file.to_string_lossy().into_owned() }
    }

    /// The connection itself, for a holder that keeps it; it does not go
    /// back to the pool.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn into_inner(mut self) -> Connection {
        self.connection.take().expect("connection kept until dropped")
    }
}

/// Idle connections kept per database file.
const POOL_PER_FILE: usize = 3;
/// An idle connection closes after this long without use.
const POOL_IDLE: std::time::Duration = std::time::Duration::from_secs(20);

type Pool = std::collections::HashMap<String, Vec<(Connection, std::time::Instant)>>;

fn pool() -> &'static std::sync::Mutex<Pool> {
    static POOL: std::sync::OnceLock<std::sync::Mutex<Pool>> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        // Idle connections close on their own: no file stays open for long.
        crate::host::async_runtime::every("database-pool", POOL_IDLE, POOL_IDLE, close_idle_connections);
        Default::default()
    })
}

/// An idle connection to `file`, if there is a recent one.
fn take_pooled(file: &Path) -> Option<LibraryConnection> {
    let mut pool = pool().lock().ok()?;
    let idle = pool.get_mut(file.to_string_lossy().as_ref())?;
    while let Some((connection, since)) = idle.pop() {
        if since.elapsed() < POOL_IDLE {
            return Some(LibraryConnection::new(connection, file));
        }
    }
    None
}

fn close_idle_connections() {
    if let Ok(mut pool) = pool().lock() {
        for idle in pool.values_mut() {
            idle.retain(|(_, since)| since.elapsed() < POOL_IDLE);
        }
        pool.retain(|_, idle| !idle.is_empty());
    }
}

/// Closes the idle connections to the database at `file` (before the file
/// is replaced or its folder renamed).
pub(crate) fn release_connections(file: &Path) {
    if let Ok(mut pool) = pool().lock() {
        pool.remove(file.to_string_lossy().as_ref());
    }
}

/// Closes every idle connection (another library was opened, or memory is
/// short).
pub(crate) fn release_all_connections() {
    if let Ok(mut pool) = pool().lock() {
        pool.clear();
    }
}

/// Folder of the app's private storage that keeps the Android databases.
#[cfg(target_os = "android")]
const MOBILE_DATABASES_DIRECTORY: &str = "library-databases";

#[cfg(target_os = "android")]
pub fn open_mobile_library_connection(
    app: &crate::host::AppHandle,
    directory_uri: &str,
) -> Result<LibraryConnection, String> {
    if let Some(pooled) = mobile_database_path(app, directory_uri).ok().filter(|path| path.is_file()).and_then(|path| take_pooled(&path)) {
        return Ok(pooled);
    }
    let path = prepare_mobile_database(app, directory_uri)?;
    // A client works on its copy of the host's database.
    if crate::host_mirror::database_uri_is_copy(directory_uri) {
        return open_copy_database_file(&path).map(|connection| LibraryConnection::new(connection, &path));
    }
    let connection = Connection::open(&path)
        .map_err(|error| format!("No se pudo abrir la base SQLite de Android: {error}"))?;
    migrate(&connection).map_err(|error| format!("No se pudo migrar SQLite Android: {error}"))?;
    Ok(LibraryConnection::new(connection, &path))
}

/// Opens the database of a client's copy kept for the SAF folder `tree_uri`.
#[cfg(target_os = "android")]
pub(crate) fn open_mobile_copy_database(app: &crate::host::AppHandle, tree_uri: &str) -> Result<Connection, String> {
    let path = prepare_mobile_database(app, tree_uri)?;
    open_copy_database_file(&path)
}

/// Where the database of the Android library `directory_uri` lives: in the
/// app's private storage, for good, one folder per library (the SHA-256 of
/// its URI, which is never written in clear). SQLite works on it directly,
/// with WAL; nothing copies it back to the library's folder.
#[cfg(target_os = "android")]
pub(crate) fn mobile_database_path(app: &crate::host::AppHandle, directory_uri: &str) -> Result<PathBuf, String> {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(directory_uri.as_bytes());
    let name: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    let folder = app
        .path()
        .app_data_dir()
        .map_err(|_| "No se encontró el almacenamiento privado de Notia.".to_string())?
        .join(MOBILE_DATABASES_DIRECTORY)
        .join(name);
    fs::create_dir_all(&folder).map_err(|_| "No se pudo preparar la base SQLite de Android.".to_string())?;
    Ok(folder.join(DATABASE_FILE_NAME))
}

/// The private database of `directory_uri`. The first time, the database
/// the library kept in its folder (`.notia/notia.db`, from before it moved
/// to private storage) is imported once through SAF.
#[cfg(target_os = "android")]
fn prepare_mobile_database(app: &crate::host::AppHandle, directory_uri: &str) -> Result<PathBuf, String> {
    let path = mobile_database_path(app, directory_uri)?;
    if path.is_file() {
        return Ok(path);
    }
    let state = app
        .try_state::<LibraryDatabaseState>()
        .ok_or_else(|| "El adaptador SQLite Android no está disponible.".to_string())?;
    let guard = state
        .handle
        .lock()
        .map_err(|_| "No se pudo acceder al adaptador SQLite Android.".to_string())?;
    let handle = guard
        .as_ref()
        .ok_or_else(|| "El adaptador SQLite Android no está disponible.".to_string())?;
    let result = handle
        .run_mobile_plugin::<MobileImportResult>(
            "importDatabase",
            serde_json::json!({ "libraryUri": directory_uri, "targetPath": path.to_string_lossy() }),
        )
        .map_err(|error| format!("No se pudo preparar SQLite en Android: {error}"))?;
    if !result.ok {
        return Err(result.error.unwrap_or_else(|| {
            "No se pudo acceder a SQLite. Revisá el permiso de la carpeta de la biblioteca.".into()
        }));
    }
    Ok(path)
}

/// Opens the database of a client's copy at `path`, writable: the window
/// works on it, and its changes reach the host row by row (`sync_outbox`) on
/// the next sync.
pub(crate) fn open_copy_database_file(path: &Path) -> Result<Connection, String> {
    if !path.is_file() {
        return Err(COPY_WITHOUT_DATABASE.to_string());
    }
    let connection = Connection::open(path).map_err(|error| format!("No se pudo abrir la copia de la base de datos: {error}"))?;
    let connection = check_copy_snapshot(connection)?;
    migrate(&connection).map_err(|error| format!("No se pudo migrar la copia de la base de datos: {error}"))?;
    Ok(connection)
}

/// The database of a copy must hold the library's tables before it is
/// migrated: a missing one (the copy never got it) is created empty by the
/// platform, and migrating it would look like a new library.
fn check_copy_snapshot(connection: Connection) -> Result<Connection, String> {
    let has_users = connection
        .query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name='library_users'", [], |_| Ok(()))
        .optional()
        .map_err(|error| format!("No se pudo leer la copia de la base de datos: {error}"))?
        .is_some();
    if has_users {
        Ok(connection)
    } else {
        Err(COPY_WITHOUT_DATABASE.to_string())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeLibraryDatabaseResult {
    pub ok: bool,
    pub database_path: Option<String>,
    pub schema_version: Option<i64>,
    pub error: Option<String>,
}

fn database_path(library_path: &str) -> Result<PathBuf, String> {
    let trimmed_library_path = library_path.trim();
    if trimmed_library_path.is_empty() {
        return Err("La ruta de la librería es obligatoria.".to_string());
    }
    let library_root = Path::new(trimmed_library_path);
    if !library_root.is_dir() {
        return Err("La ruta de la librería no es un directorio válido.".to_string());
    }
    Ok(library_root.join(NOTIA_DIRECTORY).join(DATABASE_FILE_NAME))
}

fn table_has_column(
    connection: &Connection,
    table: &str,
    column: &str,
) -> Result<bool, rusqlite::Error> {
    connection
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info(?1) WHERE name=?2",
            params![table, column],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)
}

/// The workflow columns of schema 45, repaired however the version reads.
fn ensure_workflow_columns(connection: &Connection) -> Result<(), rusqlite::Error> {
    let transaction = connection.unchecked_transaction()?;
    for table in ["ai_actions", "ai_action_test_requests"] {
        if !table_has_column(&transaction, table, "workflow_json")? {
            transaction.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN workflow_json TEXT;"))?;
        }
    }
    transaction.commit()
}

/// Keeps a copy of a library with Finanzas movements before schema
/// `version` rewrites them, next to the database file. In-memory databases
/// and libraries without movements are not copied.
fn copy_before_finance_rework(connection: &Connection, version: i64) -> Result<(), rusqlite::Error> {
    let has_transactions = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='finance_transactions')",
            [],
            |row| row.get::<_, bool>(0),
        )?
        && connection.query_row("SELECT EXISTS(SELECT 1 FROM finance_transactions)", [], |row| {
            row.get::<_, bool>(0)
        })?;
    let Some(path) = connection.path().filter(|path| !path.is_empty() && *path != ":memory:") else {
        return Ok(());
    };
    let copy = format!("{path}.pre-v{version}.sqlite");
    if has_transactions && !Path::new(&copy).exists() {
        connection.execute("VACUUM INTO ?1", [copy])?;
    }
    Ok(())
}

/// Schema 36: Finanzas starts again with a simple model (see `finance.rs`).
/// The person agreed to lose what was loaded; a copy of the database stays
/// next to it (`.pre-v36.sqlite`). Every old table goes, with its entries in
/// the change log of the copies, and the new ones start with their default
/// categories and reserves.
fn rework_finance(connection: &Connection) -> Result<(), rusqlite::Error> {
    copy_before_finance_rework(connection, 36)?;
    connection.execute_batch("PRAGMA foreign_keys = OFF")?;
    let result = (|| {
        let transaction = connection.unchecked_transaction()?;
        let old_tables = {
            let mut statement = transaction.prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'finance\\_%' ESCAPE '\\'",
            )?;
            let names = statement.query_map([], |row| row.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
            names
        };
        for table in &old_tables {
            transaction.execute_batch(&format!("DROP TABLE IF EXISTS \"{table}\""))?;
        }
        let has_change_log: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='notia_row_changes')",
            [],
            |row| row.get(0),
        )?;
        if has_change_log {
            transaction.execute("DELETE FROM notia_row_changes WHERE table_name LIKE 'finance\\_%' ESCAPE '\\'", [])?;
        }
        transaction.execute_batch(FINANCE_SCHEMA)?;
        crate::finance::seed_defaults(&transaction)?;
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (36)", [])?;
        transaction.commit()
    })();
    connection.execute_batch("PRAGMA foreign_keys = ON")?;
    result
}

/// Version 40: Finanzas without accounts; every movement is just income or an
/// expense. SQLite cannot drop a column with a foreign key, so the movements
/// are copied to a table without `account_id` (with foreign keys off, as
/// SQLite asks for a rebuild) and the accounts go, with their entries in the
/// change log. Every other column, index and reference stays as it was.
fn drop_finance_accounts(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute_batch("PRAGMA foreign_keys = OFF")?;
    let result = (|| {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE finance_movements_v40 (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL CHECK (kind IN ('expense', 'income')),
                 name TEXT NOT NULL,
                 category_id TEXT REFERENCES finance_categories(id) ON DELETE SET NULL,
                 amount TEXT NOT NULL,
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 date TEXT NOT NULL,
                 service_id TEXT REFERENCES finance_services(id) ON DELETE SET NULL,
                 service_month TEXT,
                 card_purchase_id TEXT REFERENCES finance_card_purchases(id) ON DELETE SET NULL,
                 loan_id TEXT REFERENCES finance_loans(id) ON DELETE SET NULL,
                 installment_number INTEGER,
                 source TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 card_id TEXT REFERENCES finance_cards(id) ON DELETE SET NULL,
                 card_month TEXT
             );
             INSERT INTO finance_movements_v40
                 (id,kind,name,category_id,amount,currency,date,service_id,service_month,card_purchase_id,loan_id,installment_number,source,created_at,updated_at,card_id,card_month)
                 SELECT id,kind,name,category_id,amount,currency,date,service_id,service_month,card_purchase_id,loan_id,installment_number,source,created_at,updated_at,card_id,card_month
                 FROM finance_movements;
             DROP TABLE finance_movements;
             ALTER TABLE finance_movements_v40 RENAME TO finance_movements;
             CREATE INDEX idx_finance_movements_date ON finance_movements(date);
             CREATE UNIQUE INDEX idx_finance_movements_service_month
                 ON finance_movements(service_id, service_month) WHERE service_id IS NOT NULL;
             CREATE UNIQUE INDEX idx_finance_movements_card_installment
                 ON finance_movements(card_purchase_id, installment_number) WHERE card_purchase_id IS NOT NULL;
             CREATE UNIQUE INDEX idx_finance_movements_loan_installment
                 ON finance_movements(loan_id, installment_number) WHERE loan_id IS NOT NULL;
             CREATE UNIQUE INDEX idx_finance_movements_card_taxes
                 ON finance_movements(card_id, card_month) WHERE card_id IS NOT NULL;
             DROP TABLE finance_accounts;",
        )?;
        let has_change_log: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='notia_row_changes')",
            [],
            |row| row.get(0),
        )?;
        if has_change_log {
            transaction.execute("DELETE FROM notia_row_changes WHERE table_name='finance_accounts'", [])?;
        }
        // The copy keeps every reference it had: nothing points nowhere.
        let broken: i64 = transaction.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check('finance_movements')", [], |row| row.get(0))?;
        if broken > 0 {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
                Some(format!("version 40: {broken} movements point to rows that do not exist")),
            ));
        }
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (40)", [])?;
        transaction.commit()
    })();
    connection.execute_batch("PRAGMA foreign_keys = ON")?;
    result
}

/// The tables of Finanzas since schema 36.
const FINANCE_SCHEMA: &str = "
    CREATE TABLE finance_categories (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('expense', 'income')),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_accounts (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_cards (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_services (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        amount TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_loans (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        amount TEXT NOT NULL,
        installment_count INTEGER NOT NULL CHECK (installment_count BETWEEN 1 AND 600),
        first_month TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_card_purchases (
        id TEXT PRIMARY KEY,
        card_id TEXT NOT NULL REFERENCES finance_cards(id) ON DELETE CASCADE,
        name TEXT NOT NULL,
        category_id TEXT REFERENCES finance_categories(id) ON DELETE SET NULL,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        total TEXT NOT NULL,
        installment_count INTEGER NOT NULL CHECK (installment_count BETWEEN 1 AND 72),
        first_month TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_finance_card_purchases_card ON finance_card_purchases(card_id);
    CREATE TABLE finance_movements (
        id TEXT PRIMARY KEY,
        kind TEXT NOT NULL CHECK (kind IN ('expense', 'income')),
        name TEXT NOT NULL,
        category_id TEXT REFERENCES finance_categories(id) ON DELETE SET NULL,
        account_id TEXT REFERENCES finance_accounts(id) ON DELETE SET NULL,
        amount TEXT NOT NULL,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        date TEXT NOT NULL,
        service_id TEXT REFERENCES finance_services(id) ON DELETE SET NULL,
        service_month TEXT,
        card_purchase_id TEXT REFERENCES finance_card_purchases(id) ON DELETE SET NULL,
        loan_id TEXT REFERENCES finance_loans(id) ON DELETE SET NULL,
        installment_number INTEGER,
        source TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_finance_movements_date ON finance_movements(date);
    CREATE UNIQUE INDEX idx_finance_movements_service_month
        ON finance_movements(service_id, service_month) WHERE service_id IS NOT NULL;
    CREATE UNIQUE INDEX idx_finance_movements_card_installment
        ON finance_movements(card_purchase_id, installment_number) WHERE card_purchase_id IS NOT NULL;
    CREATE UNIQUE INDEX idx_finance_movements_loan_installment
        ON finance_movements(loan_id, installment_number) WHERE loan_id IS NOT NULL;
    CREATE TABLE finance_reserves (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        goal TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE TABLE finance_savings_movements (
        id TEXT PRIMARY KEY,
        reserve_id TEXT NOT NULL REFERENCES finance_reserves(id) ON DELETE CASCADE,
        kind TEXT NOT NULL CHECK (kind IN ('deposit', 'withdrawal')),
        amount TEXT NOT NULL,
        pesos TEXT,
        date TEXT NOT NULL,
        note TEXT NOT NULL DEFAULT '',
        source TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );
    CREATE INDEX idx_finance_savings_movements_date ON finance_savings_movements(date);
    CREATE TABLE finance_budgets (
        id TEXT PRIMARY KEY,
        category_id TEXT NOT NULL REFERENCES finance_categories(id) ON DELETE CASCADE,
        currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
        amount TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        UNIQUE (category_id, currency)
    );
    CREATE TABLE finance_budget_alerts (
        id TEXT PRIMARY KEY,
        budget_id TEXT NOT NULL REFERENCES finance_budgets(id) ON DELETE CASCADE,
        month TEXT NOT NULL,
        level INTEGER NOT NULL,
        sent_at TEXT NOT NULL
    );
    CREATE TABLE finance_applied_requests (
        request_id TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        result_json TEXT NOT NULL,
        applied_at TEXT NOT NULL
    );
";

/// How long a connection waits for another one that writes. Each module's
/// commands run on their own lane (`command_lanes`), so a wait only holds
/// that module; a sync that replaces every row of a copy in one transaction
/// can take several seconds on a phone, and a save that waits is better
/// than a save that fails with «database is locked».
const BUSY_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(15_000);

/// Settings of every connection to a library database:
/// - `journal_mode = WAL`: readers never wait for a writer, and a writer
///   waits only for another writer. It stays in the file; an in-memory
///   database answers `memory`.
/// - `synchronous = NORMAL`: with WAL, a power cut can lose the last
///   commits but never corrupts the file.
/// - `busy_timeout`: a writer waits up to 15 s for the previous one.
pub(crate) fn configure_connection(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.busy_timeout(BUSY_TIMEOUT)?;
    let mode: String = connection.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") && !mode.eq_ignore_ascii_case("memory") {
        log::warn!("[notia:database] the database kept journal mode {mode}");
    }
    connection.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
    // A row entering the outbox wakes the sync (`sync_signal`).
    crate::sync_signal::watch_outbox(connection);
    Ok(())
}

pub fn migrate(connection: &Connection) -> Result<i64, rusqlite::Error> {
    // Every command opens its connection: the schema is checked in full
    // once per database file and process, and again only when its schema
    // changed (another process, or a file replaced by the sync).
    let file = migrated_key(connection);
    if let Some(file) = &file {
        configure_connection(connection)?;
        let cookie = schema_cookie(connection)?;
        if migrated_files().lock().ok().and_then(|files| files.get(file).copied()) == Some(cookie) {
            return Ok(CURRENT_SCHEMA_VERSION);
        }
    }
    let version = migrate_to(connection, CURRENT_SCHEMA_VERSION)?;
    if let Some(file) = file {
        let cookie = schema_cookie(connection)?;
        if let Ok(mut files) = migrated_files().lock() {
            files.insert(file, cookie);
        }
    }
    Ok(version)
}

/// Database files already migrated by this process, with the schema cookie
/// (`PRAGMA schema_version`, which SQLite changes on every schema change)
/// they had right after.
fn migrated_files() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    static FILES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, i64>>> = std::sync::OnceLock::new();
    FILES.get_or_init(Default::default)
}

fn migrated_key(connection: &Connection) -> Option<String> {
    connection.path().filter(|path| !path.is_empty() && *path != ":memory:").map(str::to_owned)
}

fn schema_cookie(connection: &Connection) -> Result<i64, rusqlite::Error> {
    connection.query_row("PRAGMA schema_version", [], |row| row.get(0))
}

/// Forgets that the database at `path` was migrated: called after the file
/// is replaced, so the next connection checks the new one in full.
pub(crate) fn forget_migrated(path: &Path) {
    if let Ok(mut files) = migrated_files().lock() {
        files.retain(|file, _| Path::new(file) != path);
    }
}

/// Applies the migrations up to `target`. Only tests stop before the current
/// version, to build databases as older releases left them.
fn migrate_to(connection: &Connection, target: i64) -> Result<i64, rusqlite::Error> {
    configure_connection(connection)?;
    connection.execute_batch(
        "CREATE TABLE IF NOT EXISTS notia_schema_migrations (
             version INTEGER PRIMARY KEY,
             applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
         );",
    )?;
    let current_version: i64 = connection.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM notia_schema_migrations",
        [],
        |row| row.get(0),
    )?;
    if current_version < 2 && target >= 2 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_accounts (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, account_type TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                opening_balance TEXT NOT NULL DEFAULT '0', active INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_categories (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, kind TEXT NOT NULL,
                parent_id TEXT REFERENCES finance_categories(id), active INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_transactions (
                id TEXT PRIMARY KEY, transaction_type TEXT NOT NULL,
                amount TEXT NOT NULL, currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                effective_date TEXT NOT NULL, account_id TEXT NOT NULL REFERENCES finance_accounts(id),
                destination_account_id TEXT REFERENCES finance_accounts(id), category_id TEXT REFERENCES finance_categories(id),
                description TEXT NOT NULL DEFAULT '', source TEXT NOT NULL, status TEXT NOT NULL,
                source_artifact_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                deleted_at TEXT
            );
            CREATE TABLE IF NOT EXISTS finance_merchants (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, normalized_name TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_source_artifacts (
                id TEXT PRIMARY KEY, source_type TEXT NOT NULL, reference TEXT,
                raw_text TEXT, created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_date ON finance_transactions(effective_date);
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_account ON finance_transactions(account_id);
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_category ON finance_transactions(category_id);
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_status ON finance_transactions(status);
            INSERT OR IGNORE INTO finance_categories (id, name, kind, created_at, updated_at) VALUES
                ('category-other', 'Otros', 'expense', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP);
            INSERT INTO notia_schema_migrations (version) VALUES (2);",
        )?;
        transaction.commit()?;
    }
    if current_version < 3 && target >= 3 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_extraction_results (
                id TEXT PRIMARY KEY, source_artifact_id TEXT NOT NULL REFERENCES finance_source_artifacts(id),
                extractor TEXT NOT NULL, raw_result TEXT NOT NULL, confidence REAL,
                status TEXT NOT NULL, created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_receipts (
                id TEXT PRIMARY KEY, source_artifact_id TEXT NOT NULL UNIQUE REFERENCES finance_source_artifacts(id),
                receipt_type TEXT NOT NULL CHECK (receipt_type IN ('ticket', 'salary')),
                validation_status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_purchases (
                id TEXT PRIMARY KEY, transaction_id TEXT NOT NULL UNIQUE REFERENCES finance_transactions(id),
                merchant_id TEXT REFERENCES finance_merchants(id), observed_at TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')), total_amount TEXT NOT NULL,
                source_artifact_id TEXT REFERENCES finance_source_artifacts(id), created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_products (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, normalized_name TEXT NOT NULL UNIQUE,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_purchase_items (
                id TEXT PRIMARY KEY, purchase_id TEXT NOT NULL REFERENCES finance_purchases(id),
                product_id TEXT REFERENCES finance_products(id), original_description TEXT NOT NULL,
                normalized_description TEXT, quantity TEXT, unit_price TEXT, discount_amount TEXT,
                line_total TEXT NOT NULL, currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                category_id TEXT REFERENCES finance_categories(id), created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_salary_receipts (
                id TEXT PRIMARY KEY, period TEXT NOT NULL, payment_date TEXT, employer TEXT,
                gross_amount TEXT NOT NULL, deductions_total TEXT NOT NULL, net_amount TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')), account_id TEXT REFERENCES finance_accounts(id),
                transaction_id TEXT UNIQUE REFERENCES finance_transactions(id), source_artifact_id TEXT REFERENCES finance_source_artifacts(id),
                validation_status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                UNIQUE(period, employer)
            );
            CREATE TABLE IF NOT EXISTS finance_salary_concepts (
                id TEXT PRIMARY KEY, salary_receipt_id TEXT NOT NULL REFERENCES finance_salary_receipts(id),
                name TEXT NOT NULL, concept_type TEXT NOT NULL, amount TEXT NOT NULL, currency TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_savings_reserves (
                id TEXT PRIMARY KEY, name TEXT NOT NULL, currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                opening_balance TEXT NOT NULL DEFAULT '0', objective TEXT, active INTEGER NOT NULL DEFAULT 1,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_savings_movements (
                id TEXT PRIMARY KEY, reserve_id TEXT NOT NULL REFERENCES finance_savings_reserves(id),
                account_id TEXT REFERENCES finance_accounts(id), movement_type TEXT NOT NULL,
                amount TEXT NOT NULL, currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                effective_date TEXT NOT NULL, description TEXT NOT NULL DEFAULT '', reason TEXT,
                source TEXT NOT NULL, status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_investments (
                id TEXT PRIMARY KEY, account_id TEXT REFERENCES finance_accounts(id), name TEXT NOT NULL,
                asset_type TEXT NOT NULL, currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                active INTEGER NOT NULL DEFAULT 1, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_valuations (
                id TEXT PRIMARY KEY, investment_id TEXT NOT NULL REFERENCES finance_investments(id),
                valuation_date TEXT NOT NULL, amount TEXT NOT NULL, currency TEXT NOT NULL,
                source TEXT NOT NULL, created_at TEXT NOT NULL,
                UNIQUE(investment_id, valuation_date)
            );
            CREATE INDEX IF NOT EXISTS idx_finance_purchase_items_product ON finance_purchase_items(product_id);
            CREATE INDEX IF NOT EXISTS idx_finance_salary_period ON finance_salary_receipts(period);
            CREATE INDEX IF NOT EXISTS idx_finance_savings_date ON finance_savings_movements(effective_date);
            CREATE INDEX IF NOT EXISTS idx_finance_valuations_date ON finance_valuations(valuation_date);
            INSERT INTO notia_schema_migrations (version) VALUES (3);",
        )?;
        transaction.commit()?;
    }
    if current_version < 4 && target >= 4 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_savings_accounts (
                reserve_id TEXT NOT NULL REFERENCES finance_savings_reserves(id),
                account_id TEXT NOT NULL REFERENCES finance_accounts(id),
                created_at TEXT NOT NULL,
                PRIMARY KEY (reserve_id, account_id)
            );
            CREATE INDEX IF NOT EXISTS idx_finance_savings_accounts_account ON finance_savings_accounts(account_id);
            INSERT INTO notia_schema_migrations (version) VALUES (4);",
        )?;
        transaction.commit()?;
    }
    if current_version < 5 && target >= 5 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_savings_reserves ADD COLUMN ledger_account_id TEXT REFERENCES finance_accounts(id);
            INSERT OR IGNORE INTO finance_accounts (id,name,account_type,currency,opening_balance,active,created_at,updated_at)
                SELECT 'savings:' || id, name, 'savings_reserve', currency, '0', active, created_at, updated_at
                FROM finance_savings_reserves;
            UPDATE finance_savings_reserves SET ledger_account_id = 'savings:' || id WHERE ledger_account_id IS NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_savings_ledger_account ON finance_savings_reserves(ledger_account_id);
            INSERT INTO notia_schema_migrations (version) VALUES (5);",
        )?;
        transaction.commit()?;
    }
    if current_version < 6 && target >= 6 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN actor_user_id INTEGER;
            ALTER TABLE finance_savings_movements ADD COLUMN actor_user_id INTEGER;
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_actor ON finance_transactions(actor_user_id);
            CREATE INDEX IF NOT EXISTS idx_finance_savings_actor ON finance_savings_movements(actor_user_id);
            INSERT INTO notia_schema_migrations (version) VALUES (6);",
        )?;
        transaction.commit()?;
    }
    if current_version < 7 && target >= 7 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_transactions_source_artifact ON finance_transactions(source_artifact_id) WHERE source_artifact_id IS NOT NULL;
            CREATE INDEX IF NOT EXISTS idx_finance_accounts_active_currency ON finance_accounts(active, currency);
            CREATE INDEX IF NOT EXISTS idx_finance_categories_active_kind ON finance_categories(active, kind);
            INSERT INTO notia_schema_migrations (version) VALUES (7);",
        )?;
        transaction.commit()?;
    }
    if current_version < 8 && target >= 8 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN merchant_id TEXT REFERENCES finance_merchants(id);
            CREATE INDEX IF NOT EXISTS idx_finance_transactions_merchant ON finance_transactions(merchant_id);
            INSERT INTO notia_schema_migrations (version) VALUES (8);",
        )?;
        transaction.commit()?;
    }
    if current_version < 9 && target >= 9 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN operation_fingerprint TEXT;
            ALTER TABLE finance_transactions ADD COLUMN installment_id TEXT;
            ALTER TABLE finance_categories ADD COLUMN description TEXT;
            ALTER TABLE finance_source_artifacts ADD COLUMN content_hash TEXT;
            ALTER TABLE finance_source_artifacts ADD COLUMN deleted_at TEXT;
            ALTER TABLE finance_purchases ADD COLUMN subtotal_amount TEXT NOT NULL DEFAULT '0';
            ALTER TABLE finance_purchases ADD COLUMN discount_amount TEXT NOT NULL DEFAULT '0';
            ALTER TABLE finance_purchases ADD COLUMN tax_amount TEXT NOT NULL DEFAULT '0';
            ALTER TABLE finance_purchases ADD COLUMN validation_status TEXT NOT NULL DEFAULT 'pending';
            ALTER TABLE finance_savings_movements ADD COLUMN linked_transaction_id TEXT REFERENCES finance_transactions(id);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_transactions_fingerprint
                ON finance_transactions(operation_fingerprint)
                WHERE operation_fingerprint IS NOT NULL AND deleted_at IS NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_artifacts_content_hash
                ON finance_source_artifacts(content_hash)
                WHERE content_hash IS NOT NULL;
            CREATE TABLE IF NOT EXISTS finance_price_observations (
                id TEXT PRIMARY KEY,
                purchase_item_id TEXT NOT NULL REFERENCES finance_purchase_items(id),
                product_id TEXT NOT NULL REFERENCES finance_products(id),
                merchant_id TEXT REFERENCES finance_merchants(id),
                observed_at TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                quantity TEXT NOT NULL,
                unit_price TEXT NOT NULL,
                discount_amount TEXT NOT NULL DEFAULT '0',
                final_amount TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending', 'confirmed', 'corrected', 'discarded')),
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_finance_prices_product_date
                ON finance_price_observations(product_id, observed_at DESC);
            CREATE INDEX IF NOT EXISTS idx_finance_prices_merchant_date
                ON finance_price_observations(merchant_id, observed_at DESC);
            CREATE TABLE IF NOT EXISTS finance_installment_plans (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL REFERENCES finance_accounts(id),
                merchant_id TEXT REFERENCES finance_merchants(id),
                description TEXT NOT NULL,
                purchase_date TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                total_amount TEXT NOT NULL,
                installment_count INTEGER NOT NULL CHECK (installment_count > 0 AND installment_count <= 120),
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS finance_installments (
                id TEXT PRIMARY KEY,
                plan_id TEXT NOT NULL REFERENCES finance_installment_plans(id),
                installment_number INTEGER NOT NULL,
                due_date TEXT NOT NULL,
                amount TEXT NOT NULL,
                status TEXT NOT NULL CHECK (status IN ('pending', 'confirmed', 'corrected', 'discarded')),
                transaction_id TEXT UNIQUE REFERENCES finance_transactions(id),
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(plan_id, installment_number)
            );
            CREATE INDEX IF NOT EXISTS idx_finance_installments_due ON finance_installments(due_date, status);
            INSERT INTO notia_schema_migrations (version) VALUES (9);",
        )?;
        transaction.commit()?;
    }
    if current_version < 10 && target >= 10 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_credit_card_statements (
                id TEXT PRIMARY KEY,
                account_id TEXT NOT NULL REFERENCES finance_accounts(id),
                issuer TEXT NOT NULL,
                card_last_four TEXT,
                period TEXT NOT NULL,
                closing_date TEXT NOT NULL,
                due_date TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                previous_balance TEXT NOT NULL DEFAULT '0',
                payments_amount TEXT NOT NULL DEFAULT '0',
                credits_amount TEXT NOT NULL DEFAULT '0',
                purchases_amount TEXT NOT NULL DEFAULT '0',
                fees_amount TEXT NOT NULL DEFAULT '0',
                interest_amount TEXT NOT NULL DEFAULT '0',
                taxes_amount TEXT NOT NULL DEFAULT '0',
                total_due TEXT NOT NULL,
                minimum_payment TEXT,
                source_artifact_id TEXT NOT NULL UNIQUE REFERENCES finance_source_artifacts(id),
                validation_status TEXT NOT NULL CHECK (validation_status IN ('pending','confirmed','corrected')),
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                UNIQUE(account_id, period, currency)
            );
            CREATE TABLE IF NOT EXISTS finance_credit_card_statement_items (
                id TEXT PRIMARY KEY,
                statement_id TEXT NOT NULL REFERENCES finance_credit_card_statements(id),
                transaction_id TEXT UNIQUE REFERENCES finance_transactions(id),
                purchase_date TEXT NOT NULL,
                description TEXT NOT NULL,
                amount TEXT NOT NULL,
                currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                item_type TEXT NOT NULL CHECK (item_type IN ('purchase','fee','interest','tax','payment','credit')),
                installment_number INTEGER,
                installment_count INTEGER,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_finance_card_statements_period
                ON finance_credit_card_statements(period, account_id);
            CREATE INDEX IF NOT EXISTS idx_finance_card_statement_items_date
                ON finance_credit_card_statement_items(purchase_date, statement_id);
            INSERT INTO notia_schema_migrations (version) VALUES (10);",
        )?;
        transaction.commit()?;
    }
    if current_version < 11 && target >= 11 {
        let transaction = connection.unchecked_transaction()?;
        ensure_default_finance_categories(&transaction)?;
        transaction.execute(
            "INSERT INTO notia_schema_migrations (version) VALUES (11)",
            [],
        )?;
        transaction.commit()?;
    }
    if current_version < 12 && target >= 12 {
        let transaction = connection.unchecked_transaction()?;
        ensure_default_finance_categories(&transaction)?;
        transaction.execute(
            "INSERT INTO notia_schema_migrations (version) VALUES (12)",
            [],
        )?;
        transaction.commit()?;
    }
    if current_version < 13 && target >= 13 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_salary_receipts ADD COLUMN signed_document INTEGER NOT NULL DEFAULT 0;
             INSERT INTO notia_schema_migrations (version) VALUES (13);",
        )?;
        transaction.commit()?;
    }
    if current_version < 14 && target >= 14 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "DROP INDEX IF EXISTS idx_finance_transactions_source_artifact;
             CREATE INDEX IF NOT EXISTS idx_finance_transactions_source_artifact
                ON finance_transactions(source_artifact_id) WHERE source_artifact_id IS NOT NULL;
             INSERT INTO notia_schema_migrations (version) VALUES (14);",
        )?;
        transaction.commit()?;
    }
    if current_version < 15 && target >= 15 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_roles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                normalized_name TEXT NOT NULL UNIQUE,
                sort_order INTEGER NOT NULL DEFAULT 1000,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_library_roles_order
                ON library_roles(sort_order, created_at, id);
            CREATE UNIQUE INDEX IF NOT EXISTS idx_library_roles_normalized_name_ci
                ON library_roles(lower(normalized_name));
            INSERT OR IGNORE INTO library_roles
                (id, name, normalized_name, sort_order, created_at, updated_at)
            VALUES
                ('role-owner', 'Owner', 'owner', 0, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
                ('role-family', 'Family', 'family', 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
                ('role-guest', 'Guest', 'guest', 2, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP);
            CREATE TABLE IF NOT EXISTS library_users (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                normalized_name TEXT NOT NULL UNIQUE,
                role_id TEXT NOT NULL REFERENCES library_roles(id),
                password_hash TEXT,
                telegram_user_id INTEGER UNIQUE,
                telegram_chat_id INTEGER,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE UNIQUE INDEX IF NOT EXISTS idx_library_users_telegram_chat
                ON library_users(telegram_chat_id)
                WHERE telegram_chat_id IS NOT NULL;
            CREATE UNIQUE INDEX IF NOT EXISTS idx_library_users_normalized_name_ci
                ON library_users(lower(normalized_name));
            INSERT OR IGNORE INTO library_users
                (id, name, normalized_name, role_id, password_hash, created_at, updated_at)
            VALUES
                ('user-owner', 'Owner', 'owner', 'role-owner', NULL, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP);
            INSERT INTO notia_schema_migrations (version) VALUES (15);",
        )?;
        transaction.commit()?;
    }
    if current_version < 16 && target >= 16 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_user_contexts (
                user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                context_tag TEXT NOT NULL CHECK (length(trim(context_tag)) > 0),
                PRIMARY KEY (user_id, context_tag)
            );
            CREATE INDEX IF NOT EXISTS idx_library_user_contexts_tag
                ON library_user_contexts(context_tag);
            INSERT INTO notia_schema_migrations (version) VALUES (16);",
        )?;
        transaction.commit()?;
    }
    if current_version < 17 && target >= 17 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN actor_library_user_id TEXT;
             ALTER TABLE finance_savings_movements ADD COLUMN actor_library_user_id TEXT;
             CREATE INDEX IF NOT EXISTS idx_finance_transactions_actor_library ON finance_transactions(actor_library_user_id);
             CREATE INDEX IF NOT EXISTS idx_finance_savings_actor_library ON finance_savings_movements(actor_library_user_id);
             INSERT INTO notia_schema_migrations (version) VALUES (17);",
        )?;
        transaction.commit()?;
    }
    if current_version < 18 && target >= 18 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_services (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                 normalized_name TEXT NOT NULL,
                 category_id TEXT NOT NULL REFERENCES finance_categories(id),
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 expected_amount TEXT NOT NULL,
                 due_day INTEGER CHECK (due_day IS NULL OR due_day BETWEEN 1 AND 31),
                 default_account_id TEXT REFERENCES finance_accounts(id),
                 provider TEXT,
                 normalized_provider TEXT,
                 modality TEXT NOT NULL CHECK (modality IN ('fixed', 'variable')),
                 active INTEGER NOT NULL DEFAULT 1,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_services_name_provider
                 ON finance_services(normalized_name, COALESCE(normalized_provider, ''));
             CREATE INDEX IF NOT EXISTS idx_finance_services_category ON finance_services(category_id);
             CREATE INDEX IF NOT EXISTS idx_finance_services_active ON finance_services(active);
             CREATE TABLE IF NOT EXISTS finance_service_occurrences (
                 id TEXT PRIMARY KEY,
                 service_id TEXT NOT NULL REFERENCES finance_services(id) ON DELETE CASCADE,
                 period TEXT NOT NULL CHECK (period GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]'),
                 expected_amount TEXT NOT NULL,
                 paid_amount TEXT,
                 effective_date TEXT,
                 status TEXT NOT NULL CHECK (status IN ('pending', 'current', 'accepted', 'rejected', 'discarded', 'failed', 'outdated')),
                 transaction_id TEXT REFERENCES finance_transactions(id),
                 artifact_id TEXT REFERENCES finance_source_artifacts(id),
                 source_reference TEXT,
                 raw_source TEXT,
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 UNIQUE(service_id, period)
             );
             CREATE INDEX IF NOT EXISTS idx_finance_service_occurrences_period ON finance_service_occurrences(period);
             CREATE INDEX IF NOT EXISTS idx_finance_service_occurrences_status ON finance_service_occurrences(status);
             CREATE TABLE IF NOT EXISTS finance_service_occurrence_versions (
                 id TEXT PRIMARY KEY,
                 occurrence_id TEXT NOT NULL REFERENCES finance_service_occurrences(id) ON DELETE CASCADE,
                 version_number INTEGER NOT NULL,
                 expected_amount TEXT NOT NULL,
                 paid_amount TEXT,
                 effective_date TEXT,
                 status TEXT NOT NULL,
                 transaction_id TEXT,
                 artifact_id TEXT,
                 source_reference TEXT,
                 raw_source TEXT,
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 reason TEXT,
                 created_at TEXT NOT NULL,
                 UNIQUE(occurrence_id, version_number)
             );
             CREATE TABLE IF NOT EXISTS finance_service_invoices (
                 id TEXT PRIMARY KEY,
                 service_id TEXT REFERENCES finance_services(id) ON DELETE SET NULL,
                 period TEXT NOT NULL,
                 due_date TEXT,
                 provider TEXT,
                 amount TEXT NOT NULL,
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 transaction_id TEXT REFERENCES finance_transactions(id),
                 artifact_id TEXT REFERENCES finance_source_artifacts(id),
                 validation_status TEXT NOT NULL CHECK (validation_status IN ('pending', 'valid', 'invalid', 'duplicate')),
                 source_reference TEXT,
                 raw_extraction TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
              CREATE INDEX IF NOT EXISTS idx_finance_service_invoices_period ON finance_service_invoices(period);
              CREATE INDEX IF NOT EXISTS idx_finance_service_invoices_service ON finance_service_invoices(service_id);
              CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_service_invoices_artifact ON finance_service_invoices(artifact_id) WHERE artifact_id IS NOT NULL;
             CREATE TABLE IF NOT EXISTS finance_audit_runs (
                 id TEXT PRIMARY KEY,
                 period TEXT NOT NULL,
                 trigger_fingerprint TEXT NOT NULL UNIQUE,
                 status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'completed', 'failed', 'outdated')),
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 reason TEXT,
                 error_message TEXT,
                 created_at TEXT NOT NULL,
                 completed_at TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_finance_audit_runs_period_status ON finance_audit_runs(period, status);
             CREATE TABLE IF NOT EXISTS finance_audit_proposals (
                 id TEXT PRIMARY KEY,
                 audit_run_id TEXT NOT NULL REFERENCES finance_audit_runs(id) ON DELETE CASCADE,
                 proposal_type TEXT NOT NULL,
                 status TEXT NOT NULL CHECK (status IN ('pending', 'accepted', 'rejected', 'cancelled', 'outdated', 'failed')),
                 rule_key TEXT NOT NULL,
                 data_fingerprint TEXT NOT NULL,
                 service_id TEXT REFERENCES finance_services(id) ON DELETE SET NULL,
                 period TEXT NOT NULL,
                 reason TEXT NOT NULL,
                 current_data TEXT NOT NULL,
                 suggested_change TEXT NOT NULL,
                 evidence TEXT,
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 decided_at TEXT,
                 UNIQUE(rule_key, data_fingerprint)
             );
             CREATE INDEX IF NOT EXISTS idx_finance_audit_proposals_status ON finance_audit_proposals(status);
             CREATE INDEX IF NOT EXISTS idx_finance_audit_proposals_period ON finance_audit_proposals(period);
             CREATE TABLE IF NOT EXISTS finance_audit_decisions (
                 id TEXT PRIMARY KEY,
                 proposal_id TEXT NOT NULL REFERENCES finance_audit_proposals(id) ON DELETE CASCADE,
                 decision TEXT NOT NULL CHECK (decision IN ('accepted', 'rejected', 'cancelled', 'outdated')),
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 created_at TEXT NOT NULL
             );
             ALTER TABLE finance_transactions ADD COLUMN service_id TEXT REFERENCES finance_services(id);
             ALTER TABLE finance_purchases ADD COLUMN service_id TEXT REFERENCES finance_services(id);
             CREATE INDEX IF NOT EXISTS idx_finance_transactions_service ON finance_transactions(service_id);
             CREATE INDEX IF NOT EXISTS idx_finance_purchases_service ON finance_purchases(service_id);
             INSERT INTO notia_schema_migrations (version) VALUES (18);",
        )?;
        transaction.commit()?;
    }
    if current_version < 19 && target >= 19 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN source_reference TEXT;
             ALTER TABLE finance_transactions ADD COLUMN raw_source TEXT;
             UPDATE finance_service_occurrences
                SET transaction_id=NULL
              WHERE transaction_id IS NOT NULL
                AND id NOT IN (SELECT MAX(id) FROM finance_service_occurrences WHERE transaction_id IS NOT NULL GROUP BY transaction_id);
             CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_service_occurrences_transaction
                 ON finance_service_occurrences(transaction_id) WHERE transaction_id IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_finance_audit_proposals_rule_period
                 ON finance_audit_proposals(rule_key, period);
             INSERT INTO notia_schema_migrations (version) VALUES (19);",
        )?;
        transaction.commit()?;
    }
    if current_version < 20 && target >= 20 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_relation_repairs (
                 id TEXT PRIMARY KEY,
                 operation_id TEXT NOT NULL UNIQUE,
                 relation_type TEXT NOT NULL CHECK (relation_type IN ('purchase-transaction','statement-item-transaction','savings-movement-transaction')),
                 relation_id TEXT NOT NULL,
                 previous_transaction_id TEXT,
                 new_transaction_id TEXT,
                 actor_library_user_id TEXT,
                 source TEXT NOT NULL,
                 reason TEXT,
                 created_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_finance_relation_repairs_target
                 ON finance_relation_repairs(relation_type, relation_id, created_at);
             INSERT INTO notia_schema_migrations (version) VALUES (20);",
        )?;
        transaction.commit()?;
    }
    if current_version < 21 && target >= 21 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_inventory (
                 path TEXT PRIMARY KEY,
                 entry_type TEXT NOT NULL CHECK (entry_type IN ('folder', 'file')),
                 name TEXT NOT NULL,
                 parent_path TEXT,
                 size_bytes INTEGER,
                 modified_at INTEGER,
                 revision INTEGER NOT NULL DEFAULT 0,
                 generation INTEGER NOT NULL DEFAULT 0,
                 indexed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE INDEX IF NOT EXISTS idx_library_inventory_parent ON library_inventory(parent_path);
             CREATE INDEX IF NOT EXISTS idx_library_inventory_type ON library_inventory(entry_type);
             CREATE INDEX IF NOT EXISTS idx_library_inventory_generation ON library_inventory(generation);
             INSERT INTO notia_schema_migrations (version) VALUES (21);",
        )?;
        transaction.commit()?;
    }
    if current_version < 22 && target >= 22 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS library_inventory_staging (
                 path TEXT PRIMARY KEY,
                 entry_type TEXT NOT NULL CHECK (entry_type IN ('folder', 'file')),
                 name TEXT NOT NULL,
                 parent_path TEXT,
                 size_bytes INTEGER,
                 modified_at INTEGER,
                 revision INTEGER NOT NULL DEFAULT 0,
                 generation INTEGER NOT NULL,
                 indexed_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP
             );
             CREATE INDEX IF NOT EXISTS idx_library_inventory_staging_generation
                 ON library_inventory_staging(generation);
             CREATE TABLE IF NOT EXISTS library_inventory_state (
                 id INTEGER PRIMARY KEY CHECK (id = 1),
                 active_generation INTEGER NOT NULL DEFAULT 0,
                 staging_generation INTEGER
             );
             INSERT OR IGNORE INTO library_inventory_state(id, active_generation)
                 VALUES (1, 0);
             INSERT INTO notia_schema_migrations (version) VALUES (22);",
        )?;
        transaction.commit()?;
    }
    if current_version < 23 && target >= 23 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS backend_operation_journal (
                 library_user_id TEXT NOT NULL,
                 idempotency_key TEXT NOT NULL,
                 record_json TEXT NOT NULL,
                 updated_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP,
                 PRIMARY KEY (library_user_id, idempotency_key)
             );
             CREATE INDEX IF NOT EXISTS idx_backend_operation_journal_updated
                 ON backend_operation_journal(updated_at);
             INSERT INTO notia_schema_migrations (version) VALUES (23);",
        )?;
        transaction.commit()?;
    }
    if current_version < 24 && target >= 24 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS routine_routines (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                 position INTEGER NOT NULL,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_routine_routines_owner
                 ON routine_routines(owner_user_id, position);
             CREATE TABLE IF NOT EXISTS routine_tasks (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 routine_id TEXT NOT NULL REFERENCES routine_routines(id) ON DELETE CASCADE,
                 name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                 category TEXT NOT NULL,
                 days TEXT NOT NULL,
                 notes TEXT NOT NULL DEFAULT '',
                 status TEXT NOT NULL CHECK (status IN ('active', 'paused')),
                 position INTEGER NOT NULL,
                 deleted_at TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_routine_tasks_owner
                 ON routine_tasks(owner_user_id, routine_id, position);
             CREATE TABLE IF NOT EXISTS routine_completions (
                 task_id TEXT NOT NULL REFERENCES routine_tasks(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 completed_at TEXT NOT NULL,
                 PRIMARY KEY (task_id, date)
             );
             CREATE INDEX IF NOT EXISTS idx_routine_completions_date
                 ON routine_completions(date);
             CREATE TABLE IF NOT EXISTS routine_goals (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 category TEXT NOT NULL,
                 goal INTEGER NOT NULL CHECK (goal BETWEEN 1 AND 10),
                 updated_at TEXT NOT NULL,
                 PRIMARY KEY (owner_user_id, category)
             );
             INSERT INTO notia_schema_migrations (version) VALUES (24);",
        )?;
        transaction.commit()?;
    }
    if current_version < 25 && target >= 25 {
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS agenda_events (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 start_minute INTEGER NOT NULL CHECK (start_minute BETWEEN 0 AND 1425),
                 end_minute INTEGER NOT NULL CHECK (end_minute > start_minute AND end_minute <= 1440),
                 title TEXT NOT NULL CHECK (length(trim(title)) > 0),
                 priority TEXT NOT NULL CHECK (priority IN ('urgent', 'high', 'medium', 'low')),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agenda_events_owner_date
                 ON agenda_events(owner_user_id, date, start_minute);
             CREATE TABLE IF NOT EXISTS agenda_notes (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 text TEXT NOT NULL CHECK (length(trim(text)) > 0),
                 done_on TEXT,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_agenda_notes_owner
                 ON agenda_notes(owner_user_id, done_on);
             INSERT INTO notia_schema_migrations (version) VALUES (25);",
        )?;
        transaction.commit()?;
    }
    if current_version < 26 && target >= 26 {
        copy_before_finance_rework(connection, 26)?;
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_transactions ADD COLUMN purchase_date TEXT;
             CREATE TABLE IF NOT EXISTS finance_review_items (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 subject_key TEXT NOT NULL,
                 status TEXT NOT NULL CHECK (status IN ('pending', 'resolved', 'dismissed')),
                 question TEXT NOT NULL,
                 options_json TEXT NOT NULL,
                 subject_json TEXT NOT NULL,
                 resolution TEXT,
                 created_at TEXT NOT NULL,
                 resolved_at TEXT,
                 UNIQUE(kind, subject_key)
             );
             CREATE INDEX IF NOT EXISTS idx_finance_review_items_status
                 ON finance_review_items(status, created_at);
             CREATE TABLE IF NOT EXISTS finance_merchant_aliases (
                 normalized_alias TEXT PRIMARY KEY,
                 merchant_id TEXT NOT NULL REFERENCES finance_merchants(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS finance_product_aliases (
                 normalized_alias TEXT PRIMARY KEY,
                 product_id TEXT NOT NULL REFERENCES finance_products(id) ON DELETE CASCADE
             );
             CREATE TABLE IF NOT EXISTS finance_link_log (
                 id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 subject_id TEXT NOT NULL,
                 target_id TEXT NOT NULL,
                 summary TEXT NOT NULL,
                 created_at TEXT NOT NULL,
                 undone_at TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_finance_link_log_target
                 ON finance_link_log(target_id, undone_at);
             DROP TABLE IF EXISTS finance_audit_decisions;
             DROP TABLE IF EXISTS finance_audit_proposals;
             DROP TABLE IF EXISTS finance_audit_runs;
             DROP TABLE IF EXISTS finance_relation_repairs;
             DROP TABLE IF EXISTS finance_valuations;
             DROP TABLE IF EXISTS finance_investments;",
        )?;
        // Version 26 also rewrote the movements of the old model; schema 36
        // starts Finanzas again, so that data is not converted any more.
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (26)", [])?;
        transaction.commit()?;
    }
    if current_version < 27 && target >= 27 {
        // Which Google Calendar event each Agenda event is, and both sides as
        // they were at the last sync. `event_id` has no foreign key: a link
        // whose event is gone tells the sync to delete it in Google.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS agenda_google_links (
                 account_email TEXT NOT NULL,
                 google_event_id TEXT NOT NULL,
                 event_id TEXT NOT NULL,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 ical_uid TEXT,
                 google_updated TEXT NOT NULL,
                 notia_fingerprint TEXT NOT NULL,
                 synced_at TEXT NOT NULL,
                 PRIMARY KEY (account_email, google_event_id)
             );
             CREATE UNIQUE INDEX IF NOT EXISTS idx_agenda_google_links_event
                 ON agenda_google_links(event_id);
             INSERT INTO notia_schema_migrations (version) VALUES (27);",
        )?;
        transaction.commit()?;
    }
    if current_version < 28 && target >= 28 {
        // AI actions and their runs. A run keeps the name and kind of its
        // action and has no foreign key: the history outlives the action.
        // One scheduled run per occurrence, whichever instance planned it.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_actions (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                 prompt TEXT NOT NULL,
                 kind TEXT NOT NULL CHECK (kind IN ('reminder', 'one-shot', 'recurring')),
                 schedule_json TEXT NOT NULL,
                 time_zone TEXT NOT NULL,
                 enabled INTEGER NOT NULL,
                 active_since INTEGER NOT NULL,
                 builtin TEXT,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS ai_action_runs (
                 id TEXT PRIMARY KEY,
                 action_id TEXT,
                 action_name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 scheduled_for INTEGER NOT NULL,
                 created_at INTEGER NOT NULL,
                 started_at INTEGER,
                 finished_at INTEGER,
                 status TEXT NOT NULL CHECK (status IN ('pending', 'running', 'success', 'failed', 'skipped')),
                 error TEXT,
                 output_summary TEXT,
                 trigger TEXT NOT NULL CHECK (trigger IN ('scheduled', 'manual', 'retry', 'test')),
                 retry_of TEXT,
                 runner TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_ai_action_runs_scheduled
                 ON ai_action_runs(scheduled_for);
             CREATE INDEX IF NOT EXISTS idx_ai_action_runs_action
                 ON ai_action_runs(action_id, created_at);
             CREATE UNIQUE INDEX IF NOT EXISTS idx_ai_action_runs_occurrence
                 ON ai_action_runs(action_id, scheduled_for) WHERE trigger = 'scheduled';
             CREATE TABLE IF NOT EXISTS ai_action_meta (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );
             INSERT INTO notia_schema_migrations (version) VALUES (28);",
        )?;
        transaction.commit()?;
    }
    if current_version < 29 && target >= 29 {
        // Salud, per library user: one row of settings (profile, weight
        // goal and plan as JSON), weights and water by day, scale
        // measurements by day and the meals of each day.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS health_settings (
                 owner_user_id TEXT PRIMARY KEY REFERENCES library_users(id) ON DELETE CASCADE,
                 profile_json TEXT,
                 objective_json TEXT,
                 plan_json TEXT,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS health_weights (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 kg REAL NOT NULL CHECK (kg > 0),
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             CREATE TABLE IF NOT EXISTS health_measurements (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 weight REAL NOT NULL CHECK (weight > 0),
                 values_json TEXT NOT NULL,
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             CREATE TABLE IF NOT EXISTS health_water (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 ml INTEGER NOT NULL CHECK (ml >= 0),
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             CREATE TABLE IF NOT EXISTS health_meals (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 category TEXT NOT NULL CHECK (category IN ('desayuno', 'snack', 'almuerzo', 'merienda', 'cena')),
                 name TEXT NOT NULL CHECK (length(trim(name)) > 0),
                 kcal REAL NOT NULL CHECK (kcal >= 0),
                 protein_g REAL NOT NULL,
                 carbs_g REAL NOT NULL,
                 fat_g REAL NOT NULL,
                 fiber_g REAL NOT NULL,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_health_meals_owner_date
                 ON health_meals(owner_user_id, date);
             INSERT INTO notia_schema_migrations (version) VALUES (29);",
        )?;
        transaction.commit()?;
    }
    if current_version < 30 && target >= 30 {
        // A meal of Salud keeps the recipe of Recetas it was logged from.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE health_meals ADD COLUMN recipe_id TEXT;
             INSERT INTO notia_schema_migrations (version) VALUES (30);",
        )?;
        transaction.commit()?;
    }
    if current_version < 31 && target >= 31 {
        // Rutinas, per library user: the equipment they own and the session
        // in progress (settings), their routines and the finished workouts,
        // each as JSON decided by backend-core::gym.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS gym_settings (
                 owner_user_id TEXT PRIMARY KEY REFERENCES library_users(id) ON DELETE CASCADE,
                 owned_json TEXT NOT NULL DEFAULT '[]',
                 session_json TEXT,
                 updated_at INTEGER NOT NULL
             );
             CREATE TABLE IF NOT EXISTS gym_routines (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 position INTEGER NOT NULL,
                 routine_json TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_gym_routines_owner
                 ON gym_routines(owner_user_id, position);
             CREATE TABLE IF NOT EXISTS gym_workouts (
                 id TEXT PRIMARY KEY,
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 ended_at INTEGER NOT NULL,
                 workout_json TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_gym_workouts_owner_date
                 ON gym_workouts(owner_user_id, date);
             INSERT INTO notia_schema_migrations (version) VALUES (31);",
        )?;
        transaction.commit()?;
    }
    if current_version < 32 && target >= 32 {
        // AI tasks: the plan, steps, reviews and pending approval of each
        // task as JSON decided by backend-core::ai_tasks, kept a week.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_tasks (
                 id TEXT PRIMARY KEY,
                 status TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 task_json TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_ai_tasks_created
                 ON ai_tasks(created_at);
             INSERT INTO notia_schema_migrations (version) VALUES (32);",
        )?;
        transaction.commit()?;
    }
    if current_version < 33 && target >= 33 {
        // Salud: los pasos y los minutos de sueño de cada día, por usuario,
        // con su histórico como el peso.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS health_steps (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 steps INTEGER NOT NULL CHECK (steps >= 0),
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             CREATE TABLE IF NOT EXISTS health_sleep (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 minutes INTEGER NOT NULL CHECK (minutes > 0),
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             INSERT INTO notia_schema_migrations (version) VALUES (33);",
        )?;
        transaction.commit()?;
    }
    if current_version < 34 && target >= 34 {
        // Salud: el pulso promedio mientras dormía, del reloj, por la fecha
        // del sueño (el día en que se despertó).
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS health_sleep_heart (
                 owner_user_id TEXT NOT NULL REFERENCES library_users(id) ON DELETE CASCADE,
                 date TEXT NOT NULL,
                 bpm REAL NOT NULL CHECK (bpm > 0),
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (owner_user_id, date)
             );
             INSERT INTO notia_schema_migrations (version) VALUES (34);",
        )?;
        transaction.commit()?;
    }
    if current_version < 35 && target >= 35 {
        // Finanzas cargado a mano: lo que ya se aplicó de cada pedido (para
        // que la cola de la app no duplique nada), los presupuestos por
        // categoría con los avisos ya enviados, y los préstamos con sus
        // cuotas. Una cuota pagada apunta al gasto que la pagó.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS finance_applied_requests (
                 request_id TEXT PRIMARY KEY,
                 kind TEXT NOT NULL,
                 result_json TEXT NOT NULL,
                 applied_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS finance_budgets (
                 id TEXT PRIMARY KEY,
                 category_id TEXT NOT NULL REFERENCES finance_categories(id),
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 amount TEXT NOT NULL,
                 active INTEGER NOT NULL DEFAULT 1,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 UNIQUE (category_id, currency)
             );
             CREATE TABLE IF NOT EXISTS finance_budget_alerts (
                 id TEXT PRIMARY KEY,
                 budget_id TEXT NOT NULL REFERENCES finance_budgets(id) ON DELETE CASCADE,
                 month TEXT NOT NULL,
                 level INTEGER NOT NULL,
                 sent_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS finance_loans (
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL,
                 lender TEXT,
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 principal TEXT,
                 installment_count INTEGER NOT NULL CHECK (installment_count > 0 AND installment_count <= 600),
                 installment_amount TEXT NOT NULL,
                 first_due_date TEXT NOT NULL,
                 account_id TEXT REFERENCES finance_accounts(id),
                 notes TEXT,
                 active INTEGER NOT NULL DEFAULT 1,
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 deleted_at TEXT
             );
             CREATE TABLE IF NOT EXISTS finance_loan_installments (
                 id TEXT PRIMARY KEY,
                 loan_id TEXT NOT NULL REFERENCES finance_loans(id),
                 number INTEGER NOT NULL,
                 due_date TEXT NOT NULL,
                 expected_amount TEXT NOT NULL,
                 paid_amount TEXT,
                 paid_date TEXT,
                 transaction_id TEXT UNIQUE REFERENCES finance_transactions(id),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 UNIQUE (loan_id, number)
             );
             CREATE INDEX IF NOT EXISTS idx_finance_loan_installments_due
                 ON finance_loan_installments(due_date);
             INSERT INTO notia_schema_migrations (version) VALUES (35);",
        )?;
        transaction.commit()?;
    }
    if current_version < 36 && target >= 36 {
        rework_finance(connection)?;
    }
    if current_version < 37 && target >= 37 {
        // Un servicio es solo su nombre: lo que cuesta es lo de cada pago.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_services DROP COLUMN amount;
             ALTER TABLE finance_services DROP COLUMN currency;
             INSERT INTO notia_schema_migrations (version) VALUES (37);",
        )?;
        transaction.commit()?;
    }
    if current_version < 38 && target >= 38 {
        // Cada presupuesto con sus umbrales (amarillo al llegar, rojo al
        // pasar, en % del tope; los de antes quedan en 80 y 100). Se avisa al
        // cargar, no por Telegram: los avisos enviados ya no se guardan. Una
        // categoría con presupuesto no se borra (RESTRICT, antes CASCADE).
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE finance_budgets_v38 (
                 id TEXT PRIMARY KEY,
                 category_id TEXT NOT NULL REFERENCES finance_categories(id) ON DELETE RESTRICT,
                 currency TEXT NOT NULL CHECK (currency IN ('ARS', 'USD')),
                 amount TEXT NOT NULL,
                 warning_percent INTEGER NOT NULL DEFAULT 80 CHECK (warning_percent BETWEEN 1 AND 999),
                 over_percent INTEGER NOT NULL DEFAULT 100 CHECK (over_percent BETWEEN 1 AND 999),
                 created_at TEXT NOT NULL,
                 updated_at TEXT NOT NULL,
                 UNIQUE (category_id, currency),
                 CHECK (warning_percent <= over_percent)
             );
             INSERT INTO finance_budgets_v38 (id,category_id,currency,amount,created_at,updated_at)
                 SELECT id,category_id,currency,amount,created_at,updated_at FROM finance_budgets;
             DROP TABLE IF EXISTS finance_budget_alerts;
             DROP TABLE finance_budgets;
             ALTER TABLE finance_budgets_v38 RENAME TO finance_budgets;
             INSERT INTO notia_schema_migrations (version) VALUES (38);",
        )?;
        transaction.commit()?;
    }
    if current_version < 39 && target >= 39 {
        // Los impuestos del resumen de una tarjeta (sellos y otros cargos que
        // se suman a las cuotas): un pago por tarjeta y mes, con el importe
        // que tuvo, como el de un servicio.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "ALTER TABLE finance_movements ADD COLUMN card_id TEXT REFERENCES finance_cards(id) ON DELETE SET NULL;
             ALTER TABLE finance_movements ADD COLUMN card_month TEXT;
             CREATE UNIQUE INDEX IF NOT EXISTS idx_finance_movements_card_taxes
                 ON finance_movements(card_id, card_month) WHERE card_id IS NOT NULL;
             INSERT INTO notia_schema_migrations (version) VALUES (39);",
        )?;
        transaction.commit()?;
    }
    if current_version < 40 && target >= 40 {
        drop_finance_accounts(connection)?;
    }
    // 41 to 45 are the versions 34 to 38 of the original repository, which
    // this one had already used for Salud and Finanzas.
    if current_version < 41 && target >= 41 {
        // Captura de cambios (outbox) para sincronizar con el host fila por
        // fila; `ensure_capture` importa el registro anterior
        // (`notia_row_changes`) y crea los triggers.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(crate::sync_outbox::SCHEMA)?;
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (41)", [])?;
        transaction.commit()?;
    }
    if current_version < 42 && target >= 42 {
        // What a sync could not reconcile stays visible (`sync_outbox`).
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(crate::sync_outbox::CONFLICTS_SCHEMA)?;
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (42)", [])?;
        transaction.commit()?;
    }
    if current_version < 43 && target >= 43 {
        // The outbox keeps the row before the first unsent change, for
        // merging by columns (`sync_outbox::merge_rows`).
        let transaction = connection.unchecked_transaction()?;
        if !table_has_column(&transaction, "_sync_outbox", "base")? {
            transaction.execute_batch(crate::sync_outbox::BASE_COLUMN)?;
        }
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (43)", [])?;
        transaction.commit()?;
    }
    if current_version < 44 && target >= 44 {
        // «Probar» an AI action on a device that does not run the services:
        // the prompt waits here, travels with the sync, and the services
        // computer runs it (`ai_actions::tick`).
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS ai_action_test_requests (
                 run_id TEXT PRIMARY KEY,
                 prompt TEXT NOT NULL,
                 when_label TEXT NOT NULL,
                 created_at INTEGER NOT NULL
             );
             INSERT INTO notia_schema_migrations (version) VALUES (44);",
        )?;
        transaction.commit()?;
    }
    if current_version < 45 && target >= 45 {
        // Workflow runs: the state of each node as JSON decided by
        // backend-core::workflows::run, kept a week.
        let transaction = connection.unchecked_transaction()?;
        transaction.execute_batch(
            "CREATE TABLE IF NOT EXISTS workflow_runs (
                 id TEXT PRIMARY KEY,
                 workflow TEXT NOT NULL,
                 status TEXT NOT NULL,
                 trigger TEXT NOT NULL,
                 started_at INTEGER NOT NULL,
                 finished_at INTEGER,
                 run_json TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_workflow_runs_workflow
                 ON workflow_runs(workflow, started_at);",
        )?;
        // An AI action may run a workflow (`backend-core::ai_actions::AiActionWorkflow`).
        if !table_has_column(&transaction, "ai_actions", "workflow_json")? {
            transaction.execute_batch("ALTER TABLE ai_actions ADD COLUMN workflow_json TEXT;")?;
        }
        // «Probar» an action with a workflow elsewhere keeps its workflow too.
        if !table_has_column(&transaction, "ai_action_test_requests", "workflow_json")? {
            transaction.execute_batch("ALTER TABLE ai_action_test_requests ADD COLUMN workflow_json TEXT;")?;
        }
        transaction.execute("INSERT INTO notia_schema_migrations (version) VALUES (45)", [])?;
        transaction.commit()?;
    }
    // Some development builds recorded schema version 18/19 before the
    // association columns were present. Repair the invariant independently
    // of the version marker so existing libraries can load their dashboard.
    if target < CURRENT_SCHEMA_VERSION {
        return Ok(current_version.max(target));
    }
    ensure_workflow_columns(connection)?;
    // Each change of a row enters the outbox, for the host and its copies.
    crate::sync_outbox::ensure_capture(connection)?;
    Ok(current_version.max(CURRENT_SCHEMA_VERSION))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub fn open_library_connection(library_path: &str) -> Result<LibraryConnection, String> {
    let path = database_path(library_path)?;
    if let Some(pooled) = take_pooled(&path) {
        return Ok(pooled);
    }
    // A client works on its copy of the host's database.
    if crate::host_mirror::database_is_copy(library_path) {
        return open_copy_database_file(&path).map(|connection| LibraryConnection::new(connection, &path));
    }
    let connection =
        Connection::open(&path).map_err(|error| format!("No se pudo abrir SQLite: {error}"))?;
    migrate(&connection).map_err(|error| format!("No se pudo migrar SQLite: {error}"))?;
    Ok(LibraryConnection::new(connection, &path))
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn open_existing_library_connection(library_root: &Path) -> Result<Connection, String> {
    let path = library_root.join(NOTIA_DIRECTORY).join(DATABASE_FILE_NAME);
    if !path.is_file() {
        return Err("La base de datos de la biblioteca no existe.".to_string());
    }
    let connection = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|error| format!("No se pudo abrir SQLite: {error}"))?;
    connection.busy_timeout(BUSY_TIMEOUT).map_err(|error| format!("No se pudo abrir SQLite: {error}"))?;
    Ok(connection)
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn open_existing_library_connection_rw(
    library_root: &Path,
) -> Result<Connection, String> {
    let path = library_root.join(NOTIA_DIRECTORY).join(DATABASE_FILE_NAME);
    if !path.is_file() {
        return Err("La base de datos de la biblioteca no existe.".to_string());
    }
    let connection = Connection::open(path).map_err(|error| format!("No se pudo abrir SQLite: {error}"))?;
    configure_connection(&connection).map_err(|error| format!("No se pudo abrir SQLite: {error}"))?;
    Ok(connection)
}

/// Writes a consistent copy of the database at `source` to `destination`
/// (`VACUUM INTO`): it includes what is still in the WAL and reads while
/// other connections keep writing.
pub(crate) fn snapshot_database_file(source: &Path, destination: &Path) -> Result<(), String> {
    let connection = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| "No se pudo abrir la base de datos para copiarla.".to_string())?;
    connection.busy_timeout(BUSY_TIMEOUT).map_err(|_| "No se pudo abrir la base de datos para copiarla.".to_string())?;
    connection
        .execute("VACUUM INTO ?1", [destination.to_string_lossy().as_ref()])
        .map(|_| ())
        .map_err(|_| "No se pudo copiar la base de datos.".to_string())
}

pub(crate) fn load_backend_operation_record(
    connection: &Connection,
    library_user_id: &str,
    idempotency_key: &str,
) -> Result<Option<String>, rusqlite::Error> {
    connection
        .query_row(
            "SELECT record_json FROM backend_operation_journal WHERE library_user_id=?1 AND idempotency_key=?2",
            params![library_user_id, idempotency_key],
            |row| row.get(0),
        )
        .optional()
}

/// Saved operations each person keeps: the last ones, for a run that
/// continues, a repeated request or undoing the latest change. Older ones
/// only made the database grow (each can hold a whole run).
const MAX_SAVED_OPERATIONS_PER_USER: i64 = 48;
const SAVED_OPERATIONS_MAX_AGE: &str = "-7 days";
/// Free pages (4 KiB) from which the database is compacted after pruning.
const COMPACT_FROM_FREE_PAGES: i64 = 2048;

pub(crate) fn save_backend_operation_record(
    connection: &Connection,
    library_user_id: &str,
    idempotency_key: &str,
    record_json: &str,
) -> Result<(), rusqlite::Error> {
    connection.execute(
        "INSERT INTO backend_operation_journal (library_user_id,idempotency_key,record_json,updated_at)
         VALUES (?1,?2,?3,CURRENT_TIMESTAMP)
         ON CONFLICT(library_user_id,idempotency_key) DO UPDATE SET record_json=excluded.record_json,updated_at=CURRENT_TIMESTAMP",
        params![library_user_id, idempotency_key, record_json],
    )?;
    prune_backend_operation_records(connection, library_user_id)?;
    Ok(())
}

/// Drops the saved operations of `library_user_id` older than a week or
/// beyond the last ones, and compacts the file when that freed much space.
fn prune_backend_operation_records(connection: &Connection, library_user_id: &str) -> Result<(), rusqlite::Error> {
    let removed = connection.execute(
        "DELETE FROM backend_operation_journal
         WHERE library_user_id=?1
           AND (updated_at < datetime('now', ?2)
                OR idempotency_key NOT IN (
                    SELECT idempotency_key FROM backend_operation_journal
                    WHERE library_user_id=?1
                    ORDER BY updated_at DESC, rowid DESC
                    LIMIT ?3))",
        params![library_user_id, SAVED_OPERATIONS_MAX_AGE, MAX_SAVED_OPERATIONS_PER_USER],
    )?;
    if removed == 0 {
        return Ok(());
    }
    let free_pages: i64 = connection.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    if free_pages >= COMPACT_FROM_FREE_PAGES && connection.is_autocommit() {
        // Another connection writing makes it fail: the next pruning retries.
        let _ = connection.execute_batch("VACUUM");
    }
    Ok(())
}

pub fn initialize_library_database(
    app: crate::host::AppHandle,
    payload: InitializeLibraryDatabasePayload,
    state: State<'_, LibraryDatabaseState>,
) -> InitializeLibraryDatabaseResult {
    #[cfg(target_os = "android")]
    {
        let Some(directory_uri) = payload
            .android_directory_uri
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        else {
            return failure("La librería Android no tiene una URI SAF válida.".to_string());
        };
        // Opening the mobile connection imports the library's old database
        // into private storage the first time and migrates it, so the very
        // first initialization leaves the schema current.
        let connection = match open_mobile_library_connection(&app, directory_uri) {
            Ok(connection) => connection,
            Err(error) => return failure(error),
        };
        let schema_version = match migrate(&connection) {
            Ok(version) => version,
            Err(error) => return failure(format!("No se pudo migrar la base SQLite: {error}")),
        };
        let database_path = connection.path().map(str::to_owned);
        drop(connection);
        return InitializeLibraryDatabaseResult {
            ok: true,
            database_path,
            schema_version: Some(schema_version),
            error: None,
        };
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, state);
        return initialize_desktop_library_database(&payload.library_path);
    }
}

/// Creates `.notia/` in the desktop library at `library_path` and leaves its
/// database with the current schema (a client's copy only opens). The window
/// calls it through `initialize_library_database`; the headless server, when
/// it registers a library.
#[cfg(not(target_os = "android"))]
pub(crate) fn initialize_desktop_library_database(library_path: &str) -> InitializeLibraryDatabaseResult {
    let path = match database_path(library_path) {
        Ok(path) => path,
        Err(error) => return failure(error),
    };
    let Some(parent) = path.parent() else {
        return failure("No se pudo resolver el directorio .notia.".to_string());
    };
    if let Err(error) = fs::create_dir_all(parent) {
        return failure(format!("No se pudo crear .notia: {error}"));
    }
    // The copy of a client opens only with its host's tables.
    if crate::host_mirror::database_is_copy(library_path) {
        return match open_copy_database_file(&path) {
            Ok(_) => InitializeLibraryDatabaseResult {
                ok: true,
                database_path: Some(path.to_string_lossy().into_owned()),
                schema_version: Some(CURRENT_SCHEMA_VERSION),
                error: None,
            },
            Err(error) => failure(error),
        };
    }
    let connection = match Connection::open(&path) {
        Ok(connection) => connection,
        Err(error) => return failure(format!("No se pudo abrir la base SQLite: {error}")),
    };
    let schema_version = match migrate(&connection) {
        Ok(version) => version,
        Err(error) => return failure(format!("No se pudo migrar la base SQLite: {error}")),
    };
    InitializeLibraryDatabaseResult {
        ok: true,
        database_path: Some(path.to_string_lossy().into_owned()),
        schema_version: Some(schema_version),
        error: None,
    }
}

pub fn init() -> TauriPlugin<Wry> {
    PluginBuilder::new("notia-library-database")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle = api
                    .register_android_plugin("com.gabriel.notia", "LibraryDatabasePlugin")
                    .map_err(|error| {
                        format!("No se pudo registrar el plugin SQLite Android: {error}")
                    })?;
                app.manage(LibraryDatabaseState {
                    handle: std::sync::Mutex::new(Some(handle)),
                });
            }
            #[cfg(not(target_os = "android"))]
            {
                let _ = (app, api);
                app.manage(LibraryDatabaseState {});
            }
            Ok(())
        })
        .build()
}

fn failure(error: String) -> InitializeLibraryDatabaseResult {
    InitializeLibraryDatabaseResult {
        ok: false,
        database_path: None,
        schema_version: None,
        error: Some(error),
    }
}

/// Opens the library database for a feature that stores per-user data: the
/// private database on Android, the library file elsewhere.
#[cfg(target_os = "android")]
pub(crate) fn open_user_data_connection(
    app: &crate::host::AppHandle,
    _library_path: &str,
    android_directory_uri: Option<&str>,
) -> Result<LibraryConnection, String> {
    let directory_uri = android_directory_uri
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "La biblioteca perdió su URI SAF. Volvé a seleccionarla.".to_string())?;
    open_mobile_library_connection(app, directory_uri)
}

#[cfg(target_os = "ios")]
pub(crate) fn open_user_data_connection(
    _app: &crate::host::AppHandle,
    _library_path: &str,
    _android_directory_uri: Option<&str>,
) -> Result<LibraryConnection, String> {
    Err("Esta función todavía no está disponible en iOS.".to_string())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn open_user_data_connection(
    _app: &crate::host::AppHandle,
    library_path: &str,
    _android_directory_uri: Option<&str>,
) -> Result<LibraryConnection, String> {
    if library_path.trim().is_empty() {
        return Err("La librería es obligatoria.".to_string());
    }
    open_library_connection(library_path)
}

#[cfg(test)]
mod tests {
    use super::{migrate, migrate_to, CURRENT_SCHEMA_VERSION};
    use rusqlite::Connection;

    #[test]
    fn saved_operations_keep_only_the_recent_ones_and_compact_the_file() {
        let path = std::env::temp_dir().join(format!("notia-journal-{}.db", uuid::Uuid::new_v4()));
        let connection = Connection::open(&path).expect("SQLite");
        migrate(&connection).expect("migration");
        let big = "x".repeat(64 * 1024);
        for index in 0..10 {
            super::save_backend_operation_record(&connection, "otra", &format!("o{index}"), "{}").expect("other user");
        }
        // Old rows, as the journal grew before pruning existed.
        for index in 0..200 {
            connection
                .execute(
                    "INSERT INTO backend_operation_journal (library_user_id,idempotency_key,record_json,updated_at)
                     VALUES ('owner', ?1, ?2, datetime('now', '-30 days'))",
                    rusqlite::params![format!("viejo{index}"), big],
                )
                .expect("old row");
        }
        for index in 0..60 {
            super::save_backend_operation_record(&connection, "owner", &format!("k{index}"), &big).expect("save");
        }
        let keys: Vec<String> = connection
            .prepare("SELECT idempotency_key FROM backend_operation_journal WHERE library_user_id='owner'")
            .expect("query")
            .query_map([], |row| row.get(0))
            .expect("rows")
            .collect::<Result<_, _>>()
            .expect("keys");
        assert_eq!(keys.len(), super::MAX_SAVED_OPERATIONS_PER_USER as usize);
        assert!(keys.iter().all(|key| key.starts_with('k')), "old rows are gone");
        assert!(keys.contains(&"k59".to_string()), "the latest stays");
        assert!(super::load_backend_operation_record(&connection, "owner", "k59").expect("load").is_some());
        let others: i64 = connection
            .query_row("SELECT COUNT(*) FROM backend_operation_journal WHERE library_user_id='otra'", [], |row| row.get(0))
            .expect("others");
        assert_eq!(others, 10, "other people keep theirs");
        let free_pages: i64 = connection.query_row("PRAGMA freelist_count", [], |row| row.get(0)).expect("free");
        assert!(free_pages < super::COMPACT_FROM_FREE_PAGES, "the file was compacted");
        drop(connection);
        let _ = std::fs::remove_file(&path);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn connections_are_reused_until_released() {
        let folder = std::env::temp_dir().join(format!("notia-pool-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(folder.join(".notia")).expect("library");
        let library = folder.to_string_lossy().into_owned();
        let marked = |connection: &Connection| {
            connection.query_row("SELECT COUNT(*) FROM sqlite_temp_master WHERE name = 'marker'", [], |row| row.get::<_, i64>(0)).expect("temp") == 1
        };
        {
            let first = super::open_library_connection(&library).expect("open");
            first.execute_batch("CREATE TEMP TABLE marker (x)").expect("mark");
        }
        let again = super::open_library_connection(&library).expect("reuse");
        assert!(marked(&again), "the dropped connection was reused");
        // One with an open transaction does not go back.
        again.execute_batch("BEGIN").expect("begin");
        drop(again);
        let fresh = super::open_library_connection(&library).expect("fresh");
        assert!(!marked(&fresh));
        fresh.execute_batch("CREATE TEMP TABLE marker (x)").expect("mark");
        drop(fresh);
        super::release_connections(&folder.join(".notia").join("notia.db"));
        let after_release = super::open_library_connection(&library).expect("after release");
        assert!(!marked(&after_release), "release closes the idle ones");
        drop(after_release);
        super::release_all_connections();
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_file_is_checked_in_full_once_and_again_when_its_schema_changes() {
        let path = std::env::temp_dir().join(format!("notia-migrated-{}.db", uuid::Uuid::new_v4()));
        let triggers = |connection: &Connection| -> i64 {
            connection
                .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'", [], |row| row.get(0))
                .expect("triggers")
        };
        let first = Connection::open(&path).expect("database");
        migrate(&first).expect("first migration");
        let expected = triggers(&first);
        assert!(expected > 0);
        let name: String = first
            .query_row("SELECT name FROM sqlite_master WHERE type='trigger' LIMIT 1", [], |row| row.get(0))
            .expect("a trigger");
        // Another process changes the schema: the next migration repairs it.
        first.execute_batch(&format!("DROP TRIGGER \"{name}\"")).expect("drop");
        drop(first);
        let second = Connection::open(&path).expect("database");
        migrate(&second).expect("second migration");
        assert_eq!(triggers(&second), expected);
        // Without changes, the next connection skips the full check.
        let third = Connection::open(&path).expect("database");
        assert_eq!(migrate(&third).expect("third migration"), CURRENT_SCHEMA_VERSION);
        assert_eq!(triggers(&third), expected);
        drop(third);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn migration_is_idempotent() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(
            migrate(&connection).expect("first migration"),
            CURRENT_SCHEMA_VERSION
        );
        assert_eq!(
            migrate(&connection).expect("second migration"),
            CURRENT_SCHEMA_VERSION
        );
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM notia_schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("migration count");
        assert_eq!(count, CURRENT_SCHEMA_VERSION - 1);
        for table in crate::finance::FINANCE_TABLES.iter().copied().chain([
            "library_inventory",
            "library_inventory_staging",
            "library_inventory_state",
        ]) {
            let exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get(0),
                )
                .expect("new finance table");
            assert_eq!(exists, 1, "missing {table}");
        }
        for table in [
            "finance_transactions",
            "finance_purchases",
            "finance_salary_receipts",
            "finance_credit_card_statements",
            "finance_merchants",
            "finance_audit_runs",
            "finance_investments",
        ] {
            let exists: i64 = connection
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get(0),
                )
                .expect("removed finance table");
            assert_eq!(exists, 0, "{table} should be removed");
        }
        let expense_categories = connection
            .prepare("SELECT name FROM finance_categories WHERE kind='expense' ORDER BY name")
            .expect("expense category query")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("expense categories")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect expense categories");
        assert_eq!(
            expense_categories,
            vec![
                "Comida y delivery",
                "Educación",
                "Hogar",
                "Impuestos",
                "Otros",
                "Préstamos",
                "Ropa",
                "Salidas y ocio",
                "Salud",
                "Servicios",
                "Supermercado",
                "Transporte",
            ]
        );
    }

    #[test]
    fn migrates_an_existing_v1_database() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        connection.execute_batch("CREATE TABLE notia_schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO notia_schema_migrations(version) VALUES(1);").expect("v1 schema");
        assert_eq!(
            migrate(&connection).expect("migration"),
            CURRENT_SCHEMA_VERSION
        );
        let version: i64 = connection
            .query_row(
                "SELECT MAX(version) FROM notia_schema_migrations",
                [],
                |row| row.get(0),
            )
            .expect("version");
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
        let tables: (i64, i64) = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='finance_movements'),
                        (SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='finance_accounts')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("finance tables");
        assert_eq!(tables, (1, 0), "Finanzas has its movements and, since schema 40, no accounts");
    }

    #[test]
    fn default_expense_categories_preserve_an_existing_category_with_the_same_name() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(migrate_to(&connection, 10).expect("version 10"), 10);
        connection.execute_batch(
            "DELETE FROM finance_categories;
             INSERT INTO finance_categories(id,name,kind,active,description,created_at,updated_at)
                VALUES('custom-food','Alimentación','expense',0,'Categoría personalizada','now','now');",
        ).expect("version 10 fixture");

        assert_eq!(
            migrate_to(&connection, 35).expect("migration"),
            35
        );

        let category_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM finance_categories WHERE kind='expense'",
                [],
                |row| row.get(0),
            )
            .expect("expense category count");
        let existing: (String, i64, String) = connection
            .query_row(
                "SELECT id,active,description FROM finance_categories WHERE name='Alimentación'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("existing category");

        assert_eq!(category_count, 10);
        assert_eq!(
            existing,
            ("custom-food".into(), 0, "Categoría personalizada".into())
        );
    }

    #[test]
    fn version_12_restores_categories_in_an_already_cleared_database() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(migrate_to(&connection, 11).expect("version 11"), 11);
        connection
            .execute_batch("DELETE FROM finance_categories;")
            .expect("cleared version 11 fixture");

        assert_eq!(
            migrate_to(&connection, 35).expect("migration"),
            35
        );

        let category_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM finance_categories WHERE kind='expense' AND active=1",
                [],
                |row| row.get(0),
            )
            .expect("restored category count");
        assert_eq!(category_count, 10);
    }

    #[test]
    fn does_not_mark_a_failed_migration_as_applied() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        connection.execute_batch("CREATE TABLE notia_schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO notia_schema_migrations(version) VALUES(1); CREATE TABLE finance_accounts(id TEXT PRIMARY KEY);").expect("broken v1 schema");
        assert!(migrate(&connection).is_err());
        let version: i64 = connection
            .query_row(
                "SELECT MAX(version) FROM notia_schema_migrations",
                [],
                |row| row.get(0),
            )
            .expect("version");
        assert_eq!(version, 4);
        let failed_version: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM notia_schema_migrations WHERE version=5",
                [],
                |row| row.get(0),
            )
            .expect("failed version count");
        assert_eq!(failed_version, 0);
    }

    #[test]
    fn an_incomplete_finance_schema_recorded_early_still_reaches_the_new_finanzas() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        connection
            .execute_batch(
                "CREATE TABLE notia_schema_migrations(version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP);
                 INSERT INTO notia_schema_migrations(version) VALUES(19);
                 CREATE TABLE finance_services(id TEXT PRIMARY KEY);
                 CREATE TABLE finance_transactions(id TEXT PRIMARY KEY);
                 CREATE TABLE finance_purchases(id TEXT PRIMARY KEY);",
            )
            .expect("incomplete current schema");

        assert_eq!(
            migrate(&connection).expect("repair migration"),
            CURRENT_SCHEMA_VERSION
        );

        let column_count: i64 = connection
            .query_row("SELECT COUNT(*) FROM pragma_table_info('finance_movements') WHERE name='service_id'", [], |row| row.get(0))
            .expect("service link column");
        assert_eq!(column_count, 1, "the new Finanzas replaces the incomplete one");
    }

    /// A library a development build left at version 38 without the
    /// workflow columns (2026-11-29): the actions clock failed with «no
    /// such column: workflow_json».
    #[test]
    fn repairs_the_workflow_columns_when_version_38_was_recorded_early() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        migrate(&connection).expect("migration");
        let triggers: Vec<String> = connection
            .prepare("SELECT name FROM sqlite_master WHERE type='trigger' AND (tbl_name='ai_actions' OR tbl_name='ai_action_test_requests')")
            .expect("triggers")
            .query_map([], |row| row.get(0))
            .expect("triggers")
            .collect::<Result<_, _>>()
            .expect("triggers");
        for trigger in triggers {
            connection.execute_batch(&format!("DROP TRIGGER \"{trigger}\";")).expect("drop trigger");
        }
        connection
            .execute_batch(
                "ALTER TABLE ai_actions DROP COLUMN workflow_json;
                 ALTER TABLE ai_action_test_requests DROP COLUMN workflow_json;",
            )
            .expect("the early schema");

        assert_eq!(migrate(&connection).expect("repair"), CURRENT_SCHEMA_VERSION);

        for table in ["ai_actions", "ai_action_test_requests"] {
            assert!(super::table_has_column(&connection, table, "workflow_json").expect("column"), "missing workflow_json in {table}");
        }
        // The outbox captures the repaired table again.
        connection
            .execute(
                "INSERT INTO ai_action_test_requests (run_id, prompt, when_label, created_at, workflow_json) VALUES ('r', 'p', 'ahora', 1, '{}')",
                [],
            )
            .expect("insert");
        let captured: i64 = connection
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type='trigger' AND tbl_name='ai_action_test_requests'", [], |row| row.get(0))
            .expect("triggers");
        assert!(captured > 0);
    }

    #[test]
    fn version_40_keeps_every_movement_without_its_account() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(migrate_to(&connection, 39).expect("version 39"), 39);
        connection
            .execute_batch(
                "INSERT INTO finance_accounts (id,name,created_at,updated_at) VALUES ('bank','Banco','1','1');
                 INSERT INTO finance_categories (id,name,kind,created_at,updated_at) VALUES ('super','Supermercado','expense','1','1');
                 INSERT INTO finance_services (id,name,created_at,updated_at) VALUES ('luz','Luz','1','1');
                 INSERT INTO finance_movements (id,kind,name,category_id,account_id,amount,currency,date,source,created_at,updated_at)
                     VALUES ('coto','expense','Coto','super','bank','90000.00','ARS','2026-11-05','manual','1','2');
                 INSERT INTO finance_movements (id,kind,name,amount,currency,date,service_id,service_month,source,created_at,updated_at)
                     VALUES ('pago','expense','Luz','25800.00','ARS','2026-11-06','luz','2026-11','manual','1','1');
                 CREATE TABLE IF NOT EXISTS notia_row_changes (seq INTEGER PRIMARY KEY AUTOINCREMENT, table_name TEXT NOT NULL, row_key TEXT NOT NULL, changed_ms INTEGER NOT NULL, pending INTEGER NOT NULL DEFAULT 1, UNIQUE (table_name, row_key));
                 INSERT INTO notia_row_changes(table_name,row_key,changed_ms) VALUES ('finance_accounts','[\"bank\"]',1),('finance_movements','[\"coto\"]',1);",
            )
            .expect("version 39 data");
        assert_eq!(migrate_to(&connection, 40).expect("migration"), 40);
        let (name, category, amount, updated): (String, String, String, String) = connection
            .query_row("SELECT name,category_id,amount,updated_at FROM finance_movements WHERE id='coto'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)))
            .expect("the expense stays");
        assert_eq!((name.as_str(), category.as_str(), amount.as_str(), updated.as_str()), ("Coto", "super", "90000.00", "2"));
        let gone: i64 = connection
            .query_row(
                "SELECT (SELECT COUNT(*) FROM pragma_table_info('finance_movements') WHERE name='account_id')
                      + (SELECT COUNT(*) FROM sqlite_master WHERE name='finance_accounts')",
                [],
                |row| row.get(0),
            )
            .expect("schema");
        assert_eq!(gone, 0, "no account column and no accounts table");
        let logged: Vec<String> = connection
            .prepare("SELECT table_name FROM notia_row_changes ORDER BY table_name")
            .and_then(|mut statement| statement.query_map([], |row| row.get(0))?.collect())
            .expect("change log");
        assert!(!logged.contains(&"finance_accounts".to_string()), "{logged:?}");
        assert!(logged.contains(&"finance_movements".to_string()), "the movements keep their entries");
        // The log goes on to the outbox with the rest of the migrations.
        assert_eq!(migrate(&connection).expect("the rest"), CURRENT_SCHEMA_VERSION);
        let movements: i64 = connection.query_row("SELECT COUNT(*) FROM finance_movements", [], |row| row.get(0)).expect("movements");
        assert_eq!(movements, 2);
        // The indexes and references are the same as before.
        assert!(
            connection
                .execute("INSERT INTO finance_movements (id,kind,name,amount,currency,date,service_id,service_month,source,created_at,updated_at) VALUES ('otro','expense','Luz','1.00','ARS','2026-11-07','luz','2026-11','manual','1','1')", [])
                .is_err(),
            "one payment per service and month"
        );
        connection.execute("DELETE FROM finance_categories WHERE id='super'", []).expect("a category goes");
        let category: Option<String> = connection.query_row("SELECT category_id FROM finance_movements WHERE id='coto'", [], |row| row.get(0)).expect("expense");
        assert_eq!(category, None, "its movements stay without category");
    }

    #[test]
    fn version_39_pays_the_taxes_of_a_card_once_a_month() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        connection.execute_batch("PRAGMA foreign_keys = ON;").expect("foreign keys");
        assert_eq!(migrate_to(&connection, 38).expect("version 38"), 38);
        connection
            .execute_batch(
                "INSERT INTO finance_cards (id,name,created_at,updated_at) VALUES ('visa','Visa','1','1');
                 INSERT INTO finance_movements (id,kind,name,amount,currency,date,source,created_at,updated_at) VALUES ('m','expense','Coto','100.00','ARS','2026-11-02','manual','1','1');",
            )
            .expect("version 38 data");
        assert_eq!(migrate(&connection).expect("migration"), CURRENT_SCHEMA_VERSION);
        let insert = |id: &str| {
            connection.execute(
                "INSERT INTO finance_movements (id,kind,name,amount,currency,date,card_id,card_month,source,created_at,updated_at)
                 VALUES (?1,'expense','Impuestos de Visa','3500.00','ARS','2026-11-05','visa','2026-11','manual','1','1')",
                [id],
            )
        };
        insert("t1").expect("the taxes of November");
        assert!(insert("t2").is_err(), "one payment per card and month");
        connection.execute("DELETE FROM finance_cards WHERE id='visa'", []).expect("the card goes");
        let card: Option<String> = connection.query_row("SELECT card_id FROM finance_movements WHERE id='t1'", [], |row| row.get(0)).expect("payment");
        assert_eq!(card, None, "what was paid stays, as an expense");
    }

    #[test]
    fn version_38_gives_each_budget_its_thresholds_and_keeps_its_category() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        connection.execute_batch("PRAGMA foreign_keys = ON;").expect("foreign keys");
        assert_eq!(migrate_to(&connection, 37).expect("version 37"), 37);
        connection
            .execute_batch(
                "INSERT INTO finance_categories (id,name,kind,created_at,updated_at) VALUES ('super','Supermercado','expense','1','1');
                 INSERT INTO finance_budgets (id,category_id,currency,amount,created_at,updated_at) VALUES ('b','super','ARS','100000.00','1','1');
                 INSERT INTO finance_budget_alerts (id,budget_id,month,level,sent_at) VALUES ('b:2026-11:80','b','2026-11',80,'1');",
            )
            .expect("a budget of version 37");
        assert_eq!(migrate(&connection).expect("migration"), CURRENT_SCHEMA_VERSION);
        let (amount, warning, over): (String, i64, i64) = connection
            .query_row("SELECT amount,warning_percent,over_percent FROM finance_budgets WHERE id='b'", [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .expect("budget");
        assert_eq!((amount.as_str(), warning, over), ("100000.00", 80, 100));
        let alerts: i64 = connection.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name='finance_budget_alerts'", [], |row| row.get(0)).expect("tables");
        assert_eq!(alerts, 0, "the sent notices are gone");
        assert!(connection.execute("DELETE FROM finance_categories WHERE id='super'", []).is_err(), "a budgeted category stays");
        assert!(
            connection.execute("UPDATE finance_budgets SET warning_percent=120, over_percent=100 WHERE id='b'", []).is_err(),
            "yellow never after red"
        );
    }

    #[test]
    fn version_37_keeps_the_services_without_their_amount() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(migrate_to(&connection, 36).expect("version 36"), 36);
        connection
            .execute("INSERT INTO finance_services (id,name,currency,amount,created_at,updated_at) VALUES ('s','Luz','ARS','18000.00','1','1')", [])
            .expect("a service of version 36");
        assert_eq!(migrate(&connection).expect("migration"), CURRENT_SCHEMA_VERSION);
        let name: String = connection.query_row("SELECT name FROM finance_services WHERE id='s'", [], |row| row.get(0)).expect("service");
        assert_eq!(name, "Luz");
        let columns: i64 = connection
            .query_row("SELECT COUNT(*) FROM pragma_table_info('finance_services') WHERE name IN ('amount','currency')", [], |row| row.get(0))
            .expect("columns");
        assert_eq!(columns, 0);
    }

    #[test]
    fn version_36_starts_finanzas_again_and_keeps_the_rest() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        assert_eq!(migrate_to(&connection, 35).expect("version 35"), 35);
        connection
            .execute_batch(
                "INSERT INTO finance_accounts(id,name,account_type,currency,opening_balance,active,created_at,updated_at)
                    VALUES('bank','Banco','bank','ARS','0',1,'now','now');
                 INSERT INTO finance_transactions(id,transaction_type,amount,currency,effective_date,account_id,description,source,status,created_at,updated_at)
                    VALUES('old','expense','1500.00','ARS','2026-09-02','bank','Coto','app','confirmed','now','now');
                 CREATE TABLE IF NOT EXISTS notia_row_changes (seq INTEGER PRIMARY KEY AUTOINCREMENT, table_name TEXT NOT NULL, row_key TEXT NOT NULL, changed_ms INTEGER NOT NULL, pending INTEGER NOT NULL DEFAULT 1, UNIQUE (table_name, row_key));
                 INSERT INTO notia_row_changes(table_name,row_key,changed_ms) VALUES ('finance_transactions','old',1),('library_users','user-owner',1);",
            )
            .expect("version 35 finance data");

        assert_eq!(migrate_to(&connection, 40).expect("migration"), 40);

        let count = |sql: &str| connection.query_row(sql, [], |row| row.get::<_, i64>(0)).expect(sql);
        assert_eq!(count("SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='finance_transactions'"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM finance_movements"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM finance_categories"), 14, "the default categories");
        assert_eq!(count("SELECT COUNT(*) FROM finance_reserves"), 2, "the default reserves");
        assert_eq!(count("SELECT COUNT(*) FROM notia_row_changes WHERE table_name LIKE 'finance%'"), 0, "the copies forget the old rows");
        assert_eq!(count("SELECT COUNT(*) FROM notia_row_changes WHERE table_name='library_users'"), 1);
        assert_eq!(migrate(&connection).expect("the rest"), CURRENT_SCHEMA_VERSION);
        assert_eq!(count("SELECT COUNT(*) FROM finance_categories"), 14, "the later migrations keep them");
        assert_eq!(count("SELECT COUNT(*) FROM library_users WHERE id='user-owner'"), 1);
        assert_eq!(count("PRAGMA foreign_keys"), 1, "foreign keys are back on");
    }

    #[test]
    fn version_26_keeps_a_copy_of_a_library_with_movements() {
        let path = std::env::temp_dir().join(format!("notia-v26-{}.db", uuid::Uuid::new_v4()));
        let copy = std::path::PathBuf::from(format!("{}.pre-v26.sqlite", path.display()));
        {
            let connection = Connection::open(&path).expect("file SQLite");
            migrate_to(&connection, 25).expect("version 25");
            connection
                .execute_batch(
                    "INSERT INTO finance_accounts(id,name,account_type,currency,opening_balance,active,created_at,updated_at)
                        VALUES('bank','Banco','bank','ARS','0',1,'now','now');
                     INSERT INTO finance_transactions(id,transaction_type,amount,currency,effective_date,account_id,description,source,status,created_at,updated_at)
                        VALUES('expense','expense','10.00','ARS','2026-09-01','bank','Café','app','confirmed','now','now');",
                )
                .expect("movement");
            migrate(&connection).expect("migration");
            let copied: i64 = Connection::open(&copy)
                .expect("copy")
                .query_row("SELECT COUNT(*) FROM finance_transactions", [], |row| row.get(0))
                .expect("copied movements");
            assert_eq!(copied, 1);
        }
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&copy);
    }

    #[test]
    fn creates_library_roles_and_owner_idempotently() {
        let connection = Connection::open_in_memory().expect("in-memory SQLite");
        migrate(&connection).expect("migration");
        migrate(&connection).expect("second migration");
        let roles = connection
            .prepare("SELECT name FROM library_roles ORDER BY sort_order")
            .expect("roles query")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("roles")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect roles");
        assert_eq!(roles, vec!["Owner", "Family", "Guest"]);
        let owner: (String, String, Option<String>) = connection
            .query_row(
                "SELECT u.id, r.name, u.password_hash FROM library_users u JOIN library_roles r ON r.id=u.role_id WHERE u.id='user-owner'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .expect("owner");
        assert_eq!(owner, ("user-owner".into(), "Owner".into(), None));
        let owner_count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM library_users WHERE id='user-owner'",
                [],
                |row| row.get(0),
            )
            .expect("owner count");
        assert_eq!(owner_count, 1);
        assert!(connection.execute("INSERT INTO library_users (id,name,normalized_name,role_id,created_at,updated_at) VALUES ('bad','Bad','bad','missing',CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)", []).is_err());
    }

    #[test]
    fn an_existing_library_moves_to_wal_and_a_reader_never_blocks_a_writer() {
        let folder = std::env::temp_dir().join(format!("notia-wal-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("notia.db");
        {
            // A library as version 33 left it: rollback journal.
            let old = Connection::open(&path).expect("SQLite");
            old.execute_batch("PRAGMA journal_mode = DELETE;").expect("delete mode");
            migrate_to(&old, 33).expect("version 33");
            old.execute_batch("PRAGMA journal_mode = DELETE;").expect("delete mode again");
        }
        let writer = Connection::open(&path).expect("writer");
        assert_eq!(migrate(&writer).expect("migration"), CURRENT_SCHEMA_VERSION);
        let mode: String = writer.query_row("PRAGMA journal_mode", [], |row| row.get(0)).expect("mode");
        assert_eq!(mode, "wal");
        let synchronous: i64 = writer.query_row("PRAGMA synchronous", [], |row| row.get(0)).expect("synchronous");
        assert_eq!(synchronous, 1, "NORMAL");

        // A reader in the middle of a read: the writer commits at once.
        let reader = Connection::open(&path).expect("reader");
        super::configure_connection(&reader).expect("reader settings");
        reader.execute_batch("BEGIN;").expect("read transaction");
        let before: i64 = reader.query_row("SELECT COUNT(*) FROM agenda_notes", [], |row| row.get(0)).expect("read");
        let started = std::time::Instant::now();
        writer
            .execute("INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n', 'user-owner', 'x', 'x', 'x')", [])
            .expect("write while reading");
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "the writer waited {:?}", started.elapsed());
        let during: i64 = reader.query_row("SELECT COUNT(*) FROM agenda_notes", [], |row| row.get(0)).expect("read again");
        assert_eq!(during, before, "the reader keeps its snapshot");
        reader.execute_batch("COMMIT;").expect("end read");
        let after: i64 = reader.query_row("SELECT COUNT(*) FROM agenda_notes", [], |row| row.get(0)).expect("read after");
        assert_eq!(after, before + 1);
        drop((reader, writer));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn an_offline_copy_without_its_tables_is_reported() {
        let empty = Connection::open_in_memory().expect("in-memory SQLite");
        let error = super::check_copy_snapshot(empty).err().expect("empty copy");
        assert!(error.contains("no tiene la base de datos"));
        let copy = Connection::open_in_memory().expect("in-memory SQLite");
        copy.execute_batch("CREATE TABLE library_users (id TEXT)").expect("table");
        assert!(super::check_copy_snapshot(copy).is_ok());

        // A copy opens writable, and an empty file is never migrated into
        // a new library.
        let folder = std::env::temp_dir().join(format!("notia-copy-db-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("notia.db");
        assert!(super::open_copy_database_file(&path).is_err(), "no file");
        std::fs::write(&path, b"").expect("empty file");
        assert!(super::open_copy_database_file(&path).is_err(), "an empty file");
        std::fs::remove_file(&path).expect("remove");
        migrate(&Connection::open(&path).expect("host database")).expect("host schema");
        let copy = super::open_copy_database_file(&path).expect("copy");
        copy.execute("INSERT INTO agenda_notes (id, owner_user_id, text, created_at, updated_at) VALUES ('n', 'user-owner', 'sin conexión', 'x', 'x')", [])
            .expect("offline write");
        assert!(crate::sync_outbox::has_pending(&copy).expect("pending"));
        drop(copy);
        let _ = std::fs::remove_dir_all(&folder);
    }
}
