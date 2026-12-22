//! Tauri host of Notia. The application lives in `notia-app`; this crate only
//! builds it with the paths and platform ports of the window, forwards the
//! single `app_invoke` command of the WebView to its registry, and keeps what belongs to the
//! window itself (controls, dragging, exit, Windows and Linux tray, tabs moving
//! between windows in `desktop_windows`) and the native Android plugins.

use std::sync::Arc;

use notia_app::host::dialog::{DialogFilter, DialogPort, FilePath, Url};
use notia_app::host::plugin::{AndroidPluginRegistrar, PluginApi};
use notia_app::host::{Asset, AssetSource, AppContext, AppPaths, EventSink, HostPorts};
use notia_app::registry::{dispatch_app_invoke, Dispatch, APP_INVOKE};
use serde::Deserialize;
use tauri::ipc::{InvokeBody, InvokeError};
use tauri::{Emitter, Manager, Wry};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WindowControlPayload {
    action: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotiaLogPayload {
    level: String,
    module: String,
    message: String,
    #[serde(default)]
    data: Option<String>,
}

#[tauri::command]
fn notia_log(payload: NotiaLogPayload) {
    let log_level = match payload.level.as_str() {
        "error" => log::Level::Error,
        "warn" => log::Level::Warn,
        "info" => log::Level::Info,
        "perf" => log::Level::Info,
        _ => log::Level::Debug,
    };
    let data_suffix = payload.data.unwrap_or_default();
    if payload.module == "telegram-ai" {
        log::log!(
            target: "notia_telegram_ai",
            log_level,
            "[notia:js:telegram-ai] {} {}",
            payload.message,
            data_suffix
        );
    } else {
        log::log!(
            log_level,
            "[notia:js:{}] {} {}",
            payload.module,
            payload.message,
            data_suffix
        );
    }
}

#[tauri::command]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn window_control(window: tauri::Window, payload: WindowControlPayload) {
    match payload.action.as_str() {
        "minimize" => {
            let _ = window.minimize();
        }
        "maximize" => {
            if window.is_maximized().unwrap_or(false) {
                let _ = window.unmaximize();
            } else {
                let _ = window.maximize();
            }
        }
        "fullscreen" => {
            let is_fullscreen = window.is_fullscreen().unwrap_or(false);
            let _ = window.set_fullscreen(!is_fullscreen);
        }
        // The interface already saved: a secondary window closes for good.
        "close" => crate::desktop_windows::close_after_save(&window),
        _ => {}
    }
}

#[tauri::command]
#[cfg(any(target_os = "android", target_os = "ios"))]
fn window_control(_window: tauri::Window, payload: WindowControlPayload) {
    let _ = payload.action;
}

/// The backend this window works with in another process: the daemon of a
/// computer with «Mantener Notia activo en segundo plano» on, or Android's
/// backend process with «Backend en un proceso aparte» on (see
/// `notia_app::server::daemon` and `android_process`).
struct DaemonWindow(notia_app::server::daemon::DaemonInfo);

/// Where the interface finds its backend: `null` for the application of this
/// window (IPC), or the daemon's address and token.
#[tauri::command]
fn window_backend(app: tauri::AppHandle) -> Option<serde_json::Value> {
    let daemon = app.try_state::<DaemonWindow>()?;
    Some(serde_json::json!({ "url": format!("http://127.0.0.1:{}", daemon.0.port), "token": daemon.0.token }))
}

/// The log of this window's process, when the backend runs in another one
/// (daemon or Android's backend process): «Exportar diagnóstico» adds it to
/// the backend's report. Empty otherwise: the report already has it.
#[tauri::command]
fn window_log(app: tauri::AppHandle) -> Vec<String> {
    if app.try_state::<DaemonWindow>().is_none() {
        return Vec::new();
    }
    notia_app::diagnostics::recent_lines()
}

/// Runs a call of a native plugin of this window for Android's backend
/// process (event `daemon-native`): the calls that need the screen, such
/// as the folder picker or the fingerprint. Only the plugins this window
/// registered for that answer.
#[tauri::command]
async fn window_native(plugin: String, command: String, payload: serde_json::Value) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "android")]
    {
        let handle = window_plugins()
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(&plugin)
            .cloned()
            .ok_or_else(|| "Esta ventana no tiene ese plugin.".to_string())?;
        handle
            .run_mobile_plugin_async::<serde_json::Value>(&command, payload)
            .await
            .map_err(|error| error.to_string())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = (plugin, command, payload);
        Err("Solo Android usa plugins nativos.".to_string())
    }
}

