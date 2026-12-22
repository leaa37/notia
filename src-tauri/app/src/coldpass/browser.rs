//! The vault the Chrome extension uses through the Host mode server
//! (`server::api::browser`). The extension works only from this computer or
//! from a device of the same local network, without signing in: it uses the
//! vault of the library the host shows with the key of the Owner signed in
//! to Notia on the host (`config_vault`). While nobody is signed in there,
//! the vault stays closed to the extension too. Locking the ColdPass view in
//! Notia does not close it, because the key is the Owner's and not the
//! view's. The extension only ever receives the credentials of the page it
//! is on.

use serde::Serialize;

use super::{
    decrypt_vault, new_id, now_ms, persist, random_password, refresh_from_file, vault_body, vault_format, vault_locator, with_adapter,
    write_sealed, ColdPassState, VaultFormat, VaultKey,
};
use crate::backend::coldpass::{
    browser_credential, credentials_for_page, parse_coldpass_markdown, should_offer_saving, upsert_coldpass_entry,
    ColdPassEntryDto, PasswordOptions,
};
use crate::backend::{BackendError, BackendErrorCode};
use crate::host::{AppHandle, Manager};

/// What the extension's «Generar contraseña» draws.
const GENERATED_PASSWORD: PasswordOptions = PasswordOptions {
    length: 20,
    include_uppercase: true,
    include_numbers: true,
    include_special_characters: true,
    avoid_ambiguous: true,
};

/// A credential of the page, as the extension fills it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserCredentialDto {
    id: String,
    name: String,
    username: String,
    password: String,
}

/// What the extension's popup shows.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BrowserVaultStatus {
    /// Name of the library the host shows; `None` without one.
    pub(crate) library: Option<String>,
    /// Whether the Owner is signed in to Notia on the host.
    pub(crate) unlocked: bool,
}

fn unavailable() -> BackendError {
    BackendError::new(BackendErrorCode::Internal, "ColdPass no está disponible.", true)
}

fn legacy_vault() -> BackendError {
    BackendError::new(
        BackendErrorCode::Forbidden,
        "Abrí ColdPass una vez en Notia para pasar el vault a la contraseña del Owner.",
        true,
    )
}

/// The library the host shows and its vault key while the Owner is signed
/// in to Notia there; `None` otherwise.
fn host_vault(app: &AppHandle) -> Result<Option<(String, VaultKey)>, BackendError> {
    let Some(library) = crate::library_catalog::selected_library(app) else {
        return Ok(None);
    };
    let Some(unlocked) = crate::config_vault::unlocked(app, &library.id) else {
        return Ok(None);
    };
    Ok(Some((library.id, VaultKey::from_data_key(&unlocked.key)?)))
}

/// The credentials stored in the library's vault; none while it has no vault.
fn read_entries(app: &AppHandle, library_id: &str, key: &VaultKey) -> Result<Vec<ColdPassEntryDto>, BackendError> {
    let locator = vault_locator(library_id)?;
    with_adapter(app, library_id, |adapter| {
        if !adapter.exists_locator(&locator)? {
            return Ok(Vec::new());
        }
        let stored = adapter.read_locator(&locator)?;
        let content = vault_body(&stored);
        match vault_format(content)? {
            VaultFormat::Owner => Ok(parse_coldpass_markdown(&decrypt_vault(content, key)?, &mut new_id)),
            VaultFormat::Legacy => Err(legacy_vault()),
        }
    })
}

