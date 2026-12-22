//! The daemon of this computer: `notia --daemon` runs the application
//! without a window, with the same data as the window, and serves it on
//! 127.0.0.1 only (plain HTTP, `ServerKind::Local`). The app window then
//! becomes its client (`src-tauri/src/tauri_host.rs`): closing, reopening or
//! a crash of the window never stops Telegram, the sync or a transcription.
//!
//! - `<data>/daemon.json` (`DaemonInfo`: port, token, process id), readable
//!   only by the person, says where the daemon listens and the token its
//!   window sends (`x-notia-token`). It goes away when the daemon ends.
//! - The window starts it when «Mantener Notia activo en segundo plano» is
//!   on (`background.keepRunning` of the device preferences) and none runs.
//! - `POST /api/daemon/stop` (with the token) ends it: the window asks it
//!   when that preference was turned off.
//! - The native pickers (choose a folder or a file) are shown by the window
//!   on the daemon's behalf (`daemon_dialogs`).

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rand::RngCore;
use serde::{Deserialize, Serialize};

use super::api::{ApiServer, ServerKind};
use crate::host::plugin::PluginApi;
use crate::host::{AppPaths, DataDirLock, HostPorts, Manager};

const INFO_FILE: &str = "daemon.json";

/// Where the daemon listens and how its window authenticates.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DaemonInfo {
    pub port: u16,
    pub token: String,
    pub pid: u32,
}

/// The info file of the daemon of the data folder `data_dir`.
pub fn info_path(data_dir: &Path) -> PathBuf {
    data_dir.join(INFO_FILE)
}

/// The daemon of `data_dir`, as its info file says (it may have died).
pub fn read_info(data_dir: &Path) -> Option<DaemonInfo> {
    serde_json::from_str(&std::fs::read_to_string(info_path(data_dir)).ok()?).ok()
}

/// Whether the command line asks for the daemon.
pub fn requested(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|argument| argument == "--daemon")
}