/// The Kotlin plugins of the window's process when the backend runs in its
/// own (by class): the ones whose calls need the screen. `load` also runs
/// for them (the system bars, the WebView's priority).
#[cfg(target_os = "android")]
const WINDOW_PLUGINS: &[(&str, &str)] = &[
    ("notia-continuity", "ContinuityPlugin"),
    ("notia-biometric", "BiometricPlugin"),
    ("notia-mobile", "DirectoryPickerPlugin"),
    ("notia-speech-permission", "SpeechPermissionPlugin"),
    ("notia-location", "LocationPlugin"),
];

#[cfg(target_os = "android")]
fn window_plugins() -> &'static std::sync::Mutex<std::collections::HashMap<String, tauri::plugin::PluginHandle<Wry>>> {
    static PLUGINS: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, tauri::plugin::PluginHandle<Wry>>>> =
        std::sync::OnceLock::new();
    PLUGINS.get_or_init(Default::default)
}

/// With the backend in another process, registers the window's plugin of
/// the hook `name`, if it has one. A recreated activity replaces it.
#[cfg(target_os = "android")]
fn register_window_plugin(name: &str, api: &tauri::plugin::PluginApi<Wry, ()>) {
    let Some((_, class)) = WINDOW_PLUGINS.iter().find(|(hook, _)| *hook == name) else { return };
    match api.register_android_plugin("com.gabriel.notia", class) {
        Ok(handle) => {
            window_plugins().lock().unwrap_or_else(|error| error.into_inner()).insert((*class).to_string(), handle);
        }
        Err(_) => log::warn!("[notia:host] the window could not register {class}"),
    }
}

/// A filter of the picker the daemon asks this window to show.
#[derive(serde::Deserialize)]
#[cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]
struct WindowPickFilter {
    name: String,
    extensions: Vec<String>,
}

/// Shows the native picker the daemon asked for (event `daemon-dialog`):
/// the daemon has no window of its own. Title and filters come from the
/// daemon's command; the chosen path, or `null` when the person cancelled.
#[tauri::command]
async fn window_pick(app: tauri::AppHandle, kind: String, title: Option<String>, filters: Vec<WindowPickFilter>) -> Option<String> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        use tauri_plugin_dialog::DialogExt;
        let mut builder = app.dialog().file();
        if let Some(title) = title {
            builder = builder.set_title(title);
        }
        for filter in &filters {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            builder = builder.add_filter(filter.name.clone(), &extensions);
        }
        let chosen = tauri::async_runtime::spawn_blocking(move || match kind.as_str() {
            "folder" => builder.blocking_pick_folder(),
            _ => builder.blocking_pick_file(),
        })
        .await
        .ok()
        .flatten()?;
        chosen.into_path().ok().map(|path| path.to_string_lossy().into_owned())
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, kind, title, filters);
        None
    }
}

/// This window saved to exit; with several windows the app exits once the
/// last one did (`desktop_windows::confirm_exit`).
#[tauri::command]
fn exit_application(app: tauri::AppHandle, window: tauri::Window) {
    crate::desktop_windows::confirm_exit(&app, window.label());
}

#[tauri::command]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn start_window_dragging(window: tauri::Window) {
    let _ = window.start_dragging();
}

#[tauri::command]
#[cfg(any(target_os = "android", target_os = "ios"))]
fn start_window_dragging(_window: tauri::Window) {}

#[tauri::command]
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn start_window_dragging_with_restore(window: tauri::Window) {
    if window.is_fullscreen().unwrap_or(false) {
        let _ = window.set_fullscreen(false);
    }
    if window.is_maximized().unwrap_or(false) {
        let _ = window.unmaximize();
    }
    let _ = window.start_dragging();
}

#[tauri::command]
#[cfg(any(target_os = "android", target_os = "ios"))]
fn start_window_dragging_with_restore(_window: tauri::Window) {}

/// The Tauri app the ports talk to now. Android recreates the activity, and
/// with it Tauri, inside the same process (rotation aside, coming back
/// from Recents or after the system took the window back): the application
/// is built once per process and its ports follow the newest Tauri app.
static CURRENT_TAURI: std::sync::RwLock<Option<tauri::AppHandle>> = std::sync::RwLock::new(None);

fn set_current_tauri(app: &tauri::AppHandle) {
    *CURRENT_TAURI.write().unwrap_or_else(|error| error.into_inner()) = Some(app.clone());
}

fn current_tauri() -> Option<tauri::AppHandle> {
    CURRENT_TAURI.read().unwrap_or_else(|error| error.into_inner()).clone()
}

