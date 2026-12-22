import { useCallback, useEffect, useRef, useState } from 'react'
import { useAppDispatch, useAppSelector } from '../../../store/hooks'
import { store } from '../../../store/index'
import { activateSpecialTab, deactivateSpecialTab, HOME_WORKSPACE_TAB_PATH, setDialogState } from '../../../features/documents/documentsSlice'
import { selectTitleBarTabs } from '../../../features/documents/documentsSelectors'
import { setForeignTabDragActive, setWindowTabsMode } from '../../../features/ui/uiSlice'
import { setSelectedLibraryId } from '../../../features/library/librarySlice'
import {
  answerTabsRelease,
  detachTab,
  dropDraggedTab,
  endTabDrag,
  fetchWindowTabsState,
  mergeIntoMainWindow,
  reportSeedOpened,
  reportTabsEmptied,
  reportWindowLibrary,
  startTabDrag,
  subscribeWindowTabs,
  windowTabsErrorMessage,
  type WindowSeed,
  type WindowTab,
  type WindowTabsReleaseAnswer,
} from '../../../services/window/windowTabsRuntime'
import {
  endedOutsideWindow,
  isWorkspaceKey,
  tabPathFromWindowTab,
  windowTabFromPath,
  type TabDragEndPoint,
} from './windowTabsModel'

/** Pointer tracking of a tab of this window being dragged. */
interface OwnDrag {
  token: Promise<number | null>
  /** Whether the pointer is over this window. */
  inside: boolean
  /** A dragenter of this step: the dragleave after it is a move between elements. */
  enteredThisStep: boolean
  stopTracking: () => void
}

function countTitleBarTabs(): number {
  return selectTitleBarTabs(store.getState()).length
}

interface UseWindowTabsParams {
  /** A native window of Windows or Linux (not Android, not a browser). */
  enabled: boolean
  activeLibraryId: string | null
  openFile: (filePath: string) => Promise<void>
  releaseTabsForMove: (tabPaths: string[]) => Promise<WindowTabsReleaseAnswer>
  closeWindow: () => void
}

/**
 * Tabs that move between the windows of a computer. The host
 * (`desktop_windows`) decides; this reports the drags of this window,
 * opens the tabs it receives and gives away the ones the host asks for.
 */