fn write_info(data_dir: &Path, info: &DaemonInfo) -> Result<(), String> {
    let path = info_path(data_dir);
    let text = serde_json::to_string(info).map_err(|_| "No se pudo preparar el daemon.".to_string())?;
    std::fs::write(&path, text).map_err(|_| "No se pudo guardar la dirección del daemon.".to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
/// Runs the daemon until it is stopped; returns the process exit code.
/// `--data-dir` and `--resource-dir` as in the headless mode.
pub fn run(args: Vec<String>) -> i32 {
    let value = |name: &str| args.iter().position(|argument| argument == name).and_then(|index| args.get(index + 1)).map(PathBuf::from);
    let Some(data_dir) = value("--data-dir").or_else(super::headless::default_data_dir) else {
        eprintln!("No se pudo determinar la carpeta de datos; indicá --data-dir.");
        return 2;
    };
    let resource_dir = value("--resource-dir").or_else(|| std::env::current_exe().ok()?.parent().map(Path::to_path_buf));
    match serve(data_dir, resource_dir) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    }
}

#[cfg(not(target_os = "android"))]
fn serve(data_dir: PathBuf, resource_dir: Option<PathBuf>) -> Result<(), String> {
    serve_with(data_dir, resource_dir, |_| None, |_| {})
}

/// Serves the application of `data_dir` on 127.0.0.1 until it is stopped.
/// `native` gives the startup hooks the registrar of their native plugins
/// (Android's backend process); the desktop daemon has none.
pub(crate) fn serve_with(
    data_dir: PathBuf,
    resource_dir: Option<PathBuf>,
    native: impl Fn(Arc<super::daemon_dialogs::RelayDialogs>) -> Option<crate::host::plugin::AndroidPluginRegistrar>,
    ready: impl FnOnce(&crate::host::AppContext),
) -> Result<(), String> {
    std::fs::create_dir_all(&data_dir).map_err(|_| "No se pudo preparar la carpeta de datos.".to_string())?;
    let lock = DataDirLock::acquire(&data_dir)?;
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).map_err(|_| "No se pudo abrir el puerto local del daemon.".to_string())?;
    let port = listener.local_addr().map_err(|_| "No se pudo leer el puerto del daemon.".to_string())?.port();
    let mut bytes = [0_u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();

    let dialogs = Arc::new(super::daemon_dialogs::RelayDialogs::default());
    let ports = HostPorts { events: None, assets: None, dialogs: Some(dialogs.clone()) };
    // Android's `create_app` keeps no hub (its window is local): the
    // backend's process sends every event to one for its window.
    #[cfg(target_os = "android")]
    let android_hub = Arc::new(super::events::EventHub::default());
    #[cfg(target_os = "android")]
    let ports = HostPorts { events: Some(Arc::new(super::events::TeeEvents { first: None, hub: android_hub.clone() })), ..ports };
    let app = crate::create_app(AppPaths::new(Some(data_dir.clone()), resource_dir), ports);
    #[cfg(target_os = "android")]
    app.manage(super::SharedEventHub(android_hub));
    // The window's calls must find the hub before a hook asks the window.
    let hub = app.state::<super::SharedEventHub>().inner().0.clone();
    dialogs.attach(hub.clone());
    for hook in crate::startup_hooks() {
        let name = hook.name();
        if let Err(error) = hook.run_setup(&app, PluginApi::new(native(dialogs.clone()))) {
            log::error!("[notia:daemon] startup hook {name} failed: {error}");
        }
    }
    crate::start_device_services(&app);
    ready(&app);
    let server = Arc::new(
        ApiServer::new(app, hub, None, ServerKind::Local, None, Some(lock))
            .with_local_token(token.clone())
            .with_dialogs(dialogs),
    );
    write_info(&data_dir, &DaemonInfo { port, token, pid: std::process::id() })?;
    log::info!("[notia:daemon] listening on 127.0.0.1:{port}");
    super::api::run_plain(listener, server);
    let _ = std::fs::remove_file(info_path(&data_dir));
    Ok(())
}

// ---------- The window's side ----------

/// How long the window waits for a daemon it just started.
const START_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Whether the person asked to keep Notia running in the background on
/// this device (`background.keepRunning` of the device preferences).
fn keep_running(data_dir: &Path) -> bool {
    std::fs::read_to_string(data_dir.join("device-preferences.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|preferences| preferences["background"]["keepRunning"].as_bool())
        .unwrap_or(false)
}

/// Whether the person asked for the backend in its own process on this
/// Android device (`background.separateProcess`). Off by default.
pub fn separate_process(data_dir: &Path) -> bool {
    std::fs::read_to_string(data_dir.join("device-preferences.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|preferences| preferences["background"]["separateProcess"].as_bool())
        .unwrap_or(false)
}

/// How long the Android window waits for the backend's process (the
/// activity started it just before). It blocks the window's start, so it
/// stays short: the process opens its port right after its databases.
#[cfg(target_os = "android")]
const PROCESS_START_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
/// The process takes the data folder's lock as soon as its library loads;
/// before this the window never takes it, or it would win the race.
#[cfg(target_os = "android")]
const PROCESS_LOCK_GRACE: std::time::Duration = std::time::Duration::from_secs(8);

/// Who runs the application for an Android window.
#[cfg(target_os = "android")]
pub enum AndroidWindow {
    /// The backend's own process («Backend en un proceso aparte»).
    Process(DaemonInfo),
    /// The window itself, as always. With the lock of the data folder
    /// when the option is on but the process did not start, so a process
    /// that starts late cannot run beside it.
    Local(Option<DataDirLock>),
}

/// Decides who runs the application for the Android window:
/// - option on: the process `MainActivity` bound, once it answers; if it
///   dies or never starts (its lock frees), the window;
/// - option off: the window; a process still running (the option was just
///   turned off) is asked to stop first.
#[cfg(target_os = "android")]
pub fn android_window(data_dir: &Path) -> AndroidWindow {
    if !separate_process(data_dir) {
        if let Some(info) = alive(data_dir) {
            let _ = request(&info, "POST", "/api/daemon/stop");
            wait_until(|| alive(data_dir).is_none(), std::time::Duration::from_secs(5));
        }
        return AndroidWindow::Local(None);
    }
    let mut found = None;
    let started = std::time::Instant::now();
    wait_until(
        || {
            if let Some(info) = alive(data_dir) {
                found = Some(AndroidWindow::Process(info));
            } else if started.elapsed() < PROCESS_LOCK_GRACE {
                return false;
            } else if let Ok(lock) = DataDirLock::acquire(data_dir) {
                // Nobody holds the data: the process is not starting.
                found = Some(AndroidWindow::Local(Some(lock)));
            }
            found.is_some()
        },
        PROCESS_START_WAIT,
    );
    found.unwrap_or_else(|| {
        // The process holds the data but does not answer: SQLite keeps the
        // databases consistent between processes; the window goes on.
        log::error!("[notia:host] the backend process holds the data but does not answer");
        AndroidWindow::Local(None)
    })
}

/// One request to the daemon on 127.0.0.1; the status code of its answer.
fn request(info: &DaemonInfo, method: &str, path: &str) -> Option<u16> {
    use std::io::{Read, Write};
    let address = SocketAddr::from(([127, 0, 0, 1], info.port));
    let mut stream = std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500)).ok()?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nx-notia-token: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        info.token
    );
    stream.write_all(request.as_bytes()).ok()?;
    let mut head = [0_u8; 64];
    let read = stream.read(&mut head).ok()?;
    let line = std::str::from_utf8(&head[..read]).ok()?;
    line.split_whitespace().nth(1)?.parse().ok()
}

fn alive(data_dir: &Path) -> Option<DaemonInfo> {
    let info = read_info(data_dir)?;
    (request(&info, "GET", "/api/health") == Some(200)).then_some(info)
}

#[cfg(not(target_os = "android"))]
/// The daemon the app window works with, if any:
/// - with «Mantener Notia activo en segundo plano» on, the running one, or
///   a new one started now (`notia --daemon`, detached from the window);
/// - with it off, none: a running daemon is asked to stop, so the window
///   takes the data folder.
///
/// `None` also when the daemon cannot start: the window then runs the
/// application itself, as always.
pub fn window_link(data_dir: &Path, resource_dir: Option<&Path>) -> Option<DaemonInfo> {
    let wanted = keep_running(data_dir);
    let running = alive(data_dir);
    match (wanted, running) {
        (true, Some(info)) => Some(info),
        (false, Some(info)) => {
            let _ = request(&info, "POST", "/api/daemon/stop");
            wait_until(|| alive(data_dir).is_none(), std::time::Duration::from_secs(5));
            None
        }
        (true, None) => {
            let _ = std::fs::remove_file(info_path(data_dir));
            spawn(data_dir, resource_dir).ok()?;
            let mut started = None;
            wait_until(
                || {
                    started = alive(data_dir);
                    started.is_some()
                },
                START_WAIT,
            );
            started
        }
        (false, None) => None,
    }
}

fn wait_until(mut done: impl FnMut() -> bool, limit: std::time::Duration) {
    let deadline = std::time::Instant::now() + limit;
    while !done() && std::time::Instant::now() < deadline {
        // Startup only: the window has not shown anything yet.
        let (lock, wake) = (std::sync::Mutex::new(()), std::sync::Condvar::new());
        let guard = lock.lock().unwrap_or_else(|error| error.into_inner());
        let _ = wake.wait_timeout(guard, std::time::Duration::from_millis(150));
    }
}

#[cfg(not(target_os = "android"))]
/// Starts `notia --daemon` for `data_dir`, detached from the window: it
/// keeps running when the window closes.
fn spawn(data_dir: &Path, resource_dir: Option<&Path>) -> std::io::Result<()> {
    let executable = std::env::current_exe()?;
    let mut command = std::process::Command::new(executable);
    command.arg("--daemon").arg("--data-dir").arg(data_dir);
    if let Some(resource_dir) = resource_dir {
        command.arg("--resource-dir").arg(resource_dir);
    }
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // Its own session: closing the window's terminal or group leaves it.
        // SAFETY: `setsid` only changes the new process's own session.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    command.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_reads_whether_to_keep_running() {
        let folder = std::env::temp_dir().join(format!("notia-daemon-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&folder).expect("folder");
        assert!(!keep_running(&folder));
        std::fs::write(folder.join("device-preferences.json"), r#"{"background":{"keepRunning":true}}"#).expect("preferences");
        assert!(keep_running(&folder));
        assert!(!separate_process(&folder));
        std::fs::write(folder.join("device-preferences.json"), r#"{"background":{"separateProcess":true}}"#).expect("preferences");
        assert!(separate_process(&folder));
        assert!(alive(&folder).is_none(), "no daemon without its file");
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn a_daemon_answers_its_window_with_the_token_only() {
        use crate::host::{AppPaths, HostPorts};
        let folder = std::env::temp_dir().join(format!("notia-daemon-serve-{}", uuid::Uuid::new_v4()));
        let app = crate::create_app(AppPaths::new(Some(folder.clone()), None), HostPorts::default());
        let hub = app.state::<super::super::SharedEventHub>().inner().0.clone();
        let server = Arc::new(ApiServer::new(app, hub, None, ServerKind::Local, None, None).with_local_token("secreto".into()));
        let stop = server.stop.clone();
        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("address").port();
        std::thread::spawn(move || super::super::api::run_plain(listener, server));
        let good = DaemonInfo { port, token: "secreto".into(), pid: 0 };
        let bad = DaemonInfo { token: "otro".into(), ..good.clone() };
        assert_eq!(request(&good, "GET", "/api/health"), Some(200));
        assert_eq!(request(&good, "GET", "/api/capabilities"), Some(200));
        assert_eq!(request(&bad, "GET", "/api/capabilities"), Some(401));
        assert_eq!(request(&good, "POST", "/api/daemon/stop"), Some(200));
        stop.stop();
        let _ = std::fs::remove_dir_all(folder);
    }
}