/// The application of this process, built by the first Tauri app.
static APPLICATION: std::sync::OnceLock<AppContext> = std::sync::OnceLock::new();

/// Delivers the events of the application to the WebView.
struct WebviewEvents;

impl EventSink for WebviewEvents {
    fn emit(&self, event: &str, payload: serde_json::Value) -> Result<(), String> {
        match current_tauri() {
            Some(app) => app.emit(event, payload).map_err(|error| error.to_string()),
            None => Ok(()),
        }
    }
}

/// Serves the interface bundle embedded in the executable.
struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn get(&self, path: &str) -> Option<Asset> {
        current_tauri()?
            .asset_resolver()
            .get(path.to_string())
            .map(|asset| Asset::new(asset.bytes().to_vec(), asset.mime_type().to_string()))
    }
}

/// Native pickers of the dialog plugin.
struct NativeDialogs;

impl NativeDialogs {
    fn builder(&self, title: Option<&str>) -> Option<tauri_plugin_dialog::FileDialogBuilder<Wry>> {
        use tauri_plugin_dialog::DialogExt;
        let builder = current_tauri()?.dialog().file();
        Some(match title {
            Some(title) => builder.set_title(title),
            None => builder,
        })
    }
}

fn picked(path: tauri_plugin_dialog::FilePath) -> FilePath {
    match path {
        tauri_plugin_dialog::FilePath::Path(path) => FilePath::Path(path),
        tauri_plugin_dialog::FilePath::Url(url) => FilePath::Url(Url::new(url.as_str())),
    }
}

impl DialogPort for NativeDialogs {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn pick_folder(&self, title: Option<&str>) -> Option<FilePath> {
        self.builder(title)?.blocking_pick_folder().map(picked)
    }

    /// Android picks library folders through the SAF plugin, not the dialog.
    #[cfg(any(target_os = "android", target_os = "ios"))]
    fn pick_folder(&self, _title: Option<&str>) -> Option<FilePath> {
        None
    }

    fn pick_file(&self, title: Option<&str>, filters: &[DialogFilter]) -> Option<FilePath> {
        let mut builder = self.builder(title)?;
        for filter in filters {
            let extensions: Vec<&str> = filter.extensions.iter().map(String::as_str).collect();
            builder = builder.add_filter(filter.name.clone(), &extensions);
        }
        builder.blocking_pick_file().map(picked)
    }
}

/// A Kotlin plugin registered through Tauri. The handle lives in a slot per
/// class: a recreated activity registers its plugins again and the slot
/// takes the new handle, so the states the application kept from the first
/// activity reach the plugin of the current one.
#[cfg(target_os = "android")]
struct NativePlugin(Arc<std::sync::RwLock<tauri::plugin::PluginHandle<Wry>>>);

#[cfg(target_os = "android")]
impl NativePlugin {
    fn handle(&self) -> tauri::plugin::PluginHandle<Wry> {
        self.0.read().unwrap_or_else(|error| error.into_inner()).clone()
    }
}

#[cfg(target_os = "android")]
impl notia_app::host::plugin::MobilePlugin for NativePlugin {
    fn run(&self, command: &str, payload: serde_json::Value) -> Result<serde_json::Value, String> {
        self.handle()
            .run_mobile_plugin::<serde_json::Value>(command, payload)
            .map_err(|error| error.to_string())
    }

