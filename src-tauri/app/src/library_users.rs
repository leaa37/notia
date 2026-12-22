use rusqlite::{params, Connection, Error as SqlError, ErrorCode, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use crate::host::AppHandle;
use uuid::Uuid;

use crate::backend::{AuthorizationPrincipal, BackendError, BackendErrorCode};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::database::{open_existing_library_connection, open_library_connection};
#[cfg(target_os = "android")]
use crate::database::open_mobile_library_connection;
use crate::library_registry::{LibraryBindingRegistry, LibraryBindingRoot};
use crate::user_auth::{hash_password, verify_password};

pub(crate) const OWNER_USER_ID: &str = "user-owner";
const OWNER_ROLE_ID: &str = "role-owner";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDatabaseContext {
    pub library_path: String,
    pub android_directory_uri: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryDataError {
    pub code: String,
    pub message: String,
}

type CommandResult<T> = Result<T, LibraryDataError>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryRoleDto {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryUserDto {
    pub id: String,
    pub name: String,
    pub role_id: String,
    pub role_name: String,
    pub password_configured: bool,
    pub telegram_linked: bool,
    pub allowed_contexts: Vec<String>,
    pub all_contexts: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateLibraryRolePayload {
    pub context: LibraryDatabaseContext,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateLibraryUserPayload {
    pub context: LibraryDatabaseContext,
    pub name: String,
    pub role_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryUserIdPayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLibraryUserPasswordPayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
    pub password: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLibraryUserNamePayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLibraryUserRolePayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
    pub role_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateLibraryUserContextsPayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
    pub context_tags: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolveTelegramUserPayload {
    pub context: LibraryDatabaseContext,
    pub telegram_user_id: i64,
    pub telegram_chat_id: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FindLibraryUserPayload {
    pub context: LibraryDatabaseContext,
    pub name: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkTelegramPayload {
    pub context: LibraryDatabaseContext,
    pub user_id: String,
    pub telegram_user_id: i64,
    pub telegram_chat_id: i64,
    pub password: String,
}

fn error(code: &str, message: impl Into<String>) -> LibraryDataError {
    LibraryDataError {
        code: code.to_string(),
        message: message.into(),
    }
}

fn storage_error(message: impl Into<String>) -> LibraryDataError {
    error("storage_error", message)
}

fn open_context(app: &AppHandle, context: &LibraryDatabaseContext) -> CommandResult<crate::database::LibraryConnection> {
    #[cfg(target_os = "android")]
    {
        let uri = context
            .android_directory_uri
            .as_deref()
            .filter(|value| !value.trim().is_empty())
            .ok_or_else(|| {
                error(
                    "invalid_library",
                    "La biblioteca no tiene una URI SAF válida.",
                )
            })?;
        return open_mobile_library_connection(app, uri).map_err(storage_error);
    }
    #[cfg(target_os = "ios")]
    {
        let _ = (app, context);
        Err(error(
            "unsupported",
            "La gestión de usuarios no está disponible en iOS.",
        ))
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        open_library_connection(&context.library_path).map_err(|message| {
            if context.library_path.trim().is_empty() {
                error("invalid_library", message)
            } else {
                storage_error(message)
            }
        })
    }
}


fn normalize_name(value: &str, kind: &str) -> CommandResult<String> {
    let name = value.trim();
    let length = name.chars().count();
    if length == 0 || length > 64 {
        return Err(error(
            "invalid_name",
            format!("El nombre del {kind} debe tener entre 1 y 64 caracteres."),
        ));
    }
    Ok(name.to_string())
}

fn map_sql_error(sql: SqlError) -> LibraryDataError {
    if let SqlError::SqliteFailure(details, _) = &sql {
        if details.code == ErrorCode::ConstraintViolation {
            return error(
                "duplicate",
                "Ya existe un registro con ese nombre o asociación.",
            );
        }
    }
    storage_error(format!("No se pudo actualizar la biblioteca: {sql}"))
}

fn read_existing_password_hash(
    transaction: &Transaction<'_>,
    user_id: &str,
) -> CommandResult<Option<String>> {
    transaction
        .query_row(
            "SELECT password_hash FROM library_users WHERE id=?1",
            params![user_id.trim()],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()
        .map(|hash| hash.flatten())
        .map_err(map_sql_error)
}

/// The Owner's name and stored password hash (`None` before the first one).
pub(crate) fn owner_account(app: &AppHandle, context: &LibraryDatabaseContext) -> CommandResult<(String, Option<String>)> {
    let connection = open_context(app, context)?;
    connection
        .query_row(
            "SELECT name, password_hash FROM library_users WHERE id=?1",
            params![OWNER_USER_ID],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(map_sql_error)?
        .ok_or_else(|| error("not_found", "La biblioteca no tiene usuario Owner."))
}

/// Stores a new password of the Owner. The encrypted configuration must be
/// sealed with it by the caller (`app_auth`).
pub(crate) fn set_owner_password(app: &AppHandle, context: &LibraryDatabaseContext, password: &str) -> CommandResult<()> {
    let hash = hash_password(password).map_err(|message| error("invalid_password", message))?;
    let connection = open_context(app, context)?;
    connection
        .execute(
            "UPDATE library_users SET password_hash=?1, updated_at=CURRENT_TIMESTAMP WHERE id=?2",
            params![hash, OWNER_USER_ID],
        )
        .map_err(map_sql_error)?;
    Ok(())
}

/// What a person may do with a user name in the first-time flow of the
/// published Task Manager.
#[cfg(any(target_os = "windows", target_os = "linux"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FirstPasswordCheck {
    /// The user exists and has no password yet.
    Allowed(String),
    Unknown,
    AlreadySet,
    /// The Owner's password protects the configuration: it is created in the app.
    Owner,
}

/// Whether `username` can create its first password in the published Task
/// Manager.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn first_password_check(library_path: &str, username: &str) -> FirstPasswordCheck {
    let username = username.trim();
    if username.is_empty() || username.chars().count() > 64 {
        return FirstPasswordCheck::Unknown;
    }
    let Ok(connection) = open_library_connection(library_path) else {
        return FirstPasswordCheck::Unknown;
    };
    let row: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT id, password_hash FROM library_users WHERE normalized_name=?1",
            params![username.to_lowercase()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()
        .flatten();
    match row {
        None => FirstPasswordCheck::Unknown,
        Some((id, _)) if id == OWNER_USER_ID => FirstPasswordCheck::Owner,
        Some((_, Some(_))) => FirstPasswordCheck::AlreadySet,
        Some((id, None)) => FirstPasswordCheck::Allowed(id),
    }
}

/// Stores the first password of a published Task Manager user that had
/// none. Returns the user id.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn create_first_password(library_path: &str, username: &str, password: &str) -> Result<String, String> {
    let FirstPasswordCheck::Allowed(user_id) = first_password_check(library_path, username) else {
        return Err("Ese usuario no puede crear una contraseña acá.".to_string());
    };
    let hash = hash_password(password)?;
    let connection = open_library_connection(library_path).map_err(|_| "No se pudo abrir la biblioteca.".to_string())?;
    let updated = connection
        .execute(
            "UPDATE library_users SET password_hash=?1, updated_at=CURRENT_TIMESTAMP WHERE id=?2 AND password_hash IS NULL",
            params![hash, user_id],
        )
        .map_err(|_| "No se pudo guardar la contraseña.".to_string())?;
    if updated == 0 {
        return Err("Ese usuario ya tiene contraseña.".to_string());
    }
    Ok(user_id)
}

/// Changes the password of a published Task Manager user after checking
/// the current one. The Owner's is changed in the app. Returns the user id.
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub(crate) fn change_password(library_path: &str, username: &str, current: &str, new: &str) -> Result<String, String> {
    let user_id = authenticate_library_user(library_path, username, current).ok_or_else(|| "Usuario o contraseña incorrectos.".to_string())?;
    if user_id == OWNER_USER_ID {
        return Err("La contraseña del Owner se cambia desde la app de Notia.".to_string());
    }
    let hash = hash_password(new)?;
    let connection = open_library_connection(library_path).map_err(|_| "No se pudo abrir la biblioteca.".to_string())?;
    connection
        .execute(
            "UPDATE library_users SET password_hash=?1, updated_at=CURRENT_TIMESTAMP WHERE id=?2",
            params![hash, user_id],
        )
        .map_err(|_| "No se pudo guardar la contraseña.".to_string())?;
    Ok(user_id)
}

/// Authenticates against the library database without exposing the stored hash.
/// The publication runtime uses the returned stable user id as its session identity.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub(crate) fn authenticate_library_user(
    library_path: &str,
    username: &str,
    password: &str,
) -> Option<String> {
    let username = username.trim();
    if username.is_empty() || password.is_empty() || username.chars().count() > 64 {
        return None;
    }
    let connection = open_library_connection(library_path).ok()?;
    let row: Option<(String, Option<String>)> = connection
        .query_row(
            "SELECT id, password_hash FROM library_users WHERE normalized_name=?1",
            params![username.to_lowercase()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .ok()?;
    let (id, hash) = row?;
    hash.filter(|value| verify_password(password, value))
        .map(|_| id)
}

fn validate_library_user_id(library_user_id: &str) -> Result<&str, BackendError> {
    let library_user_id = library_user_id.trim();
    if library_user_id.is_empty()
        || library_user_id.chars().count() > 128
        || library_user_id
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\'))
    {
        return Err(BackendError::invalid_input(
            "La identidad de usuario de la biblioteca no es válida.",
        ));
    }
    Ok(library_user_id)
}

fn authorize_user_in_connection(
    connection: &Connection,
    library_user_id: &str,
) -> Result<(), BackendError> {
    let library_user_id = validate_library_user_id(library_user_id)?;
    let exists: bool = connection
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM library_users WHERE id=?1)",
            params![library_user_id],
            |row| row.get(0),
        )
        .map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudo verificar la identidad de la biblioteca.",
                true,
            )
        })?;
    if !exists {
        return Err(BackendError::new(
            BackendErrorCode::Unauthorized,
            "La identidad de usuario no está autorizada para esta biblioteca.",
            false,
        ));
    }
    Ok(())
}

/// Verifies Task Manager identity against the database owned by the registered
/// library binding without exposing password hashes or database paths.
pub(crate) fn authorize_task_manager_user(
    app: &AppHandle,
    registry: &LibraryBindingRegistry,
    library_id: &str,
    library_user_id: &str,
) -> Result<(), BackendError> {
    let library_user_id = validate_library_user_id(library_user_id)?;
    let binding = registry.lookup(library_id)?;

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        let _ = app;
        let Some(LibraryBindingRoot::Desktop { canonical_root }) = binding.root else {
            return Err(BackendError::new(
                BackendErrorCode::Unsupported,
                "La biblioteca no tiene una raíz de filesystem disponible.",
                true,
            ));
        };
        let connection = open_existing_library_connection(&canonical_root).map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudo abrir la base de datos de la biblioteca.",
                true,
            )
        })?;
        return authorize_user_in_connection(&connection, library_user_id);
    }

    #[cfg(target_os = "android")]
    {
        let Some(LibraryBindingRoot::Android { tree_uri }) = binding.root else {
            return Err(BackendError::new(
                BackendErrorCode::Unsupported,
                "La biblioteca no tiene un grant SAF Android.",
                true,
            ));
        };
        let connection = open_mobile_library_connection(app, tree_uri.as_str()).map_err(|_| {
            BackendError::new(
                BackendErrorCode::ProviderUnavailable,
                "El adaptador SAF de la biblioteca no está disponible. Volvé a seleccionar la biblioteca.",
                true,
            )
        })?;
        return authorize_user_in_connection(&connection, library_user_id);
    }

    #[cfg(target_os = "ios")]
    {
        let _ = (app, binding, library_user_id);
        Err(BackendError::new(
            BackendErrorCode::Unsupported,
            "La autenticación de usuarios de biblioteca no está disponible en iOS.",
            false,
        ))
    }
}

