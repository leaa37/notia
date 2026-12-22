import { WORKSPACE_TAB_PATHS } from '../../../features/documents/documentsSlice'
import type { OpenWorkspaceSpecialTabs } from '../../../features/documents/documentsTypes'
import type { WindowTab } from '../../../services/window/windowTabsRuntime'

// How the title bar names the tabs that travel between windows.

type WorkspaceKey = keyof OpenWorkspaceSpecialTabs

export function isWorkspaceKey(value: string): value is WorkspaceKey {
  return Object.hasOwn(WORKSPACE_TAB_PATHS, value)
}

const WORKSPACE_KEY_BY_PATH = new Map(
  (Object.entries(WORKSPACE_TAB_PATHS) as Array<[WorkspaceKey, string]>).map(([key, path]) => [path, key]),
)

/** The tab of the title bar at `path`, as it travels between windows. */
export function windowTabFromPath(path: string): WindowTab {
  const workspace = WORKSPACE_KEY_BY_PATH.get(path)
  return workspace ? { kind: 'workspace', id: workspace } : { kind: 'document', id: path }
}

/** The title bar path of a tab that arrived from another window. */
export function tabPathFromWindowTab(tab: WindowTab): string {
  return tab.kind === 'workspace' && isWorkspaceKey(tab.id) ? WORKSPACE_TAB_PATHS[tab.id] : tab.id
}

/** Where the pointer was when a tab drag ended. */
export interface TabDragEndPoint {
  clientX: number
  clientY: number
  screenX: number
  screenY: number
}

/**
 * Whether the drag ended outside this window: the pointer left it (the
 * last dragleave was not followed by a dragenter), or its coordinates are
 * outside. A system that does not know the pointer reports 0,0.
 */
export function endedOutsideWindow(inside: boolean, point: TabDragEndPoint, width: number, height: number): boolean {
  if (!inside) return true
  if (point.clientX === 0 && point.clientY === 0) return false
  return point.clientX < 0 || point.clientY < 0 || point.clientX > width || point.clientY > height
}
