//! Tabs that move between the windows of a computer (Windows and Linux), as
//! in a browser: a tab dragged out of its window opens in a new one, and a
//! tab dropped on another window's tab bar joins it. This model decides
//! every move; `desktop_windows` only runs what it decides with Tauri.
//!
//! A tab is identified by what the interface needs to open it again: the
//! path of a document of the library, or the name of a workspace view. The
//! document itself is never carried: the window that gives the tab away
//! saves it first and the one that takes it reads it from the backend.

// Android has a single window: this compiles there only so the commands
// answer an error, and most of it goes unused.
#![cfg_attr(any(target_os = "android", target_os = "ios"), allow(dead_code))]

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

/// The window Notia opens with; it stays open (in the tray) without tabs.
pub const MAIN_WINDOW_LABEL: &str = "main";
/// Labels of the windows tabs open in; the capability matches them.
const SECONDARY_WINDOW_PREFIX: &str = "notia-window-";

/// The workspace views a tab can hold, as the interface names them.
const WORKSPACE_TABS: &[&str] = &[
    "graph",
    "chat",
    "taskManager",
    "coldPass",
    "meeting",
    "finance",
    "agenda",
    "routine",
    "aiActions",
    "aiTasks",
    "workflows",
    "recipes",
    "health",
    "gym",
    "home",
];
/// Paths of workspace views in the interface; a document never has one.
const WORKSPACE_PATH_PREFIX: &str = "__workspace_";
const MAX_DOCUMENT_PATH_LEN: usize = 4096;
const MAX_LIBRARY_ID_LEN: usize = 256;
/// More tabs than any window shows; bounds what one move carries.
const MAX_TABS_PER_MOVE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TabKind {
    Document,
    Workspace,
}

/// A tab as it travels between windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowTab {
    pub kind: TabKind,
    /// Path of the document in the library, or name of the workspace view.
    pub id: String,
}