/// Display names of the library users by id, for documents that show who
/// wrote something. Best effort: an unreadable database yields no names and
/// callers fall back to the id.
pub(crate) fn library_user_names(
    app: &AppHandle,
    registry: &LibraryBindingRegistry,
    library_id: &str,
) -> std::collections::HashMap<String, String> {
    let Ok(binding) = registry.lookup(library_id) else {
        return Default::default();
    };
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let connection = {
        let _ = app;
        match binding.root {
            Some(LibraryBindingRoot::Desktop { canonical_root }) => {
                open_existing_library_connection(&canonical_root).ok()
            }
            _ => None,
        }
    };
    #[cfg(target_os = "android")]
    let connection = match binding.root {
        Some(LibraryBindingRoot::Android { tree_uri }) => {
            open_mobile_library_connection(app, tree_uri.as_str()).ok()
        }
        _ => None,
    };
    #[cfg(target_os = "ios")]
    let connection: Option<Connection> = {
        let _ = (app, binding);
        None
    };
    let Some(connection) = connection else {
        return Default::default();
    };
    let Ok(mut statement) = connection.prepare("SELECT id, name FROM library_users") else {
        return Default::default();
    };
    statement
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
}

/// Resolves the native authorization principal for a backend request. The
/// request may identify a user, but it cannot supply that user's role or
/// contexts; those values always come from the library database bound to the
/// registered library.
pub(crate) fn backend_authorization_principal(
    app: &AppHandle,
    registry: &LibraryBindingRegistry,
    library_id: &str,
    library_user_id: &str,
) -> Result<AuthorizationPrincipal, BackendError> {
    let library_user_id = validate_library_user_id(library_user_id)?.to_string();
    let binding = registry.lookup(library_id)?;

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    let connection = {
        let _ = app;
        let Some(LibraryBindingRoot::Desktop { canonical_root }) = binding.root else {
            return Err(BackendError::new(
                BackendErrorCode::Unsupported,
                "La biblioteca no tiene una raíz de filesystem disponible.",
                true,
            ));
        };
        open_existing_library_connection(&canonical_root).map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudo abrir la base de datos de la biblioteca.",
                true,
            )
        })?
    };

    #[cfg(target_os = "android")]
    let connection = {
        let Some(LibraryBindingRoot::Android { tree_uri }) = binding.root else {
            return Err(BackendError::new(
                BackendErrorCode::Unsupported,
                "La biblioteca no tiene un grant SAF Android.",
                true,
            ));
        };
        open_mobile_library_connection(app, tree_uri.as_str()).map_err(|_| {
            BackendError::new(
                BackendErrorCode::ProviderUnavailable,
                "El adaptador SAF de la biblioteca no está disponible. Volvé a seleccionar la biblioteca.",
                true,
            )
        })?
    };

    #[cfg(target_os = "ios")]
    {
        let _ = (app, binding, library_user_id);
        return Err(BackendError::new(
            BackendErrorCode::Unsupported,
            "La autorización backend no está disponible en iOS.",
            false,
        ));
    }

    #[cfg(not(target_os = "ios"))]
    {
    let user = connection
        .query_row(
            "SELECT id, role_id FROM library_users WHERE id=?1",
            params![library_user_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                ))
            },
        )
        .optional()
        .map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudo verificar la identidad de la biblioteca.",
                true,
            )
        })?
        .ok_or_else(|| {
            BackendError::new(
                BackendErrorCode::Unauthorized,
                "La identidad de usuario no está autorizada para esta biblioteca.",
                false,
            )
        })?;
    let mut contexts = Vec::new();
    let mut statement = connection
        .prepare(
            "SELECT context_tag FROM library_user_contexts WHERE user_id=?1 ORDER BY context_tag COLLATE NOCASE",
        )
        .map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudieron leer los contextos autorizados.",
                true,
            )
        })?;
    let rows = statement
        .query_map(params![user.0], |row| row.get::<_, String>(0))
        .map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudieron leer los contextos autorizados.",
                true,
            )
        })?;
    for row in rows {
        contexts.push(row.map_err(|_| {
            BackendError::new(
                BackendErrorCode::Storage,
                "No se pudieron leer los contextos autorizados.",
                true,
            )
        })?);
    }
    Ok(AuthorizationPrincipal {
        library_id: library_id.to_string(),
        library_user_id: user.0,
        allowed_contexts: contexts,
        all_contexts: user.1 == OWNER_ROLE_ID,
    })
    }
}

