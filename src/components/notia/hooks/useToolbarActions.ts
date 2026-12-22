import { useCallback } from 'react'
import { useAppDispatch } from '../../../store/hooks'
import { store } from '../../../store/index'
import { setSearchMenuOpen, setSidebarOpen } from '../../../features/ui/uiSlice'
import { setActiveTabPath, activateSpecialTab, setContextMenu, setRenamingPath, setPendingCreation, GRAPH_WORKSPACE_TAB_PATH, CHAT_WORKSPACE_TAB_PATH, TASK_MANAGER_WORKSPACE_TAB_PATH, COLDPASS_WORKSPACE_TAB_PATH, MEETING_WORKSPACE_TAB_PATH, FINANCE_WORKSPACE_TAB_PATH, AGENDA_WORKSPACE_TAB_PATH, ROUTINE_WORKSPACE_TAB_PATH, AI_ACTIONS_WORKSPACE_TAB_PATH, AI_TASKS_WORKSPACE_TAB_PATH, WORKFLOWS_WORKSPACE_TAB_PATH, RECIPES_WORKSPACE_TAB_PATH, HEALTH_WORKSPACE_TAB_PATH, GYM_WORKSPACE_TAB_PATH, HOME_WORKSPACE_TAB_PATH } from '../../../features/documents/documentsSlice'

interface UseToolbarActionsParams {
  activeLibrary: { path: string } | null
  handleCollapseAllFolders: () => void
  handleExpandAllFolders: () => void
}

export function useToolbarActions({
  activeLibrary,
  handleCollapseAllFolders,
  handleExpandAllFolders,
}: UseToolbarActionsParams) {
  const dispatch = useAppDispatch()

  /** `search` shows the explorer and focuses its search field. */
  const handleHeaderActionClick = useCallback((id: string) => {
    if (id === 'search') {
      dispatch(setSidebarOpen(true))
      dispatch(setSearchMenuOpen(true))
    }
  }, [dispatch])

  const handleRailActionClick = useCallback((actionId: string) => {
    const specialTabs = store.getState().documents.specialTabs
    if (actionId === 'graph-view') {
      if (!specialTabs.graph) { dispatch(activateSpecialTab('graph')) }
      dispatch(setActiveTabPath(GRAPH_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'chat') {
      if (!specialTabs.chat) { dispatch(activateSpecialTab('chat')) }
      dispatch(setActiveTabPath(CHAT_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'task-manager') {
      if (!specialTabs.taskManager) { dispatch(activateSpecialTab('taskManager')) }
      dispatch(setActiveTabPath(TASK_MANAGER_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'coldpass') {
      if (!specialTabs.coldPass) { dispatch(activateSpecialTab('coldPass')) }
      dispatch(setActiveTabPath(COLDPASS_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'meeting') {
      if (!specialTabs.meeting) { dispatch(activateSpecialTab('meeting')) }
      dispatch(setActiveTabPath(MEETING_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'finance') {
      if (!specialTabs.finance) { dispatch(activateSpecialTab('finance')) }
      dispatch(setActiveTabPath(FINANCE_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'agenda') {
      if (!specialTabs.agenda) { dispatch(activateSpecialTab('agenda')) }
      dispatch(setActiveTabPath(AGENDA_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'routine') {
      if (!specialTabs.routine) { dispatch(activateSpecialTab('routine')) }
      dispatch(setActiveTabPath(ROUTINE_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'ai-tasks') {
      if (!specialTabs.aiTasks) { dispatch(activateSpecialTab('aiTasks')) }
      dispatch(setActiveTabPath(AI_TASKS_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'workflows') {
      if (!specialTabs.workflows) { dispatch(activateSpecialTab('workflows')) }
      dispatch(setActiveTabPath(WORKFLOWS_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'ai-actions') {
      if (!specialTabs.aiActions) { dispatch(activateSpecialTab('aiActions')) }
      dispatch(setActiveTabPath(AI_ACTIONS_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'recipes') {
      if (!specialTabs.recipes) { dispatch(activateSpecialTab('recipes')) }
      dispatch(setActiveTabPath(RECIPES_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'health') {
      if (!specialTabs.health) { dispatch(activateSpecialTab('health')) }
      dispatch(setActiveTabPath(HEALTH_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'gym') {
      if (!specialTabs.gym) { dispatch(activateSpecialTab('gym')) }
      dispatch(setActiveTabPath(GYM_WORKSPACE_TAB_PATH))
      return
    }
    if (actionId === 'home') {
      if (!specialTabs.home) { dispatch(activateSpecialTab('home')) }
      dispatch(setActiveTabPath(HOME_WORKSPACE_TAB_PATH))
    }
  }, [dispatch])

  const handleExplorerToolClick = useCallback((toolId: string) => {
    if (!activeLibrary) { return }
    dispatch(setContextMenu(null))
    dispatch(setRenamingPath(null))
    // The pending row lives in the explorer, so it has to be visible.
    dispatch(setSidebarOpen(true))
    if (toolId === 'new-note') {
      dispatch(setPendingCreation({
        id: `pending-note-${Date.now()}`,
        kind: 'note',
        initialName: 'Nueva nota',
        parentPath: activeLibrary.path,
      }))
      return
    }
    if (toolId === 'new-mermaid') {
      dispatch(setPendingCreation({
        id: `pending-mermaid-${Date.now()}`,
        kind: 'mermaid',
        initialName: 'Nuevo diagrama',
        parentPath: activeLibrary.path,
      }))
      return
    }
    if (toolId === 'new-folder') {
      dispatch(setPendingCreation({
        id: `pending-folder-${Date.now()}`,
        kind: 'folder',
        initialName: 'Nueva carpeta',
        parentPath: activeLibrary.path,
      }))
      return
    }
    if (toolId === 'collapse-folders') {
      handleCollapseAllFolders()
      return
    }
    if (toolId === 'expand-folders') {
      handleExpandAllFolders()
    }
  }, [activeLibrary, dispatch, handleCollapseAllFolders, handleExpandAllFolders])

  return {
    handleHeaderActionClick,
    handleRailActionClick,
    handleExplorerToolClick,
  }
}
