import { invoke } from '@tauri-apps/api/core'
import { listen, type UnlistenFn } from '@tauri-apps/api/event'

/**
 * Contract with the window host (`src-tauri/src/desktop_windows.rs`) for
 * tabs that move between windows on Windows and Linux. The host decides
 * every move; the interface reports the drag and opens or releases the
 * tabs it is told to.
 */

export type WindowTabKind = 'document' | 'workspace'

/** A tab as it travels: a document path, or the name of a workspace view. */
export interface WindowTab {
  kind: WindowTabKind
  id: string
}

export interface WindowSeed {
  libraryId: string | null
  tabs: WindowTab[]
}

export interface WindowTabsView {
  label: string
  isMain: boolean
  /** Present only in a window opened with tabs. */
  seed: WindowSeed | null
}

export interface WindowTabsRelease {
  requestId: number
  tabs: WindowTab[]
}

export interface WindowTabsReleaseAnswer {
  ok: boolean
  /** Tabs this window still shows. */
  remaining: number
  error?: string
}

/** Type of the drag data; the host, not this data, says what is dragged. */
export const WINDOW_TAB_DRAG_TYPE = 'application/x-notia-tab'

const EVENT_RELEASE = 'notia:window-tabs-release'
const EVENT_ADOPT = 'notia:window-tabs-adopt'
const EVENT_DRAG = 'notia:window-tab-drag'
const EVENT_CLOSE = 'notia:window-close-request'

export function fetchWindowTabsState(): Promise<WindowTabsView> {
  return invoke<WindowTabsView>('window_tabs_state')
}

/** This window opened the tabs it started with. */
export function reportSeedOpened(): Promise<void> {
  return invoke('window_tabs_seed_opened')
}

export function reportWindowLibrary(libraryId: string | null): Promise<void> {
  return invoke('window_tabs_library', { libraryId })
}

export function startTabDrag(tab: WindowTab, tabCount: number): Promise<number> {
  return invoke<number>('window_tab_drag_start', { tab, tabCount })
}

/** The tabs this window opens (none when the tab came from here). */
export function dropDraggedTab(): Promise<WindowTab[]> {
  return invoke<WindowTab[]>('window_tab_drop')
}

export function endTabDrag(token: number, outside: boolean, screenX: number | null, screenY: number | null): Promise<void> {
  return invoke('window_tab_drag_end', { token, outside, screenX, screenY })
}

export function detachTab(tab: WindowTab, tabCount: number): Promise<void> {
  return invoke('window_tab_detach', { tab, tabCount })
}

export function mergeIntoMainWindow(tabs: WindowTab[]): Promise<void> {
  return invoke('window_tabs_merge', { tabs })
}

export function answerTabsRelease(requestId: number, answer: WindowTabsReleaseAnswer): Promise<void> {
  return invoke('window_tabs_released', { requestId, ok: answer.ok, remaining: answer.remaining, error: answer.error ?? null })
}

export function reportTabsEmptied(): Promise<void> {
  return invoke('window_tabs_emptied')
}

export interface WindowTabsHandlers {
  onRelease: (release: WindowTabsRelease) => void
  onAdopt: (tabs: WindowTab[]) => void
  /** A tab of another window is being dragged (true) or no longer is. */
  onForeignDrag: (active: boolean) => void
  onCloseRequest: () => void
}

/** Subscribes `label`'s window to the host events meant for it. */
export async function subscribeWindowTabs(label: string, handlers: WindowTabsHandlers): Promise<UnlistenFn> {
  const unlisteners = await Promise.all([
    listen<WindowTabsRelease & { label: string }>(EVENT_RELEASE, ({ payload }) => {
      if (payload.label === label) handlers.onRelease({ requestId: payload.requestId, tabs: payload.tabs })
    }),
    listen<{ label: string; tabs: WindowTab[] }>(EVENT_ADOPT, ({ payload }) => {
      if (payload.label === label) handlers.onAdopt(payload.tabs)
    }),
    listen<{ active: boolean; source: string | null }>(EVENT_DRAG, ({ payload }) => {
      handlers.onForeignDrag(payload.active && payload.source !== label)
    }),
    listen<{ label: string }>(EVENT_CLOSE, ({ payload }) => {
      if (payload.label === label) handlers.onCloseRequest()
    }),
  ])
  return () => { unlisteners.forEach((unlisten) => unlisten()) }
}

export function windowTabsErrorMessage(error: unknown): string {
  if (typeof error === 'string' && error.trim()) return error
  if (error instanceof Error && error.message) return error.message
  return 'No se pudo mover la pestaña.'
}
