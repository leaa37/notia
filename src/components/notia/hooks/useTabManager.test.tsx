// @vitest-environment happy-dom
import { createElement, type ReactNode } from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, renderHook } from '@testing-library/react'
import { Provider } from 'react-redux'

const documents = vi.hoisted(() => ({ writeLibraryDocument: vi.fn() }))
vi.mock('../../../services/libraries/libraryDocumentRuntime', () => documents)

const { store } = await import('../../../store/index')
const { activateSpecialTab, addOpenTab, deactivateSpecialTab, GYM_WORKSPACE_TAB_PATH, HEALTH_WORKSPACE_TAB_PATH, resetTabs, setActiveTabPath, updateTabSource } = await import('../../../features/documents/documentsSlice')
const { registerPendingEditorChanges } = await import('../../../services/markdown/pendingEditorChanges')
const { useTabManager } = await import('./useTabManager')

function openNote(path: string, source: string, revision?: string) {
  store.dispatch(addOpenTab({
    document: { path, name: path, extension: 'md', viewKind: 'markdown', source },
    saveStatus: 'idle',
    latestSavedSource: source,
    ...(revision ? { latestSavedRevision: revision } : {}),
  }))
}

function sourceOf(path: string): string | undefined {
  const tab = store.getState().documents.openTabs.find((item) => item.document.path === path)
  return tab && 'source' in tab.document ? tab.document.source : undefined
}

function renderTabManager(overrides: Partial<Parameters<typeof useTabManager>[0]> = {}) {
  const wrapper = ({ children }: { children: ReactNode }) => createElement(Provider, { store, children })
  return renderHook(() => useTabManager({
    clearPendingTextSaveByPath: () => {},
    bumpLibraryIndexRevision: () => {},
    resetColdPassSession: () => {},
    activeLibraryId: 'lib',
    onMergedSource: () => {},
    confirmDiscard: async () => false,
    ...overrides,
  }), { wrapper })
}

describe('useTabManager and the editor’s pending text', () => {
  const cleanups: Array<() => void> = []

  afterEach(() => {
    cleanups.splice(0).forEach((cleanup) => cleanup())
    store.dispatch(resetTabs())
    documents.writeLibraryDocument.mockReset()
  })

  it('saves the text the editor still held, even when it was the only change', async () => {
    openNote('A.md', 'Hola')
    // The editor holds « mundo» until typing pauses.
    cleanups.push(registerPendingEditorChanges(() => store.dispatch(updateTabSource({ path: 'A.md', source: 'Hola mundo' }))))
    documents.writeLibraryDocument.mockResolvedValue({ ok: true, revision: 'r2' })
    const { result } = renderTabManager()

    let saved = false
    await act(async () => {
      saved = await result.current.persistDirtyTextDocuments()
    })

    expect(saved).toBe(true)
    expect(documents.writeLibraryDocument).toHaveBeenCalledExactlyOnceWith('lib', 'A.md', 'Hola mundo', {})
  })

  it('writes the text to the note it belongs to, not to the tab that is active now', () => {
    openNote('A.md', 'Hola')
    openNote('B.md', 'Otra')
    store.dispatch(setActiveTabPath('B.md'))
    const { result } = renderTabManager()

    act(() => {
      // The editor of A closes after B became the active tab.
      result.current.handleTextDocumentChange('Hola mundo', 'A.md')
      // Editors without a path still write the active tab.
      result.current.handleTextDocumentChange('Otra cosa')
    })

    expect(sourceOf('A.md')).toBe('Hola mundo')
    expect(sourceOf('B.md')).toBe('Otra cosa')
  })
})