export function useWindowTabs({ enabled, activeLibraryId, openFile, releaseTabsForMove, closeWindow }: UseWindowTabsParams) {
  const dispatch = useAppDispatch()
  const libraryStatus = useAppSelector((state) => state.library.status)
  const [label, setLabel] = useState<string | null>(null)
  const [isSecondary, setIsSecondary] = useState(false)
  const [seedRevision, setSeedRevision] = useState(0)
  const pendingSeedRef = useRef<WindowSeed | null>(null)
  const ownDragRef = useRef<OwnDrag | null>(null)
  const hadTabsRef = useRef(false)

  // Callbacks change with the library and the tabs; the subscriptions keep the latest.
  const openFileRef = useRef(openFile)
  const releaseRef = useRef(releaseTabsForMove)
  const closeWindowRef = useRef(closeWindow)
  useEffect(() => {
    openFileRef.current = openFile
    releaseRef.current = releaseTabsForMove
    closeWindowRef.current = closeWindow
  }, [closeWindow, openFile, releaseTabsForMove])

  const showError = useCallback((error: unknown) => {
    dispatch(setDialogState({ type: 'info', title: 'No se pudo mover la pestaña', message: windowTabsErrorMessage(error) }))
  }, [dispatch])

  const openTabs = useCallback(async (tabs: WindowTab[]) => {
    for (const tab of tabs) {
      if (tab.kind === 'workspace') {
        if (isWorkspaceKey(tab.id)) dispatch(activateSpecialTab(tab.id))
      } else {
        await openFileRef.current(tab.id)
      }
    }
  }, [dispatch])

  useEffect(() => {
    if (!enabled) return
    let active = true
    void fetchWindowTabsState()
      .then((view) => {
        if (!active) return
        pendingSeedRef.current = view.seed
        setLabel(view.label)
        setIsSecondary(!view.isMain)
        setSeedRevision((revision) => revision + 1)
        dispatch(setWindowTabsMode(view.isMain ? 'main' : 'secondary'))
      })
      .catch(() => undefined)
    return () => { active = false }
  }, [dispatch, enabled])

  // The host knows the library of each window.
  useEffect(() => {
    if (!label) return
    void reportWindowLibrary(activeLibraryId).catch(() => undefined)
  }, [activeLibraryId, label])

  // A new window first opens the library its tabs belong to, then the tabs,
  // once the library finished opening: until then, opening it clears the
  // active tab.
  useEffect(() => {
    const seed = pendingSeedRef.current
    if (!label || !seed) return
    if (seed.libraryId && seed.libraryId !== activeLibraryId) {
      const exists = store.getState().library.libraries.some((library) => library.id === seed.libraryId)
      if (exists) {
        dispatch(setSelectedLibraryId(seed.libraryId))
        return
      }
    }
    const libraryOpened = libraryStatus === 'ready' || libraryStatus === 'error' || (libraryStatus === 'idle' && !activeLibraryId)
    if (!libraryOpened) return
    pendingSeedRef.current = null
    void openTabs(seed.tabs)
      .then(() => {
        // Opening the library leaves Inicio open; a window made for other
        // tabs shows only those, and closes with the last one.
        const wantsHome = seed.tabs.some((tab) => tabPathFromWindowTab(tab) === HOME_WORKSPACE_TAB_PATH)
        if (!wantsHome && store.getState().documents.activeTabPath !== HOME_WORKSPACE_TAB_PATH) dispatch(deactivateSpecialTab('home'))
      })
      .finally(() => reportSeedOpened())
      .catch(() => undefined)
  }, [activeLibraryId, dispatch, label, libraryStatus, openTabs, seedRevision])

  useEffect(() => {
    if (!label) return
    let unlisten: (() => void) | null = null
    let active = true
    void subscribeWindowTabs(label, {
      onRelease: ({ requestId, tabs }) => {
        void releaseRef.current(tabs.map(tabPathFromWindowTab))
          .catch((error: unknown) => ({ ok: false, remaining: countTitleBarTabs(), error: windowTabsErrorMessage(error) }))
          .then((answer) => answerTabsRelease(requestId, answer))
          .catch(() => undefined)
      },
      onAdopt: (tabs) => { void openTabs(tabs) },
      onForeignDrag: (dragging) => { dispatch(setForeignTabDragActive(dragging)) },
      onCloseRequest: () => { closeWindowRef.current() },
    }).then((cleanup) => {
      if (active) unlisten = cleanup
      else cleanup()
    }).catch(() => undefined)
    return () => {
      active = false
      unlisten?.()
      dispatch(setForeignTabDragActive(false))
    }
  }, [dispatch, label, openTabs])

  // A secondary window whose last tab closed closes too (the host decides).
  useEffect(() => {
    if (!label || !isSecondary) return
    return store.subscribe(() => {
      const count = countTitleBarTabs()
      if (count > 0) {
        hadTabsRef.current = true
      } else if (hadTabsRef.current) {
        hadTabsRef.current = false
        void reportTabsEmptied().catch(() => undefined)
      }
    })
  }, [isSecondary, label])

  useEffect(() => () => { ownDragRef.current?.stopTracking() }, [])

  const tabDragStart = useCallback((tabPath: string) => {
    if (!label) return
    ownDragRef.current?.stopTracking()
    const drag: OwnDrag = {
      token: startTabDrag(windowTabFromPath(tabPath), countTitleBarTabs()).catch(() => null),
      inside: true,
      enteredThisStep: false,
      stopTracking: () => undefined,
    }
    const handleEnter = () => {
      drag.inside = true
      drag.enteredThisStep = true
      window.setTimeout(() => { drag.enteredThisStep = false }, 0)
    }
    const handleOver = () => { drag.inside = true }
    const handleLeave = () => { if (!drag.enteredThisStep) drag.inside = false }
    document.addEventListener('dragenter', handleEnter, true)
    document.addEventListener('dragover', handleOver, true)
    document.addEventListener('dragleave', handleLeave, true)
    drag.stopTracking = () => {
      document.removeEventListener('dragenter', handleEnter, true)
      document.removeEventListener('dragover', handleOver, true)
      document.removeEventListener('dragleave', handleLeave, true)
    }
    ownDragRef.current = drag
  }, [label])

  const tabDragEnd = useCallback((point: TabDragEndPoint) => {
    const drag = ownDragRef.current
    if (!drag) return
    ownDragRef.current = null
    drag.stopTracking()
    const outside = endedOutsideWindow(drag.inside, point, window.innerWidth, window.innerHeight)
    const known = (value: number) => (Number.isFinite(value) && value !== 0 ? value : null)
    void drag.token.then((token) => {
      if (token === null) return
      return endTabDrag(token, outside, known(point.screenX), known(point.screenY))
    }).catch(showError)
  }, [showError])

  const tabDrop = useCallback(() => {
    void dropDraggedTab()
      .then((tabs) => openTabs(tabs))
      .catch(showError)
  }, [openTabs, showError])

  const detachActiveTab = useCallback(() => {
    const activeTabPath = store.getState().documents.activeTabPath
    if (!label || !activeTabPath) return
    void detachTab(windowTabFromPath(activeTabPath), countTitleBarTabs()).catch(showError)
  }, [label, showError])

  const mergeWithMainWindow = useCallback(() => {
    if (!label) return
    const tabs = selectTitleBarTabs(store.getState()).map((tab) => windowTabFromPath(tab.path))
    void mergeIntoMainWindow(tabs).catch(showError)
  }, [label, showError])

  return { tabDragStart, tabDragEnd, tabDrop, detachActiveTab, mergeWithMainWindow }
}
