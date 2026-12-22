import { describe, expect, it } from 'vitest'
import { endedOutsideWindow, tabPathFromWindowTab, windowTabFromPath } from './windowTabsModel'
import { CHAT_WORKSPACE_TAB_PATH, TASK_MANAGER_WORKSPACE_TAB_PATH } from '../../../features/documents/documentsSlice'

describe('tabs as they travel between windows', () => {
  it('names workspace views and keeps document paths as they are', () => {
    expect(windowTabFromPath(TASK_MANAGER_WORKSPACE_TAB_PATH)).toEqual({ kind: 'workspace', id: 'taskManager' })
    expect(windowTabFromPath('C:\\Notas\\a b.md')).toEqual({ kind: 'document', id: 'C:\\Notas\\a b.md' })
    expect(tabPathFromWindowTab({ kind: 'workspace', id: 'chat' })).toBe(CHAT_WORKSPACE_TAB_PATH)
    expect(tabPathFromWindowTab({ kind: 'document', id: '/home/ana/a.md' })).toBe('/home/ana/a.md')
  })

  it('round-trips every tab path', () => {
    for (const path of [CHAT_WORKSPACE_TAB_PATH, '/notas/x.md']) {
      expect(tabPathFromWindowTab(windowTabFromPath(path))).toBe(path)
    }
  })
})

describe('where a tab drag ended', () => {
  const point = (clientX: number, clientY: number) => ({ clientX, clientY, screenX: 0, screenY: 0 })

  it('is outside when the pointer left the window', () => {
    expect(endedOutsideWindow(false, point(10, 10), 800, 600)).toBe(true)
  })

  it('is outside when the coordinates are past the window', () => {
    expect(endedOutsideWindow(true, point(-5, 40), 800, 600)).toBe(true)
    expect(endedOutsideWindow(true, point(900, 40), 800, 600)).toBe(true)
    expect(endedOutsideWindow(true, point(40, 700), 800, 600)).toBe(true)
  })

  it('is inside otherwise, also when the system does not know the pointer', () => {
    expect(endedOutsideWindow(true, point(400, 300), 800, 600)).toBe(false)
    expect(endedOutsideWindow(true, point(0, 0), 800, 600)).toBe(false)
  })
})