describe('useTabManager and the module tabs', () => {
  afterEach(() => {
    store.dispatch(resetTabs())
    documents.writeLibraryDocument.mockReset()
  })

  it('closes Gimnasio without Salud open', async () => {
    store.dispatch(activateSpecialTab('gym'))
    const { result } = renderTabManager()

    await act(async () => {
      await result.current.closeTabByPath(GYM_WORKSPACE_TAB_PATH)
    })

    expect(store.getState().documents.specialTabs.gym).toBe(false)
  })

  it('does not bring Gimnasio back when another tab closes', async () => {
    store.dispatch(activateSpecialTab('health'))
    store.dispatch(activateSpecialTab('gym'))
    const { result } = renderTabManager()

    await act(async () => {
      await result.current.closeTabByPath(GYM_WORKSPACE_TAB_PATH)
    })
    await act(async () => {
      await result.current.closeTabByPath(HEALTH_WORKSPACE_TAB_PATH)
    })

    expect(store.getState().documents.specialTabs.gym).toBe(false)
    expect(store.getState().documents.specialTabs.health).toBe(false)
  })

  it('sends the text it started from and shows what the backend merged', async () => {
    openNote('A.md', 'Uno\nDos\n', 'r1')
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Uno editado\nDos\n' }))
    // The agent changed «Dos» meanwhile: the backend merged both.
    documents.writeLibraryDocument.mockResolvedValue({ ok: true, revision: 'r3', content: 'Uno editado\nDos del agente\n', mergeConflicts: 0 })
    const onMergedSource = vi.fn()
    const { result } = renderTabManager({ onMergedSource })

    await act(async () => {
      await result.current.persistTextDocumentSource('A.md', 'Uno editado\nDos\n')
    })

    expect(documents.writeLibraryDocument).toHaveBeenCalledWith('lib', 'A.md', 'Uno editado\nDos\n', { expectedRevision: 'r1', baseContent: 'Uno\nDos\n' })
    expect(onMergedSource).toHaveBeenCalledWith('A.md', 'Uno editado\nDos del agente\n', 'r3')
    expect(store.getState().documents.dialogState).toBeNull()
  })

  it('saves a note one at a time and starts from a save that ended while the person typed', async () => {
    openNote('A.md', 'Hola\n', 'r1')
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Hola mundo\n' }))
    let answer: (value: unknown) => void = () => {}
    documents.writeLibraryDocument.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve }))
    documents.writeLibraryDocument.mockResolvedValueOnce({ ok: true, revision: 'r3' })
    const onMergedSource = vi.fn()
    const { result } = renderTabManager({ onMergedSource })

    let first: Promise<boolean> = Promise.resolve(true)
    let second: Promise<boolean> = Promise.resolve(true)
    act(() => { first = result.current.persistTextDocumentSource('A.md', 'Hola mundo\n') })
    // The save is slow (the copy syncs over a slow network) and the person keeps typing.
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Hola mundo cruel\n' }))
    act(() => { second = result.current.persistTextDocumentSource('A.md', 'Hola mundo cruel\n') })
    expect(documents.writeLibraryDocument).toHaveBeenCalledTimes(1)

    await act(async () => {
      answer({ ok: true, revision: 'r2' })
      await first
      await second
    })

    // The second save starts from the first one's text and revision: nothing to merge.
    expect(documents.writeLibraryDocument).toHaveBeenLastCalledWith('lib', 'A.md', 'Hola mundo cruel\n', { expectedRevision: 'r2', baseContent: 'Hola mundo\n' })
    expect(onMergedSource).not.toHaveBeenCalled()
    expect(store.getState().documents.dialogState).toBeNull()
    expect(store.getState().documents.openTabs[0]).toMatchObject({ latestSavedSource: 'Hola mundo cruel\n', latestSavedRevision: 'r3', saveStatus: 'idle' })
  })

  it('after a merge while the person typed, merges next only what the file got', async () => {
    openNote('A.md', 'Uno\nDos\n', 'r1')
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Uno editado\nDos\n' }))
    const onMergedSource = vi.fn()
    const { result } = renderTabManager({ onMergedSource })
    documents.writeLibraryDocument.mockImplementationOnce(async () => {
      store.dispatch(updateTabSource({ path: 'A.md', source: 'Uno editado y más\nDos\n' }))
      return { ok: true, revision: 'r3', content: 'Uno editado\nDos del agente\n', mergeConflicts: 0, sentRevision: 'r-sent' }
    })

    await act(async () => { await result.current.persistTextDocumentSource('A.md', 'Uno editado\nDos\n') })

    expect(onMergedSource).not.toHaveBeenCalled()
    expect(sourceOf('A.md')).toBe('Uno editado y más\nDos\n')
    expect(store.getState().documents.openTabs[0]).toMatchObject({ latestSavedSource: 'Uno editado\nDos\n', latestSavedRevision: 'r-sent', saveStatus: 'saving' })
  })

  it('never traps a tab whose note cannot be saved', async () => {
    openNote('A.md', 'Hola', 'r1')
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Hola mundo' }))
    documents.writeLibraryDocument.mockResolvedValue({ ok: false, error: 'Disco lleno.' })
    const confirmDiscard = vi.fn(async () => false)
    const { result, rerender } = renderTabManager({ confirmDiscard })

    await act(async () => { await result.current.closeTabByPath('A.md') })
    expect(confirmDiscard).toHaveBeenCalledWith('A.md', expect.stringContaining('No se pudieron guardar'))
    expect(sourceOf('A.md')).toBe('Hola mundo')

    confirmDiscard.mockResolvedValue(true)
    rerender()
    await act(async () => { await result.current.closeTabByPath('A.md') })
    expect(sourceOf('A.md')).toBeUndefined()
  })
})