fn list_roles(connection: &Connection) -> CommandResult<Vec<LibraryRoleDto>> {
    let mut statement = connection
        .prepare("SELECT id, name FROM library_roles ORDER BY sort_order, created_at, id")
        .map_err(map_sql_error)?;
    let result = statement
        .query_map([], |row| {
            Ok(LibraryRoleDto {
                id: row.get(0)?,
                name: row.get(1)?,
            })
        })
        .map_err(map_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sql_error);
    result
}

fn list_users(connection: &Connection) -> CommandResult<Vec<LibraryUserDto>> {
    let mut statement = connection.prepare(
        "SELECT u.id, u.name, u.role_id, r.name, u.password_hash IS NOT NULL, u.telegram_user_id IS NOT NULL
         FROM library_users u JOIN library_roles r ON r.id = u.role_id
         ORDER BY u.id = 'user-owner' DESC, u.created_at, u.id",
    ).map_err(map_sql_error)?;
    let users = statement
        .query_map([], |row| {
            Ok(LibraryUserDto {
                id: row.get(0)?,
                name: row.get(1)?,
                role_id: row.get(2)?,
                role_name: row.get(3)?,
                password_configured: row.get(4)?,
                telegram_linked: row.get(5)?,
                allowed_contexts: Vec::new(),
                all_contexts: false,
            })
        })
        .map_err(map_sql_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(map_sql_error)?;
    users
        .into_iter()
        .map(|user| enrich_user_contexts(connection, user))
        .collect()
}

fn enrich_user_contexts(
    connection: &Connection,
    mut user: LibraryUserDto,
) -> CommandResult<LibraryUserDto> {
    let mut statement = connection
        .prepare("SELECT context_tag FROM library_user_contexts WHERE user_id=?1 ORDER BY context_tag COLLATE NOCASE")
        .map_err(map_sql_error)?;
    user.allowed_contexts = statement
        .query_map(params![user.id], |row| row.get(0))
        .map_err(map_sql_error)?
        .collect::<Result<Vec<String>, _>>()
        .map_err(map_sql_error)?;
    user.all_contexts = user.role_id == OWNER_ROLE_ID;
    Ok(user)
}

fn normalize_context_tag(value: &str) -> CommandResult<String> {
    let trimmed = value.trim();
    let normalized = if trimmed.starts_with('#') {
        trimmed.to_string()
    } else {
        format!("#{trimmed}")
    };
    if normalized.len() < 2
        || normalized.len() > 128
        || normalized[1..].contains('#')
        || normalized.chars().any(char::is_whitespace)
    {
        return Err(error(
            "invalid_context",
            "Cada contexto debe ser una etiqueta sin espacios de hasta 128 caracteres.",
        ));
    }
    if crate::backend::library_config::is_system_context(&normalized) {
        return Err(error(
            "invalid_context",
            "El contexto #System es solo de los archivos que escribe la IA y no se asigna a usuarios.",
        ));
    }
    Ok(normalized)
}

pub fn list_library_roles(
    app: AppHandle,
    payload: LibraryDatabaseContext,
) -> CommandResult<Vec<LibraryRoleDto>> {
    list_roles(&*open_context(&app, &payload)?)
}

pub fn create_library_role(
    app: AppHandle,
    payload: CreateLibraryRolePayload,
) -> CommandResult<Vec<LibraryRoleDto>> {
    let name = normalize_name(&payload.name, "rol")?;
    let normalized = name.to_lowercase();
    let connection = open_context(&app, &payload.context)?;
    connection.execute(
        "INSERT INTO library_roles (id,name,normalized_name,sort_order,created_at,updated_at) VALUES (?1,?2,?3,1000,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP)",
        params![Uuid::new_v4().to_string(), name, normalized],
    ).map_err(map_sql_error)?;
    list_roles(&connection)
}

pub fn list_library_users(
    app: AppHandle,
    payload: LibraryDatabaseContext,
) -> CommandResult<Vec<LibraryUserDto>> {
    list_users(&*open_context(&app, &payload)?)
}

pub fn create_library_user(
    app: AppHandle,
    payload: CreateLibraryUserPayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    let name = normalize_name(&payload.name, "usuario")?;
    if payload.role_id.trim().is_empty() {
        return Err(error("invalid_role", "Elegí un rol existente."));
    }
    let connection = open_context(&app, &payload.context)?;
    let inserted = connection.execute(
        "INSERT INTO library_users (id,name,normalized_name,role_id,password_hash,created_at,updated_at)
         SELECT ?1,?2,?3,id,NULL,CURRENT_TIMESTAMP,CURRENT_TIMESTAMP FROM library_roles WHERE id=?4",
        params![Uuid::new_v4().to_string(), name, name.to_lowercase(), payload.role_id.trim()],
    ).map_err(map_sql_error)?;
    if inserted == 0 {
        return Err(error(
            "invalid_role",
            "El rol seleccionado no existe en esta biblioteca.",
        ));
    }
    list_users(&connection)
}

pub fn update_library_user_password(
    app: AppHandle,
    state: crate::host::State<'_, crate::task_manager_publication::TaskManagerPublicationState>,
    payload: UpdateLibraryUserPasswordPayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    let hash =
        hash_password(&payload.password).map_err(|message| error("invalid_password", message))?;
    // The Owner's password seals the encrypted configuration: it is sealed
    // again first, so a failure leaves the old password working.
    if payload.user_id.trim() == OWNER_USER_ID {
        crate::app_auth::owner_password_set_in_settings(&app, &payload.context, &payload.password)
            .map_err(|failure| error("locked", failure.message))?;
    }
    let connection = open_context(&app, &payload.context)?;
    let updated = connection
        .execute(
            "UPDATE library_users SET password_hash=?1, updated_at=CURRENT_TIMESTAMP WHERE id=?2",
            params![hash, payload.user_id.trim()],
        )
        .map_err(map_sql_error)?;
    if updated == 0 {
        return Err(error(
            "not_found",
            "El usuario no existe en esta biblioteca.",
        ));
    }
    crate::task_manager_publication::revoke_library_user_sessions(&state, payload.user_id.trim());
    list_users(&connection)
}

pub fn delete_library_user(
    app: AppHandle,
    state: crate::host::State<'_, crate::task_manager_publication::TaskManagerPublicationState>,
    payload: LibraryUserIdPayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    if payload.user_id == OWNER_USER_ID {
        return Err(error(
            "protected_user",
            "El usuario Owner no se puede eliminar.",
        ));
    }
    let connection = open_context(&app, &payload.context)?;
    let deleted = connection
        .execute(
            "DELETE FROM library_users WHERE id=?1",
            params![payload.user_id.trim()],
        )
        .map_err(map_sql_error)?;
    if deleted == 0 {
        return Err(error(
            "not_found",
            "El usuario no existe en esta biblioteca.",
        ));
    }
    crate::task_manager_publication::revoke_library_user_sessions(&state, payload.user_id.trim());
    list_users(&connection)
}

pub fn update_library_user_name(
    app: AppHandle,
    payload: UpdateLibraryUserNamePayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    let name = normalize_name(&payload.name, "usuario")?;
    let connection = open_context(&app, &payload.context)?;
    let updated = connection.execute(
        "UPDATE library_users SET name=?1, normalized_name=?2, updated_at=CURRENT_TIMESTAMP WHERE id=?3",
        params![name, name.to_lowercase(), payload.user_id.trim()],
    ).map_err(map_sql_error)?;
    if updated == 0 {
        return Err(error(
            "not_found",
            "El usuario no existe en esta biblioteca.",
        ));
    }
    list_users(&connection)
}

pub fn update_library_user_role(
    app: AppHandle,
    payload: UpdateLibraryUserRolePayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    if payload.user_id == OWNER_USER_ID && payload.role_id != OWNER_ROLE_ID {
        return Err(error(
            "protected_user",
            "El usuario Owner debe conservar el rol Owner.",
        ));
    }
    let connection = open_context(&app, &payload.context)?;
    let updated = connection.execute(
        "UPDATE library_users SET role_id=(SELECT id FROM library_roles WHERE id=?1), updated_at=CURRENT_TIMESTAMP WHERE id=?2 AND EXISTS (SELECT 1 FROM library_roles WHERE id=?1)",
        params![payload.role_id.trim(), payload.user_id.trim()],
    ).map_err(map_sql_error)?;
    if updated == 0 {
        let exists: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM library_users WHERE id=?1)",
                params![payload.user_id.trim()],
                |row| row.get(0),
            )
            .map_err(map_sql_error)?;
        return Err(if exists {
            error(
                "invalid_role",
                "El rol seleccionado no existe en esta biblioteca.",
            )
        } else {
            error("not_found", "El usuario no existe en esta biblioteca.")
        });
    }
    list_users(&connection)
}

