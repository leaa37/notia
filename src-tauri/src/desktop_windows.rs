//! Windows of a computer that tabs move between (Windows and Linux). The
//! decisions are in `window_tabs`; this runs them with Tauri: it opens and
//! closes windows, asks the window that gives tabs away to save and release
//! them, and tells the others. Android has a single window: there these
//! commands refuse.
//!
//! Events reach every window and carry the label of the one they are for
//! (`label`); the others ignore them.

// Android has a single window: this compiles there only so the commands
// answer an error, and most of it goes unused.
#![cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::window_tabs::{
    is_main_window, validate_tabs, DragEnd, DropOutcome, ExitRequest, WindowSeed, WindowTab, WindowTabs, MAIN_WINDOW_LABEL,
};

/// The window that has to release tabs saves them and answers.
const EVENT_RELEASE: &str = "notia:window-tabs-release";
/// The main window opens the tabs of a window joining it.
const EVENT_ADOPT: &str = "notia:window-tabs-adopt";
/// A tab is (or stops being) dragged: the other windows accept the drop.
const EVENT_DRAG: &str = "notia:window-tab-drag";
/// The system asked to close a window: it saves, then closes.
const EVENT_CLOSE: &str = "notia:window-close-request";

/// Time the window giving a tab away has to save it.
const RELEASE_TIMEOUT: Duration = Duration::from_secs(20);
/// After a drag ends, time for the window it was dropped on to claim it:
/// the drop and the end of the drag reach the backend from two windows.
const DROP_GRACE: Duration = Duration::from_millis(350);
/// A new window opened from a button appears this far from its source.
const CASCADE_OFFSET: f64 = 32.0;
const DEFAULT_WIDTH: f64 = 1100.0;
const DEFAULT_HEIGHT: f64 = 720.0;

#[derive(Default)]
pub struct WindowsState {
    tabs: Mutex<WindowTabs>,
    releases: Mutex<HashMap<u64, mpsc::Sender<ReleaseAnswer>>>,
    next_release: AtomicU64,
    exit: Mutex<ExitRequest>,
    /// Secondary windows the system asked to close, while they save.
    closing: Mutex<HashSet<String>>,
    /// Windows whose interface is up (asked `window_tabs_state`): the ones
    /// that can save when the app exits. One still starting has nothing to save.
    ready: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

fn state<R: Runtime>(app: &AppHandle<R>) -> tauri::State<'_, WindowsState> {
    app.state::<WindowsState>()
}

fn desktop_only() -> Result<(), String> {
    if cfg!(any(target_os = "android", target_os = "ios")) {
        Err("Las ventanas separadas solo existen en Windows y Linux.".to_string())
    } else {
        Ok(())
    }
}

/// How the window giving tabs away answered.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReleaseAnswer {
    ok: bool,
    /// Tabs it still shows.
    remaining: usize,
    #[serde(default)]
    error: Option<String>,
}