/// Runs `operation` on the vault's credentials. While Notia has the vault
/// unlocked its copy is the current one (every write goes through it); the
/// window's lock is held throughout, so a write here and one there never
/// overwrite each other. `operation` returns the credentials to keep when
/// they change. `Ok(None)` while the Owner is not signed in on the host.
fn with_entries<R>(
    app: &AppHandle,
    operation: impl FnOnce(&[ColdPassEntryDto]) -> Result<(R, Option<Vec<ColdPassEntryDto>>), BackendError>,
) -> Result<Option<R>, BackendError> {
    let Some((library_id, key)) = host_vault(app)? else {
        return Ok(None);
    };
    let state = app.state::<ColdPassState>();
    let mut vaults = state.vaults.lock().map_err(|_| unavailable())?;
    let mut window = vaults.get_mut(&library_id).filter(|vault| vault.key.matches(&key));
    // A vault another device changed (the sync) is read again first.
    if let Some(vault) = window.as_deref_mut() {
        refresh_from_file(app, &library_id, vault)?;
    }
    let stored;
    let entries = match &window {
        Some(vault) => vault.entries.as_slice(),
        None => {
            stored = read_entries(app, &library_id, &key)?;
            stored.as_slice()
        }
    };
    let (result, changed) = operation(entries)?;
    if let Some(changed) = changed {
        match window {
            Some(vault) => persist(app, &library_id, vault, changed)?,
            None => {
                write_sealed(app, &library_id, &key, &changed)?;
            }
        }
    }
    Ok(Some(result))
}

/// The library the host shows and whether the extension can use its vault.
pub(crate) fn status(app: &AppHandle) -> BrowserVaultStatus {
    let library = crate::library_catalog::selected_library(app);
    let unlocked = library.as_ref().is_some_and(|library| crate::config_vault::is_unlocked(app, &library.id));
    BrowserVaultStatus { library: library.map(|library| library.name), unlocked }
}

/// The credentials that belong on `page_url`.
pub(crate) fn credentials(app: &AppHandle, page_url: &str) -> Result<Option<Vec<BrowserCredentialDto>>, BackendError> {
    with_entries(app, |entries| {
        let found = credentials_for_page(entries, page_url)
            .into_iter()
            .map(|entry| BrowserCredentialDto {
                id: entry.id.clone(),
                name: entry.name.clone(),
                username: entry.username.clone(),
                password: entry.password.clone(),
            })
            .collect();
        Ok((found, None))
    })
}

/// Whether to offer saving the sign-in just used on `page_url`.
pub(crate) fn offers_saving(app: &AppHandle, page_url: &str, username: &str, password: &str) -> Result<Option<bool>, BackendError> {
    with_entries(app, |entries| Ok((should_offer_saving(entries, page_url, username, password), None)))
}

/// Saves the sign-in used on `page_url` as a new credential.
pub(crate) fn save(app: &AppHandle, page_url: &str, username: &str, password: &str) -> Result<Option<()>, BackendError> {
    let credential = browser_credential(page_url, username, password)?;
    with_entries(app, |entries| {
        let mut changed = entries.to_vec();
        upsert_coldpass_entry(&mut changed, credential, None, &mut new_id, now_ms())?;
        Ok(((), Some(changed)))
    })
}