pub fn update_library_user_contexts(
    app: AppHandle,
    state: crate::host::State<'_, crate::task_manager_publication::TaskManagerPublicationState>,
    payload: UpdateLibraryUserContextsPayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    if payload.user_id.trim() == OWNER_USER_ID {
        return Err(error(
            "protected_user",
            "El usuario Owner conserva acceso a todos los contextos.",
        ));
    }

    let mut context_tags: Vec<String> = Vec::with_capacity(payload.context_tags.len());
    for value in &payload.context_tags {
        let normalized = normalize_context_tag(value)?;
        if !context_tags
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case(&normalized))
        {
            context_tags.push(normalized);
        }
    }
    if context_tags.len() > 128 {
        return Err(error(
            "invalid_context",
            "Un usuario no puede tener más de 128 contextos permitidos.",
        ));
    }

    let connection = open_context(&app, &payload.context)?;
    let transaction = connection.unchecked_transaction().map_err(map_sql_error)?;
    let exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM library_users WHERE id=?1)",
            params![payload.user_id.trim()],
            |row| row.get(0),
        )
        .map_err(map_sql_error)?;
    if !exists {
        return Err(error(
            "not_found",
            "El usuario no existe en esta biblioteca.",
        ));
    }
    transaction
        .execute(
            "DELETE FROM library_user_contexts WHERE user_id=?1",
            params![payload.user_id.trim()],
        )
        .map_err(map_sql_error)?;
    for context_tag in context_tags {
        transaction
            .execute(
                "INSERT INTO library_user_contexts (user_id, context_tag) VALUES (?1, ?2)",
                params![payload.user_id.trim(), context_tag],
            )
            .map_err(map_sql_error)?;
    }
    transaction.commit().map_err(map_sql_error)?;
    crate::task_manager_publication::revoke_library_user_sessions(&state, payload.user_id.trim());
    list_users(&connection)
}