impl WindowTab {
    pub fn validate(&self) -> Result<(), String> {
        match self.kind {
            TabKind::Workspace if WORKSPACE_TABS.contains(&self.id.as_str()) => Ok(()),
            TabKind::Workspace => Err("Esa vista no existe en Notia.".to_string()),
            TabKind::Document => {
                let id = self.id.as_str();
                if id.trim().is_empty() || id.len() > MAX_DOCUMENT_PATH_LEN || id.contains('\0') || id.starts_with(WORKSPACE_PATH_PREFIX) {
                    Err("La pestaña no tiene un documento válido.".to_string())
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// Validates the tabs of one move: some, not too many, each valid, no repeats.
pub fn validate_tabs(tabs: &[WindowTab]) -> Result<(), String> {
    if tabs.is_empty() {
        return Err("No hay pestañas para mover.".to_string());
    }
    if tabs.len() > MAX_TABS_PER_MOVE {
        return Err("Son demasiadas pestañas para mover de una vez.".to_string());
    }
    let mut seen = HashSet::new();
    for tab in tabs {
        tab.validate()?;
        if !seen.insert((tab.kind, tab.id.as_str())) {
            return Err("La misma pestaña aparece dos veces.".to_string());
        }
    }
    Ok(())
}

pub fn validate_library_id(library_id: Option<&str>) -> Result<(), String> {
    match library_id {
        Some(id) if id.trim().is_empty() || id.len() > MAX_LIBRARY_ID_LEN || id.contains('\0') => {
            Err("La biblioteca de la ventana no es válida.".to_string())
        }
        _ => Ok(()),
    }
}

/// Whether a window showing `tab_count` tabs can give one to a new window.
pub fn check_detach(tab_count: usize) -> Result<(), String> {
    if tab_count < 2 {
        return Err("Es la única pestaña de esta ventana.".to_string());
    }
    Ok(())
}

pub fn is_main_window(label: &str) -> bool {
    label == MAIN_WINDOW_LABEL
}

/// What a new window opens with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSeed {
    pub library_id: Option<String>,
    pub tabs: Vec<WindowTab>,
}

/// A tab being dragged out of its window.
#[derive(Debug, Clone)]
struct TabDrag {
    token: u64,
    source: String,
    tab: WindowTab,
    source_tab_count: usize,
}

/// What a drop on a window's tab bar does.
#[derive(Debug, PartialEq, Eq)]
pub enum DropOutcome {
    /// Dropped on the window it came from: nothing moves.
    SameWindow,
    /// The tab leaves `source` and joins the window it was dropped on.
    Move { source: String, tab: WindowTab },
}

/// What the end of a drag does once no window took the tab.
#[derive(Debug, PartialEq, Eq)]
pub enum DragEnd {
    /// A window took it, or a newer drag replaced it.
    Settled,
    /// Released inside its own window, or it was the window's only tab.
    Stay,
    /// Released outside its window: the tab opens in a new one.
    Detach { source: String, tab: WindowTab, library_id: Option<String> },
}

#[derive(Debug, Default)]
pub struct WindowTabs {
    /// Library each window shows, as the window reported it.
    libraries: HashMap<String, Option<String>>,
    /// What each new window opens with, until it asks.
    seeds: HashMap<String, WindowSeed>,
    drag: Option<TabDrag>,
    next_token: u64,
    next_window: u64,
}

impl WindowTabs {
    pub fn set_library(&mut self, label: &str, library_id: Option<String>) -> Result<(), String> {
        validate_library_id(library_id.as_deref())?;
        self.libraries.insert(label.to_string(), library_id);
        Ok(())
    }

    pub fn library(&self, label: &str) -> Option<String> {
        self.libraries.get(label).cloned().flatten()
    }

    /// Starts dragging `tab` of `source`, which shows `source_tab_count`
    /// tabs. A drag left unfinished (its window lost the drop) is replaced.
    pub fn start_drag(&mut self, source: &str, tab: WindowTab, source_tab_count: usize) -> Result<u64, String> {
        tab.validate()?;
        self.next_token += 1;
        let token = self.next_token;
        self.drag = Some(TabDrag { token, source: source.to_string(), tab, source_tab_count });
        Ok(token)
    }

    /// The window the current drag comes from, if any.
    pub fn drag_source(&self) -> Option<&str> {
        self.drag.as_ref().map(|drag| drag.source.as_str())
    }

    /// `target` takes the tab being dragged, dropped on its tab bar. A tab
    /// only joins a window that shows the same library. The drop ends the
    /// drag even when refused: the tab stays where it was, it does not also
    /// open in a new window.
    pub fn claim_drop(&mut self, target: &str) -> Result<DropOutcome, String> {
        let drag = self.drag.take().ok_or_else(|| "El arrastre de la pestaña ya terminó.".to_string())?;
        if drag.source == target {
            return Ok(DropOutcome::SameWindow);
        }
        if !self.libraries.contains_key(target) {
            return Err("Esa ventana todavía se está abriendo. Probá de nuevo en un momento.".to_string());
        }
        if self.library(target) != self.library(&drag.source) {
            return Err("Esa ventana tiene abierta otra biblioteca. Abrí la misma biblioteca en las dos ventanas para pasar pestañas entre ellas.".to_string());
        }
        Ok(DropOutcome::Move { source: drag.source, tab: drag.tab })
    }

    /// Ends the drag `token` of its window. `outside` says whether it was
    /// released outside that window (on the desktop or another app).
    pub fn end_drag(&mut self, token: u64, outside: bool) -> DragEnd {
        let Some(drag) = self.drag.as_ref().filter(|drag| drag.token == token) else {
            return DragEnd::Settled;
        };
        let leaves = outside && drag.source_tab_count > 1;
        let drag = self.drag.take().expect("checked above");
        if !leaves {
            return DragEnd::Stay;
        }
        let library_id = self.library(&drag.source);
        DragEnd::Detach { source: drag.source, tab: drag.tab, library_id }
    }

    /// Whether the tabs of `source` can join the main window.
    pub fn check_merge(&self, source: &str) -> Result<(), String> {
        if is_main_window(source) {
            return Err("Esta ya es la ventana principal.".to_string());
        }
        if self.library(MAIN_WINDOW_LABEL) != self.library(source) {
            return Err("La ventana principal tiene abierta otra biblioteca. Abrí la misma biblioteca en las dos ventanas para unirlas.".to_string());
        }
        Ok(())
    }

    /// Reserves a label for a new window that opens with `seed`.
    pub fn new_window(&mut self, seed: WindowSeed) -> String {
        self.next_window += 1;
        let label = format!("{SECONDARY_WINDOW_PREFIX}{}", self.next_window);
        self.libraries.insert(label.clone(), seed.library_id.clone());
        self.seeds.insert(label.clone(), seed);
        label
    }

    /// What `label` opens with, until it says it opened it: a window may
    /// ask twice while it starts (React runs effects twice in development).
    pub fn seed(&self, label: &str) -> Option<WindowSeed> {
        self.seeds.get(label).cloned()
    }

    /// `label` opened its tabs: a reload of the window starts empty.
    pub fn seed_opened(&mut self, label: &str) {
        self.seeds.remove(label);
    }

    /// Forgets a window that closed, and its unfinished drag.
    pub fn forget(&mut self, label: &str) {
        self.libraries.remove(label);
        self.seeds.remove(label);
        if self.drag_source() == Some(label) {
            self.drag = None;
        }
    }
}

/// The windows that still have to save before the app exits.
#[derive(Debug, Default)]
pub struct ExitRequest {
    pending: Option<HashSet<String>>,
}

impl ExitRequest {
    /// The tray asked to exit: every window whose interface is up saves
    /// first. True when there is none to wait for: the app exits now.
    pub fn begin(&mut self, windows: impl IntoIterator<Item = String>) -> bool {
        let pending: HashSet<String> = windows.into_iter().collect();
        let exit_now = pending.is_empty();
        self.pending = Some(pending);
        exit_now
    }

    /// `label` saved (or closed). True when the app can exit now: no window
    /// is left, or no exit was requested and the window asks for it alone.
    pub fn confirm(&mut self, label: &str) -> bool {
        match self.pending.as_mut() {
            None => true,
            Some(pending) => {
                pending.remove(label);
                pending.is_empty()
            }
        }
    }

    /// A window closed: it no longer holds the exit. True when it was the last one.
    pub fn window_closed(&mut self, label: &str) -> bool {
        let Some(pending) = self.pending.as_mut() else { return false };
        pending.remove(label) && pending.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn document(path: &str) -> WindowTab {
        WindowTab { kind: TabKind::Document, id: path.to_string() }
    }

    fn workspace(name: &str) -> WindowTab {
        WindowTab { kind: TabKind::Workspace, id: name.to_string() }
    }

    fn with_library(labels: &[&str], library: &str) -> WindowTabs {
        let mut tabs = WindowTabs::default();
        for label in labels {
            tabs.set_library(label, Some(library.to_string())).unwrap();
        }
        tabs
    }

    #[test]
    fn validates_tabs() {
        assert!(document("/home/ana/notas/a.md").validate().is_ok());
        assert!(document("C:\\Notas\\a.md").validate().is_ok());
        assert!(workspace("taskManager").validate().is_ok());
        assert!(workspace("terminal").validate().is_err());
        assert!(document("").validate().is_err());
        assert!(document("   ").validate().is_err());
        assert!(document("a\0b").validate().is_err());
        assert!(document("__workspace_chat__").validate().is_err());
        assert!(document(&"a".repeat(MAX_DOCUMENT_PATH_LEN + 1)).validate().is_err());
    }

    #[test]
    fn validates_moves() {
        assert!(validate_tabs(&[]).is_err());
        assert!(validate_tabs(&[document("a.md"), workspace("chat")]).is_ok());
        assert!(validate_tabs(&[document("a.md"), document("a.md")]).is_err());
        let many: Vec<_> = (0..=MAX_TABS_PER_MOVE).map(|index| document(&format!("{index}.md"))).collect();
        assert!(validate_tabs(&many).is_err());
    }

    #[test]
    fn validates_library_ids() {
        assert!(validate_library_id(None).is_ok());
        assert!(validate_library_id(Some("lib-1")).is_ok());
        assert!(validate_library_id(Some("")).is_err());
        assert!(validate_library_id(Some(&"x".repeat(MAX_LIBRARY_ID_LEN + 1))).is_err());
        assert!(WindowTabs::default().set_library("main", Some(String::new())).is_err());
    }

    #[test]
    fn a_drop_on_another_window_moves_the_tab() {
        let mut tabs = with_library(&["main", "notia-window-1"], "lib");
        tabs.start_drag("main", document("a.md"), 3).unwrap();
        assert_eq!(tabs.drag_source(), Some("main"));
        assert_eq!(
            tabs.claim_drop("notia-window-1").unwrap(),
            DropOutcome::Move { source: "main".to_string(), tab: document("a.md") }
        );
        assert_eq!(tabs.drag_source(), None);
    }

    #[test]
    fn a_drop_on_its_own_window_moves_nothing() {
        let mut tabs = with_library(&["main"], "lib");
        let token = tabs.start_drag("main", document("a.md"), 3).unwrap();
        assert_eq!(tabs.claim_drop("main").unwrap(), DropOutcome::SameWindow);
        assert_eq!(tabs.end_drag(token, true), DragEnd::Settled);
    }

    #[test]
    fn a_drop_needs_the_same_library_and_a_known_window() {
        let mut tabs = with_library(&["main"], "lib");
        tabs.set_library("notia-window-1", Some("other".to_string())).unwrap();
        let token = tabs.start_drag("main", document("a.md"), 2).unwrap();
        assert!(tabs.claim_drop("notia-window-1").unwrap_err().contains("otra biblioteca"));
        // The refused drop ended the drag: the tab does not detach as well.
        assert_eq!(tabs.end_drag(token, true), DragEnd::Settled);
        tabs.start_drag("main", document("a.md"), 2).unwrap();
        assert!(tabs.claim_drop("notia-window-9").unwrap_err().contains("abriendo"));
        assert_eq!(tabs.drag_source(), None);
    }

    #[test]
    fn a_drop_without_drag_fails() {
        let mut tabs = with_library(&["main"], "lib");
        assert!(tabs.claim_drop("main").is_err());
    }

    #[test]
    fn released_outside_its_window_the_tab_detaches() {
        let mut tabs = with_library(&["main"], "lib");
        let token = tabs.start_drag("main", workspace("chat"), 2).unwrap();
        assert_eq!(
            tabs.end_drag(token, true),
            DragEnd::Detach { source: "main".to_string(), tab: workspace("chat"), library_id: Some("lib".to_string()) }
        );
    }

    #[test]
    fn released_inside_or_as_the_only_tab_it_stays() {
        let mut tabs = with_library(&["main"], "lib");
        let token = tabs.start_drag("main", document("a.md"), 2).unwrap();
        assert_eq!(tabs.end_drag(token, false), DragEnd::Stay);
        let token = tabs.start_drag("main", document("a.md"), 1).unwrap();
        assert_eq!(tabs.end_drag(token, true), DragEnd::Stay);
    }

    #[test]
    fn an_old_drag_does_not_end_a_newer_one() {
        let mut tabs = with_library(&["main"], "lib");
        let old = tabs.start_drag("main", document("a.md"), 2).unwrap();
        let new = tabs.start_drag("main", document("b.md"), 2).unwrap();
        assert_eq!(tabs.end_drag(old, true), DragEnd::Settled);
        assert!(matches!(tabs.end_drag(new, true), DragEnd::Detach { .. }));
    }

    #[test]
    fn detach_needs_another_tab_left() {
        assert!(check_detach(1).is_err());
        assert!(check_detach(2).is_ok());
    }

    #[test]
    fn merge_needs_a_secondary_window_with_the_main_library() {
        let mut tabs = with_library(&["main", "notia-window-1"], "lib");
        assert!(tabs.check_merge("notia-window-1").is_ok());
        assert!(tabs.check_merge("main").is_err());
        tabs.set_library("notia-window-1", Some("other".to_string())).unwrap();
        assert!(tabs.check_merge("notia-window-1").is_err());
    }

    #[test]
    fn a_new_window_keeps_its_seed_until_it_opened_it() {
        let mut tabs = WindowTabs::default();
        let seed = WindowSeed { library_id: Some("lib".to_string()), tabs: vec![document("a.md")] };
        let first = tabs.new_window(seed.clone());
        let second = tabs.new_window(seed.clone());
        assert_ne!(first, second);
        assert!(first.starts_with(SECONDARY_WINDOW_PREFIX));
        assert_eq!(tabs.library(&first), Some("lib".to_string()));
        assert_eq!(tabs.seed(&first), Some(seed.clone()));
        // Asked again while the window starts, it is still there.
        assert_eq!(tabs.seed(&first), Some(seed));
        tabs.seed_opened(&first);
        assert_eq!(tabs.seed(&first), None);
    }

    #[test]
    fn a_closed_window_is_forgotten_with_its_drag() {
        let mut tabs = with_library(&["main", "notia-window-1"], "lib");
        tabs.start_drag("notia-window-1", document("a.md"), 2).unwrap();
        tabs.forget("notia-window-1");
        assert_eq!(tabs.drag_source(), None);
        assert_eq!(tabs.library("notia-window-1"), None);
    }

    #[test]
    fn exit_waits_for_every_window() {
        let mut exit = ExitRequest::default();
        // Without a request from the tray, a window exits alone (one window).
        assert!(exit.confirm("main"));
        assert!(exit.begin(Vec::<String>::new()));
        assert!(!exit.begin(["main".to_string(), "notia-window-1".to_string(), "notia-window-2".to_string()]));
        assert!(!exit.confirm("main"));
        assert!(!exit.window_closed("notia-window-3"));
        assert!(!exit.window_closed("notia-window-1"));
        assert!(exit.confirm("notia-window-2"));
    }
}
