export interface UiState {
  activeView: 'documents' | 'graph' | 'chat' | 'task-manager' | 'coldpass' | 'meeting' | 'finance' | 'agenda' | 'routine' | 'ai-actions' | 'ai-tasks' | 'workflows' | 'recipes' | 'health' | 'gym' | 'home'
  isSidebarOpen: boolean
  isRightChatPanelOpen: boolean
  isRightPanelChatMounted: boolean
  isSearchMenuOpen: boolean
  activeHeaderAction: string
  isSettingsOpen: boolean
  settingsActiveSection: 'General' | 'Panel desplegable' | 'InkMath' | 'IA' | 'Voz' | 'Telegram' | 'Finanzas' | 'Backups' | null
  isLibraryManagerOpen: boolean
  activeModal: string | null
  /** Whether this window's tabs can move to other windows (Windows and Linux), and which window it is. */
  windowTabsMode: 'unavailable' | 'main' | 'secondary'
  /** A tab of another window is being dragged: this tab bar takes it. */
  isForeignTabDragActive: boolean
}