pub fn resolve_library_telegram_user(
    app: AppHandle,
    payload: ResolveTelegramUserPayload,
) -> CommandResult<Option<LibraryUserDto>> {
    if payload.telegram_user_id <= 0 || payload.telegram_chat_id <= 0 {
        return Err(error(
            "invalid_identity",
            "La identidad de Telegram no es válida.",
        ));
    }
    let connection = open_context(&app, &payload.context)?;
    connection.query_row(
        "SELECT u.id, u.name, u.role_id, r.name, u.password_hash IS NOT NULL, u.telegram_user_id IS NOT NULL
         FROM library_users u JOIN library_roles r ON r.id=u.role_id WHERE u.telegram_user_id=?1 AND u.telegram_chat_id=?2",
        params![payload.telegram_user_id, payload.telegram_chat_id],
        |row| Ok(LibraryUserDto { id: row.get(0)?, name: row.get(1)?, role_id: row.get(2)?, role_name: row.get(3)?, password_configured: row.get(4)?, telegram_linked: row.get(5)?, allowed_contexts: Vec::new(), all_contexts: false }),
    ).optional().map_err(map_sql_error)?.map(|user| enrich_user_contexts(&connection, user)).transpose()
}

/// Telegram user and chat the Owner linked, or `None` while unlinked. The
/// autonomous agent writes only to this chat.
pub(crate) fn owner_telegram_link(app: &AppHandle, context: &LibraryDatabaseContext) -> CommandResult<Option<(i64, i64)>> {
    let connection = open_context(app, context)?;
    let link = connection
        .query_row(
            "SELECT telegram_user_id, telegram_chat_id FROM library_users WHERE id=?1",
            params![OWNER_USER_ID],
            |row| Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?)),
        )
        .optional()
        .map_err(map_sql_error)?;
    Ok(match link {
        Some((Some(user_id), Some(chat_id))) if user_id > 0 && chat_id > 0 => Some((user_id, chat_id)),
        _ => None,
    })
}