describe('useTabManager giving tabs to another window', () => {
  // A window made for the tabs it received does not show Inicio.
  beforeEach(() => { store.dispatch(deactivateSpecialTab('home')) })
  afterEach(() => {
    store.dispatch(resetTabs())
    documents.writeLibraryDocument.mockReset()
  })

  it('saves the notes, closes the tabs and says how many are left', async () => {
    openNote('A.md', 'Hola')
    openNote('B.md', 'Otra')
    store.dispatch(updateTabSource({ path: 'A.md', source: 'Hola mundo' }))
    store.dispatch(activateSpecialTab('chat'))
    documents.writeLibraryDocument.mockResolvedValue({ ok: true, revision: 'r2' })
    const { result } = renderTabManager()

    let answer: Awaited<ReturnType<typeof result.current.releaseTabsForMove>> | undefined
    await act(async () => {
      answer = await result.current.releaseTabsForMove(['A.md', '__workspace_chat__'])
    })

    expect(answer).toEqual({ ok: true, remaining: 1 })
    expect(documents.writeLibraryDocument).toHaveBeenCalledExactlyOnceWith('lib', 'A.md', 'Hola mundo', {})
    expect(store.getState().documents.openTabs.map((tab) => tab.document.path)).toEqual(['B.md'])
    expect(store.getState().documents.specialTabs.chat).toBe(false)
  })

  it('keeps every tab when a note cannot be saved, without asking', async () => {
    openNote('A.md', 'Hola')
    openNote('B.md', 'Otra')
    store.dispatch(updateTabSource({ path: 'B.md', source: 'Otra cosa' }))
    documents.writeLibraryDocument.mockResolvedValue({ ok: false, error: 'Sin espacio' })
    const confirmDiscard = vi.fn(async () => true)
    const { result } = renderTabManager({ confirmDiscard })

    let answer: Awaited<ReturnType<typeof result.current.releaseTabsForMove>> | undefined
    await act(async () => {
      answer = await result.current.releaseTabsForMove(['A.md', 'B.md'])
    })

    expect(answer?.ok).toBe(false)
    expect(answer?.remaining).toBe(2)
    expect(confirmDiscard).not.toHaveBeenCalled()
    expect(store.getState().documents.openTabs.map((tab) => tab.document.path)).toEqual(['A.md', 'B.md'])
  })
})