    fn run_async(&self, command: String, payload: serde_json::Value) -> notia_app::host::plugin::MobileFuture {
        let handle = self.handle();
        Box::pin(async move {
            handle
                .run_mobile_plugin_async::<serde_json::Value>(&command, payload)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

#[cfg(target_os = "android")]
fn android_registrar(api: tauri::plugin::PluginApi<Wry, ()>) -> Option<AndroidPluginRegistrar> {
    type Slots = std::collections::HashMap<String, Arc<std::sync::RwLock<tauri::plugin::PluginHandle<Wry>>>>;
    static SLOTS: std::sync::Mutex<Option<Slots>> = std::sync::Mutex::new(None);
    Some(Box::new(move |package: &str, class: &str| {
        let handle = api.register_android_plugin(package, class).map_err(|error| error.to_string())?;
        let mut slots = SLOTS.lock().unwrap_or_else(|error| error.into_inner());
        let slot = match slots.get_or_insert_with(Default::default).entry(format!("{package}.{class}")) {
            std::collections::hash_map::Entry::Occupied(slot) => {
                *slot.get().write().unwrap_or_else(|error| error.into_inner()) = handle;
                Arc::clone(slot.get())
            }
            std::collections::hash_map::Entry::Vacant(slot) => Arc::clone(slot.insert(Arc::new(std::sync::RwLock::new(handle)))),
        };
        Ok(notia_app::host::plugin::PluginHandle::new(Arc::new(NativePlugin(slot))))
    }))
}

#[cfg(not(target_os = "android"))]
fn android_registrar(_api: tauri::plugin::PluginApi<Wry, ()>) -> Option<AndroidPluginRegistrar> {
    None
}

/// Lets native plugins (Android AI stream) push messages to the application.
fn install_channel_factory() {
    notia_app::host::ipc::set_channel_factory(Box::new(|callback| {
        let channel = tauri::ipc::Channel::<serde_json::Value>::new(move |body| {
            let body = match body {
                tauri::ipc::InvokeResponseBody::Json(text) => notia_app::host::ipc::InvokeResponseBody::Json(text),
                tauri::ipc::InvokeResponseBody::Raw(bytes) => notia_app::host::ipc::InvokeResponseBody::Raw(bytes),
            };
            if let Err(error) = callback(body) {
                log::warn!("[notia:ipc] channel message rejected: {error}");
            }
            Ok(())
        });
        let identity = serde_json::to_value(&channel).unwrap_or(serde_json::Value::Null);
        let guard: Arc<dyn std::any::Any + Send + Sync> = Arc::new(channel);
        (identity, guard)
    }));
}

/// Takes the data folder for this process. If the headless server (or
/// another window) already uses it, tells the person and closes: two
/// processes over the same databases would corrupt them.
#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn hold_data_dir(app: &tauri::AppHandle, data_dir: &std::path::Path) {
    match notia_app::host::DataDirLock::acquire(data_dir) {
        Ok(lock) => {
            app.manage(lock);
        }
        Err(message) => {
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            log::error!("[notia] data folder unavailable: {message}");
            app.dialog()
                .message(message)
                .title("Notia ya está en uso")
                .kind(MessageDialogKind::Error)
                .blocking_show();
            std::process::exit(1);
        }
    }
}

/// First plugin: builds the application with the paths and ports of Tauri.
fn host_plugin() -> tauri::plugin::TauriPlugin<Wry> {
    tauri::plugin::Builder::new("notia-host")
        .setup(|app, _api| {
            set_current_tauri(app);
            // A recreated activity finds the application running: its
            // databases, caches, models and sync stay as they were, and
            // the new window only paints.
            if let Some(context) = APPLICATION.get() {
                log::info!("[notia:host] the window came back; the application keeps running");
                app.manage(context.clone());
                return Ok(());
            }
            let data_dir = app.path().app_data_dir().ok();
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            if let Some(data_dir) = &data_dir {
                // «Mantener Notia activo en segundo plano»: the application
                // runs in the daemon and this window is its client.
                let resources = app.path().resource_dir().ok();
                if let Some(info) = notia_app::server::daemon::window_link(data_dir, resources.as_deref()) {
                    log::info!("[notia:host] the window works with the daemon");
                    app.manage(DaemonWindow(info));
                    return Ok(());
                }
                hold_data_dir(app, data_dir);
            }
            #[cfg(target_os = "android")]
            if let Some(data_dir) = &data_dir {
                // «Backend en un proceso aparte»: MainActivity started it.
                match notia_app::server::daemon::android_window(data_dir) {
                    notia_app::server::daemon::AndroidWindow::Process(info) => {
                        log::info!("[notia:host] the window works with the backend process");
                        app.manage(DaemonWindow(info));
                        return Ok(());
                    }
                    notia_app::server::daemon::AndroidWindow::Local(Some(lock)) => {
                        log::warn!("[notia:host] the backend process did not start; the window runs the application");
                        // Kept for the process: the application outlives the activity.
                        static WINDOW_LOCK: std::sync::OnceLock<notia_app::host::DataDirLock> = std::sync::OnceLock::new();
                        let _ = WINDOW_LOCK.set(lock);
                    }
                    notia_app::server::daemon::AndroidWindow::Local(None) => {}
                }
            }
            let paths = AppPaths::new(data_dir, app.path().resource_dir().ok());
            let ports = HostPorts {
                events: Some(Arc::new(WebviewEvents)),
                assets: Some(Arc::new(EmbeddedAssets)),
                dialogs: Some(Arc::new(NativeDialogs)),
            };
            let context = APPLICATION.get_or_init(|| notia_app::create_app(paths, ports)).clone();
            notia_app::start_device_services(&context);
            app.manage(context);
            Ok(())
        })
        .build()
}

/// Runs a startup hook of the application as a Tauri plugin with its name,
/// so its Kotlin plugin is registered under the name the WebView expects.
fn startup_plugin(hook: notia_app::host::plugin::TauriPlugin) -> tauri::plugin::TauriPlugin<Wry> {
    tauri::plugin::Builder::new(hook.name())
        .setup(move |app, api| {
            // With a daemon the application (and its hooks) runs there.
            let Some(context) = app.try_state::<AppContext>().map(|context| context.inner().clone()) else {
                #[cfg(target_os = "android")]
                if app.try_state::<DaemonWindow>().is_some() {
                    register_window_plugin(hook.name(), &api);
                }
                return Ok(());
            };
            hook.run_setup(&context, PluginApi::new(android_registrar(api)))
        })
        .build()
}

/// Runs a command of the interface on its lane (`command_lanes`), off the
/// WebView's thread: on Android the page waits for that thread
/// (`postMessage` of the JavaScript bridge), and on Windows it is the
/// window's. Commands of one module keep their order (shared notes and
/// recording chunks rely on it); different modules run at the same time. A
/// command that returns a task still runs it on the async runtime. A command
/// that panics answers an error, so the interface never waits forever.
fn run_on_lane(app: AppContext, label: String, body: serde_json::Value, resolver: tauri::ipc::InvokeResolver<Wry>) {
    let command = body.get("command").and_then(serde_json::Value::as_str).unwrap_or_default().to_string();
    let lane = notia_app::registry::command_lane(&command);
    notia_app::host::command_lanes::run(lane, move || {
        let dispatched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            notia_app::host::command_lanes::timed(&command, lane, || dispatch_app_invoke(&app, &label, &body))
        }));
        match dispatched {
            Ok(Dispatch::Ready(reply)) => resolver.respond(reply.map_err(InvokeError)),
            Ok(Dispatch::Pending(task)) => resolver.respond_async(async move { task.await.map_err(InvokeError) }),
            Err(_) => {
                log::error!("[notia:host] command {command} panicked");
                resolver.reject(format!("La operación {command} falló de forma inesperada. Probá de nuevo."));
            }
        }
    });
}