pub fn find_library_user(
    app: AppHandle,
    payload: FindLibraryUserPayload,
) -> CommandResult<Option<LibraryUserDto>> {
    let name = normalize_name(&payload.name, "usuario")?;
    let connection = open_context(&app, &payload.context)?;
    connection.query_row(
        "SELECT u.id, u.name, u.role_id, r.name, u.password_hash IS NOT NULL, u.telegram_user_id IS NOT NULL
         FROM library_users u JOIN library_roles r ON r.id=u.role_id WHERE u.normalized_name=?1",
        params![name.to_lowercase()],
        |row| Ok(LibraryUserDto { id: row.get(0)?, name: row.get(1)?, role_id: row.get(2)?, role_name: row.get(3)?, password_configured: row.get(4)?, telegram_linked: row.get(5)?, allowed_contexts: Vec::new(), all_contexts: false }),
    ).optional().map_err(map_sql_error)?.map(|user| enrich_user_contexts(&connection, user)).transpose()
}

pub fn link_library_user_telegram(
    app: AppHandle,
    payload: LinkTelegramPayload,
) -> CommandResult<LibraryUserDto> {
    if payload.telegram_user_id <= 0 || payload.telegram_chat_id <= 0 {
        return Err(error(
            "invalid_identity",
            "La identidad de Telegram no es válida.",
        ));
    }
    let connection = open_context(&app, &payload.context)?;
    let transaction = connection.unchecked_transaction().map_err(map_sql_error)?;
    let existing_hash = read_existing_password_hash(&transaction, &payload.user_id)?;
    if existing_hash.is_none() {
        let exists: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM library_users WHERE id=?1)",
                params![payload.user_id.trim()],
                |row| row.get(0),
            )
            .map_err(map_sql_error)?;
        if !exists {
            return Err(error(
                "not_found",
                "El usuario no existe en esta biblioteca.",
            ));
        }
    }
    if let Some(hash) = existing_hash.as_deref() {
        if !verify_password(&payload.password, hash) {
            return Err(error(
                "invalid_credentials",
                "No se pudo verificar la contraseña.",
            ));
        }
    } else {
        let hash = hash_password(&payload.password)
            .map_err(|message| error("invalid_password", message))?;
        transaction
            .execute(
                "UPDATE library_users SET password_hash=?1 WHERE id=?2",
                params![hash, payload.user_id.trim()],
            )
            .map_err(map_sql_error)?;
    }
    let updated = transaction.execute(
        "UPDATE library_users SET telegram_user_id=?1, telegram_chat_id=?2, updated_at=CURRENT_TIMESTAMP
         WHERE id=?3 AND NOT EXISTS (SELECT 1 FROM library_users WHERE telegram_user_id=?1 AND id<>?3)",
        params![payload.telegram_user_id, payload.telegram_chat_id, payload.user_id.trim()],
    ).map_err(map_sql_error)?;
    if updated == 0 {
        return Err(error(
            "duplicate",
            "La cuenta de Telegram ya está asociada a otro usuario.",
        ));
    }
    transaction.commit().map_err(map_sql_error)?;
    list_users(&connection)?
        .into_iter()
        .find(|user| user.id == payload.user_id.trim())
        .ok_or_else(|| storage_error("No se pudo leer el usuario actualizado."))
}