/// A new password from ColdPass's generator; it reads no vault.
pub(crate) fn generate() -> Result<String, BackendError> {
    random_password(&GENERATED_PASSWORD)
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;

    use crate::host::{AppHandle, AppPaths, HostPorts, Manager};

    /// An app with one library, selected, whose Owner is «owner» with
    /// `password`, signed in as in the app window. Returns the temporary
    /// folder to remove afterwards.
    pub(crate) fn app_with_owner(password: &str) -> (AppHandle, String, PathBuf) {
        let root = std::env::temp_dir().join(format!("notia-browser-vault-{}", uuid::Uuid::new_v4()));
        let folder = root.join("Biblioteca");
        std::fs::create_dir_all(folder.join("ColdPass")).expect("library folder");
        let app = crate::create_app(AppPaths::new(Some(root.join("data")), None), HostPorts::default());
        app.manage(crate::mobile_directory_picker::AndroidDirectoryPickerState::empty());
        let library_id = crate::library_catalog::add_desktop_library(&app, &folder).expect("library").id;
        let ensure = serde_json::from_value(serde_json::json!({ "libraryId": library_id })).expect("payload");
        crate::library_config::backend_ensure_library_config(ensure, &app);
        let credentials = serde_json::json!({ "libraryId": library_id, "username": "owner", "password": password });
        let payload = serde_json::from_value(credentials.clone()).expect("payload");
        crate::app_auth::app_auth_create_password(&app, payload).expect("owner password");
        let payload = serde_json::from_value(credentials).expect("payload");
        crate::app_auth::app_auth_login(&app, payload).expect("owner signed in");
        (app, library_id, root)
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::app_with_owner;
    use super::*;

    #[test]
    fn the_browser_uses_the_vault_while_the_owner_is_signed_in_on_the_host() {
        let (app, library_id, root) = app_with_owner("contraseña-del-owner");
        assert_eq!(status(&app), BrowserVaultStatus { library: Some("Biblioteca".into()), unlocked: true });

        // The window has the vault open: the browser's save reaches its copy.
        let unlock = serde_json::from_value(serde_json::json!({ "libraryId": library_id, "password": "contraseña-del-owner" }))
            .expect("payload");
        super::super::unlock_with_password(&app, unlock).expect("window unlock");
        save(&app, "https://www.ejemplo.com/ingresar", "ana", "secreta-1").expect("save").expect("signed in");
        let window_names: Vec<String> = app.state::<ColdPassState>().vaults.lock().expect("vaults")[&library_id]
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(window_names, ["ejemplo.com"]);

        // Locking the ColdPass view leaves the browser working.
        app.state::<ColdPassState>().lock_library(&library_id);
        let found = credentials(&app, "https://login.ejemplo.com/").expect("read").expect("signed in");
        assert_eq!((found.len(), found[0].username.as_str(), found[0].password.as_str()), (1, "ana", "secreta-1"));
        assert_eq!(offers_saving(&app, "https://ejemplo.com/", "ana", "x").expect("offer"), Some(false));
        assert_eq!(offers_saving(&app, "https://ejemplo.com/", "beto", "x").expect("offer"), Some(true));
        assert_eq!(generate().expect("generate").chars().count(), 20);

        // Signing the Owner out of Notia closes it to the browser too.
        let logout = serde_json::from_value(serde_json::json!({ "libraryId": library_id })).expect("payload");
        crate::app_auth::app_auth_logout(&app, logout).expect("sign out");
        assert!(!status(&app).unlocked);
        assert!(credentials(&app, "https://ejemplo.com/").expect("read").is_none());
        assert!(save(&app, "https://otro.com/", "beto", "x").expect("save").is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_vault_changed_on_another_device_is_read_again_before_saving() {
        let (app, library_id, root) = app_with_owner("contraseña-del-owner");
        // Another device saved a credential; the sync wrote its vault here.
        save(&app, "https://otro.com/", "beto", "secreta-2").expect("save").expect("signed in");
        let unlock = serde_json::from_value(serde_json::json!({ "libraryId": library_id, "password": "contraseña-del-owner" }))
            .expect("payload");
        super::super::unlock_with_password(&app, unlock).expect("window unlock");
        let sealed_before = app.state::<ColdPassState>().vaults.lock().expect("vaults")[&library_id].sealed.clone();
        // Meanwhile the file changes behind the open window.
        app.state::<ColdPassState>().lock_library(&library_id);
        save(&app, "https://tercero.com/", "caro", "secreta-3").expect("save").expect("signed in");
        let unlock = serde_json::from_value(serde_json::json!({ "libraryId": library_id, "password": "contraseña-del-owner" }))
            .expect("payload");
        super::super::unlock_with_password(&app, unlock).expect("window unlock again");
        {
            let state = app.state::<ColdPassState>();
            let mut vaults = state.vaults.lock().expect("vaults");
            let vault = vaults.get_mut(&library_id).expect("vault");
            // The window's copy as it was before the other device's save.
            vault.sealed = sealed_before;
            vault.entries.retain(|entry| entry.name != "tercero.com");
        }
        let refreshed = crate::host::async_runtime::block_on(super::super::coldpass_refresh(
            app.clone(),
            serde_json::from_value(serde_json::json!({ "libraryId": library_id })).expect("payload"),
        ))
        .expect("refresh");
        assert_eq!(refreshed.entries.len(), 2, "the window shows what arrived");
        let _ = std::fs::remove_dir_all(root);
    }
}