/// Asks `source` to save and close `tabs`, and waits. A secondary window
/// left without tabs closes.
async fn release<R: Runtime>(app: &AppHandle<R>, source: &str, tabs: &[WindowTab]) -> Result<(), String> {
    let windows = state(app);
    let request_id = windows.next_release.fetch_add(1, Ordering::Relaxed) + 1;
    let (sender, receiver) = mpsc::channel();
    lock(&windows.releases).insert(request_id, sender);
    let emitted = app.emit(EVENT_RELEASE, serde_json::json!({ "label": source, "requestId": request_id, "tabs": tabs }));
    let answer = match emitted {
        Ok(()) => tauri::async_runtime::spawn_blocking(move || receiver.recv_timeout(RELEASE_TIMEOUT))
            .await
            .map_err(|_| ())
            .and_then(|answer| answer.map_err(|_| ())),
        Err(_) => Err(()),
    };
    lock(&state(app).releases).remove(&request_id);
    let answer = answer.map_err(|()| "La ventana de la pestaña no respondió a tiempo. Probá de nuevo.".to_string())?;
    if !answer.ok {
        return Err(answer
            .error
            .unwrap_or_else(|| "No se pudieron guardar los cambios de la pestaña; sigue en su ventana.".to_string()));
    }
    if answer.remaining == 0 && !is_main_window(source) {
        close_window(app, source);
    }
    Ok(())
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn close_window<R: Runtime>(app: &AppHandle<R>, label: &str) {
    if let Some(window) = app.get_webview_window(label) {
        if let Err(error) = window.destroy() {
            log::warn!("[notia:windows] could not close a window: {error}");
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn close_window<R: Runtime>(_app: &AppHandle<R>, _label: &str) {}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn focus_window<R: Runtime>(app: &AppHandle<R>, label: &str) {
    let Some(window) = app.get_webview_window(label) else { return };
    let _ = window.show();
    let _ = window.unminimize();
    let _ = window.set_focus();
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn focus_window<R: Runtime>(_app: &AppHandle<R>, _label: &str) {}

fn broadcast_drag<R: Runtime>(app: &AppHandle<R>, source: Option<&str>) {
    let _ = app.emit(EVENT_DRAG, serde_json::json!({ "active": source.is_some(), "source": source }));
}

/// Where a new window appears: at the pointer when it was dragged there
/// (screen pixels), or next to its source. Wayland places windows itself.
#[derive(Debug, Clone, Copy)]
struct Placement {
    x: f64,
    y: f64,
}

fn pointer_placement(screen_x: Option<f64>, screen_y: Option<f64>) -> Option<Placement> {
    let (x, y) = (screen_x?, screen_y?);
    // A system that does not know the pointer reports 0,0.
    if !x.is_finite() || !y.is_finite() || (x == 0.0 && y == 0.0) {
        return None;
    }
    // The tab stays under the pointer, near the window's corner.
    Some(Placement { x: (x - 120.0).max(0.0), y: (y - 16.0).max(0.0) })
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn open_window<R: Runtime>(app: &AppHandle<R>, source: &str, seed: WindowSeed, placement: Option<Placement>) -> Result<(), String> {
    use tauri::{WebviewUrl, WebviewWindowBuilder};

    let source_window = app.get_webview_window(source);
    let scale = source_window.as_ref().and_then(|window| window.scale_factor().ok()).unwrap_or(1.0);
    let (width, height) = source_window
        .as_ref()
        .and_then(|window| window.inner_size().ok())
        .map(|size| {
            let size = size.to_logical::<f64>(scale);
            (size.width, size.height)
        })
        .unwrap_or((DEFAULT_WIDTH, DEFAULT_HEIGHT));
    let placement = placement.or_else(|| {
        let position = source_window.as_ref()?.outer_position().ok()?.to_logical::<f64>(scale);
        Some(Placement { x: position.x + CASCADE_OFFSET, y: position.y + CASCADE_OFFSET })
    });

    let label = lock(&state(app).tabs).new_window(seed);
    let mut builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("Notia")
        .inner_size(width, height)
        .decorations(false)
        .resizable(true)
        // As the main window: the interface handles drags (tabs among them).
        .disable_drag_drop_handler();
    if let Some(placement) = placement {
        builder = builder.position(placement.x, placement.y);
    }
    if let Err(error) = builder.build() {
        lock(&state(app).tabs).forget(&label);
        log::error!("[notia:windows] could not open a window: {error}");
        return Err("No se pudo abrir la ventana nueva.".to_string());
    }
    Ok(())
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn open_window<R: Runtime>(_app: &AppHandle<R>, _source: &str, _seed: WindowSeed, _placement: Option<Placement>) -> Result<(), String> {
    desktop_only()
}

/// What a window learns when it starts: who it is and what it opens with.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowTabsView {
    label: String,
    is_main: bool,
    /// Present only in a window opened with tabs.
    seed: Option<WindowSeed>,
}

#[tauri::command]
pub fn window_tabs_state(app: AppHandle, window: tauri::Window) -> Result<WindowTabsView, String> {
    desktop_only()?;
    let label = window.label().to_string();
    lock(&state(&app).ready).insert(label.clone());
    let seed = lock(&state(&app).tabs).seed(&label);
    Ok(WindowTabsView { is_main: is_main_window(&label), label, seed })
}

/// This window opened the tabs it started with.
#[tauri::command]
pub fn window_tabs_seed_opened(app: AppHandle, window: tauri::Window) -> Result<(), String> {
    desktop_only()?;
    lock(&state(&app).tabs).seed_opened(window.label());
    Ok(())
}

/// The window shows another library (or none).
#[tauri::command]
pub fn window_tabs_library(app: AppHandle, window: tauri::Window, library_id: Option<String>) -> Result<(), String> {
    desktop_only()?;
    lock(&state(&app).tabs).set_library(window.label(), library_id)
}

/// A tab of this window, which shows `tab_count`, starts being dragged.
#[tauri::command]
pub fn window_tab_drag_start(app: AppHandle, window: tauri::Window, tab: WindowTab, tab_count: usize) -> Result<u64, String> {
    desktop_only()?;
    let token = lock(&state(&app).tabs).start_drag(window.label(), tab, tab_count)?;
    broadcast_drag(&app, Some(window.label()));
    Ok(token)
}

/// The dragged tab was dropped on this window's tab bar: once its window
/// saved and released it, this one opens it (none when it came from here).
#[tauri::command]
pub async fn window_tab_drop(app: AppHandle, window: tauri::Window) -> Result<Vec<WindowTab>, String> {
    desktop_only()?;
    let target = window.label().to_string();
    let outcome = lock(&state(&app).tabs).claim_drop(&target);
    broadcast_drag(&app, None);
    match outcome? {
        DropOutcome::SameWindow => Ok(Vec::new()),
        DropOutcome::Move { source, tab } => {
            let tabs = vec![tab];
            release(&app, &source, &tabs).await?;
            focus_window(&app, &target);
            Ok(tabs)
        }
    }
}

/// The drag `token` of this window ended. When no window took the tab and
/// it was released outside its window, the tab opens in a new window at
/// the pointer (`screen_x`, `screen_y`, when the system knows them).
#[tauri::command]
pub async fn window_tab_drag_end(
    app: AppHandle,
    token: u64,
    outside: bool,
    screen_x: Option<f64>,
    screen_y: Option<f64>,
) -> Result<(), String> {
    desktop_only()?;
    let _ = tauri::async_runtime::spawn_blocking(|| std::thread::sleep(DROP_GRACE)).await;
    let end = lock(&state(&app).tabs).end_drag(token, outside);
    if lock(&state(&app).tabs).drag_source().is_none() {
        broadcast_drag(&app, None);
    }
    let DragEnd::Detach { source, tab, library_id } = end else { return Ok(()) };
    let tabs = vec![tab];
    release(&app, &source, &tabs).await?;
    open_window(&app, &source, WindowSeed { library_id, tabs }, pointer_placement(screen_x, screen_y))
}

/// «Abrir en una ventana nueva»: the same as dragging `tab` out of this
/// window, which shows `tab_count` tabs, without a pointer.
#[tauri::command]
pub async fn window_tab_detach(app: AppHandle, window: tauri::Window, tab: WindowTab, tab_count: usize) -> Result<(), String> {
    desktop_only()?;
    tab.validate()?;
    crate::window_tabs::check_detach(tab_count)?;
    let source = window.label().to_string();
    let library_id = lock(&state(&app).tabs).library(&source);
    let tabs = vec![tab];
    release(&app, &source, &tabs).await?;
    open_window(&app, &source, WindowSeed { library_id, tabs }, None)
}

/// «Unir a la ventana principal»: every tab of this secondary window moves
/// to the main window, and this one closes.
#[tauri::command]
pub async fn window_tabs_merge(app: AppHandle, window: tauri::Window, tabs: Vec<WindowTab>) -> Result<(), String> {
    desktop_only()?;
    let source = window.label().to_string();
    validate_tabs(&tabs)?;
    lock(&state(&app).tabs).check_merge(&source)?;
    release(&app, &source, &tabs).await?;
    app.emit(EVENT_ADOPT, serde_json::json!({ "label": MAIN_WINDOW_LABEL, "tabs": tabs }))
        .map_err(|_| "No se pudieron pasar las pestañas a la ventana principal.".to_string())?;
    focus_window(&app, MAIN_WINDOW_LABEL);
    Ok(())
}

/// The answer of a window asked to release tabs (`EVENT_RELEASE`).
#[tauri::command]
pub fn window_tabs_released(app: AppHandle, request_id: u64, ok: bool, remaining: usize, error: Option<String>) {
    if let Some(sender) = lock(&state(&app).releases).remove(&request_id) {
        let _ = sender.send(ReleaseAnswer { ok, remaining, error });
    }
}

/// This window's last tab was closed: a secondary window closes with it.
#[tauri::command]
pub fn window_tabs_emptied(app: AppHandle, window: tauri::Window) {
    if !is_main_window(window.label()) {
        close_window(&app, window.label());
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Closes this window once the interface saved: the main window goes to
/// the tray (`desktop_tray`); a secondary one closes for good.
pub fn close_after_save<R: Runtime>(window: &tauri::Window<R>) {
    let result = if is_main_window(window.label()) { window.close() } else { window.destroy() };
    if let Err(error) = result {
        log::warn!("[notia:windows] could not close a window: {error}");
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// The tray asked to exit: every window whose interface is up saves before
/// the app exits. True when there is none to wait for: exit now.
pub fn begin_exit<R: Runtime>(app: &AppHandle<R>) -> bool {
    let open = app.webview_windows();
    let ready: Vec<String> = lock(&state(app).ready).iter().filter(|label| open.contains_key(*label)).cloned().collect();
    lock(&state(app).exit).begin(ready)
}

/// A window saved for the exit; the last one exits the app.
pub fn confirm_exit<R: Runtime>(app: &AppHandle<R>, label: &str) {
    let exit = lock(&state(app).exit).confirm(label);
    if exit {
        app.exit(0);
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
/// Events of the secondary windows: closing asks the window to save first
/// (a second request closes it as is), and a closed window is forgotten.
pub fn on_window_event<R: Runtime>(window: &tauri::Window<R>, event: &tauri::WindowEvent) {
    let label = window.label();
    if is_main_window(label) {
        return;
    }
    let app = window.app_handle();
    let windows = state(app);
    match event {
        tauri::WindowEvent::CloseRequested { api, .. } => {
            if lock(&windows.closing).insert(label.to_string()) {
                api.prevent_close();
                let _ = app.emit(EVENT_CLOSE, serde_json::json!({ "label": label }));
            }
        }
        tauri::WindowEvent::Destroyed => {
            lock(&windows.closing).remove(label);
            lock(&windows.ready).remove(label);
            let had_drag = {
                let mut tabs = lock(&windows.tabs);
                let had_drag = tabs.drag_source() == Some(label);
                tabs.forget(label);
                had_drag
            };
            if had_drag {
                broadcast_drag(app, None);
            }
            if lock(&windows.exit).window_closed(label) {
                app.exit(0);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_window_opens_under_the_pointer_when_it_is_known() {
        assert!(pointer_placement(None, Some(10.0)).is_none());
        assert!(pointer_placement(Some(0.0), Some(0.0)).is_none());
        assert!(pointer_placement(Some(f64::NAN), Some(10.0)).is_none());
        let placement = pointer_placement(Some(500.0), Some(300.0)).unwrap();
        assert_eq!((placement.x, placement.y), (380.0, 284.0));
        let placement = pointer_placement(Some(40.0), Some(5.0)).unwrap();
        assert_eq!((placement.x, placement.y), (0.0, 0.0));
    }
}