pub fn unlink_library_user_telegram(
    app: AppHandle,
    payload: LibraryUserIdPayload,
) -> CommandResult<Vec<LibraryUserDto>> {
    let connection = open_context(&app, &payload.context)?;
    let updated = connection.execute("UPDATE library_users SET telegram_user_id=NULL, telegram_chat_id=NULL, updated_at=CURRENT_TIMESTAMP WHERE id=?1", params![payload.user_id.trim()]).map_err(map_sql_error)?;
    if updated == 0 {
        return Err(error(
            "not_found",
            "El usuario no existe en esta biblioteca.",
        ));
    }
    list_users(&connection)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use notia_backend_core::BackendErrorCode;

    use super::{authorize_user_in_connection, normalize_name, read_existing_password_hash};

    #[test]
    fn names_are_trimmed_and_empty_names_are_rejected() {
        assert_eq!(normalize_name("  Ana  ", "usuario").expect("name"), "Ana");
        assert!(normalize_name("   ", "usuario").is_err());
    }

    #[test]
    fn new_users_with_null_password_hash_can_start_telegram_linking() {
        let connection = Connection::open_in_memory().expect("database");
        connection
            .execute(
                "CREATE TABLE library_users (id TEXT PRIMARY KEY, password_hash TEXT)",
                [],
            )
            .expect("schema");
        connection
            .execute(
                "INSERT INTO library_users (id, password_hash) VALUES ('user-1', NULL)",
                [],
            )
            .expect("user");

        let transaction = connection.unchecked_transaction().expect("transaction");
        assert!(read_existing_password_hash(&transaction, "user-1")
            .expect("password hash")
            .is_none());
    }

    #[test]
    fn authorizes_any_existing_library_user_but_rejects_arbitrary_ids() {
        let connection = Connection::open_in_memory().expect("database");
        connection
            .execute(
                "CREATE TABLE library_users (id TEXT PRIMARY KEY, password_hash TEXT)",
                [],
            )
            .expect("schema");
        connection
            .execute(
                "INSERT INTO library_users (id, password_hash) VALUES ('user-family', 'private-hash')",
                [],
            )
            .expect("user");

        assert!(authorize_user_in_connection(&connection, "user-family").is_ok());
        let error = authorize_user_in_connection(&connection, "invented-user")
            .expect_err("arbitrary identity");
        assert_eq!(error.code, BackendErrorCode::Unauthorized);
        assert!(!error.message.contains("private-hash"));
    }
}