fn invoke_body(body: &InvokeBody) -> serde_json::Value {
    match body {
        InvokeBody::Json(value) => value.clone(),
        InvokeBody::Raw(_) => serde_json::Value::Object(Default::default()),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Android starts here, never through `main`: without this the phone
    // would log nothing.
    notia_app::diagnostics::init_logging();
    // Once per process: Tauri refuses a second runtime, and Android runs
    // this again each time it recreates the activity.
    static RUNTIME: std::sync::Once = std::sync::Once::new();
    RUNTIME.call_once(|| tauri::async_runtime::set(notia_app::host::async_runtime::handle()));
    install_channel_factory();

    // The dialog plugin goes first: the host plugin may need it to report
    // that the data folder is in use.
    let mut builder = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(host_plugin())
        .manage(crate::desktop_windows::WindowsState::default());
    for hook in notia_app::startup_hooks() {
        builder = builder.plugin(startup_plugin(hook));
    }

    #[cfg(any(target_os = "windows", target_os = "linux"))]
    let builder = crate::desktop_tray::configure(builder);

    let window_commands: fn(tauri::ipc::Invoke<Wry>) -> bool = tauri::generate_handler![
        notia_log,
        window_backend,
        window_pick,
        window_native,
        window_log,
        window_control,
        exit_application,
        start_window_dragging,
        start_window_dragging_with_restore,
        crate::desktop_windows::window_tabs_state,
        crate::desktop_windows::window_tabs_seed_opened,
        crate::desktop_windows::window_tabs_library,
        crate::desktop_windows::window_tab_drag_start,
        crate::desktop_windows::window_tab_drop,
        crate::desktop_windows::window_tab_drag_end,
        crate::desktop_windows::window_tab_detach,
        crate::desktop_windows::window_tabs_merge,
        crate::desktop_windows::window_tabs_released,
        crate::desktop_windows::window_tabs_emptied,
    ];

    builder
        .invoke_handler(move |invoke| {
            // The interface reaches the application only through `app_invoke`;
            // any other command belongs to the window.
            if invoke.message.command() != APP_INVOKE {
                return window_commands(invoke);
            }
            let webview = invoke.message.webview();
            let Some(app) = webview.try_state::<AppContext>() else {
                invoke.resolver.reject("Notia todavía se está iniciando.");
                return true;
            };
            let body = invoke_body(invoke.message.payload());
            let label = webview.window().label().to_string();
            let app = app.inner().clone();
            run_on_lane(app, label, body, invoke.resolver);
            true
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
