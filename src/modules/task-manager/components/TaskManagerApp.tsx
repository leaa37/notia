import { ThemeProvider, createTheme } from '@mui/material'
import { memo, useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from 'react'
import { useConfirmationEngine } from '../../../context/confirmation/useConfirmationEngine'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { LibraryContext } from '../../../services/contexts/libraryContexts'
import { notiaTimer } from '../../../services/runtime/notiaLogger'
import type { TaskItem, TaskManagerChatContext, TaskManagerVaultRef } from '../types/taskManagerTypes'
import type { ManagementRequest } from '../types/managementTypes'
import { canImportTasks, type TaskBoardIntent } from '../services/taskManagerService'
import {
  loadBoardViewPreferences,
  loadCollapsedTableBoards,
  saveBoardViewPreferences,
  saveCollapsedTableBoards,
  type TaskBoardViewMode,
} from '../services/taskManagerStorage'
import {
  archiveFilterOptions,
  filterArchiveRows,
  filterTasks,
  hasTaskFilters,
  NO_TASK_FILTERS,
  taskFilterOptions,
  type TaskFilters,
} from '../utils/taskFilters'
import { useTaskManager } from '../hooks/useTaskManager'
import { DEFAULT_MANAGEMENT_REQUEST, useManagementView } from '../hooks/useManagementView'
import { TaskManagerHeader } from './shell/TaskManagerHeader'
import { CANCELLED_TAB_ID, FINISHED_TAB_ID, POMODORO_TAB_ID, TABLE_TAB_ID, TaskManagerTabs } from './shell/TaskManagerTabs'
import { TaskFilterRow, type FilterField } from './shell/TaskFilterRow'
import { TaskToasts } from './shell/TaskToasts'
import { TaskKanbanView } from './board/TaskKanbanView'
import { TaskTableView } from './table/TaskTableView'
import { TaskManagementView } from './management/TaskManagementView'
import { TaskArchiveView } from './archive/TaskArchiveView'
import { PomodoroPanel } from './pomodoro/PomodoroPanel'
import { BoardEditDialog } from './dialogs/BoardEditDialog'
import { BoardPeopleDrawer } from './people/BoardPeopleDrawer'
import { NewTaskDialog } from './dialogs/NewTaskDialog'
import { TaskCommentDialog } from './dialogs/TaskCommentDialog'
import { TaskImportDialog } from './dialogs/TaskImportDialog'
import { TaskSourceDialog, type TaskSourceDialogState } from './dialogs/TaskSourceDialog'
import { TaskWorkflowDialog } from './workflow/TaskWorkflowDialog'
import { WorkflowsDialog } from './workflow/WorkflowsDialog'
import { TaskManagerPhone } from './phone/TaskManagerPhone'
import { useNarrowContainer } from '../../../hooks/useNarrowContainer'
import '../styles/taskManagerTokens.css'
import '../styles/taskManager.css'
import '../styles/taskShell.css'

export type { TaskManagerChatContext } from '../types/taskManagerTypes'

// The ticket dialogs still use MUI fields.
const theme = createTheme({
  palette: {
    mode: 'dark',
    primary: { main: '#4fd1c5' },
    secondary: { main: '#6c8eff' },
    background: { default: '#0f1420', paper: '#1b2438' },
    text: { primary: '#edf0f5', secondary: '#8892a6' },
    divider: '#29334a',
  },
  shape: { borderRadius: 8 },
  typography: { fontFamily: 'Public Sans, Segoe UI, sans-serif' },
})

interface TaskManagerAppProps {
  embedded?: boolean
  vault?: TaskManagerVaultRef | null
  publishedBoardNames?: readonly string[]
  canManageBoards?: boolean
  onOpenTaskFile?: (taskPath: string) => void
  /** Opens a ticket in this page's own editor (a published Task Manager). */
  onOpenTask?: (task: TaskItem) => void
  onActivePanelChange?: (panelId: string) => void
  onActiveChatContextChange?: (context: TaskManagerChatContext | null) => void
  onPublishedChatContextChange?: (context: TaskManagerChatContext | null) => void
  contexts?: LibraryContext[]
}

/** Below this view width the Task Manager shows the phone boards of the canvas. */
const PHONE_MAX_WIDTH = 600
const PRIORITY_FILTER = asOptions(['Atrasado', 'Urgente', 'Alta', 'Media', 'Baja'])

function asOptions(values: readonly string[]): FilterField['options'] {
  return values.map((value) => ({ value, label: value }))
}

/** «C:/Users/…/gaia» without the `//?/` prefix of extended Windows paths. */
function readablePath(path: string): string {
  return path.replace(/^(\\\\\?\\|\/\/\?\/)/, '').replace(/\\/g, '/')
}

function libraryLabel(path: string | null): { name: string; path: string } | null {
  if (!path) return null
  // A SAF tree is an opaque identifier: only its name is shown.
  if (path.startsWith('content://')) {
    const name = decodeURIComponent(path.split('%3A').pop() ?? '').split('/').pop() || 'Biblioteca'
    return { name, path: name }
  }
  const readable = readablePath(path).replace(/\/+$/, '')
  return { name: readable.split('/').pop() || readable, path: readable }
}

function isTyping(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false
  return target.isContentEditable || ['INPUT', 'TEXTAREA', 'SELECT'].includes(target.tagName)
}

function TaskManagerAppComponent({
  embedded = false,
  vault = null,
  publishedBoardNames,
  canManageBoards = true,
  onOpenTaskFile,
  onOpenTask,
  onActivePanelChange,
  onActiveChatContextChange,
  onPublishedChatContextChange,
  contexts = [],
}: TaskManagerAppProps) {
  const mountTimerRef = useRef(
    notiaTimer('task-manager', 'TaskManagerApp mount', {
      embedded: Boolean(embedded),
      vaultPath: vault?.path ?? null,
    }),
  )
  useEffect(() => {
    const mountTimer = mountTimerRef.current
    return () => {
      mountTimer.success()
    }
  }, [])

  const manager = useTaskManager(vault)
  const { confirm } = useConfirmationEngine()
  const [rootElement, setRootElement] = useState<HTMLDivElement | null>(null)
  const isPhone = useNarrowContainer(rootElement, PHONE_MAX_WIDTH)
  const { snapshot, settings } = manager
  const activeTab = settings.activeTab
  const searchRef = useRef<HTMLInputElement>(null)

  const deferredTasks = useDeferredValue(snapshot.tasks)
  const publishedBoardNameSet = useMemo(() => (
    publishedBoardNames
      ? new Set(publishedBoardNames.map((boardName) => boardName.trim().toLowerCase()))
      : null
  ), [publishedBoardNames])
  const visibleTasks = useMemo(() => (
    publishedBoardNameSet
      ? deferredTasks.filter((task) => publishedBoardNameSet.has(task.board.trim().toLowerCase()))
      : deferredTasks
  ), [deferredTasks, publishedBoardNameSet])
  const openTasks = useMemo(
    () => visibleTasks.filter((task) => task.state !== 'Finalizada' && task.state !== 'Cancelada'),
    [visibleTasks],
  )

  const boards = useMemo(
    () => settings.boards.filter((board) => !publishedBoardNameSet || publishedBoardNameSet.has(board.name.trim().toLowerCase())),
    [publishedBoardNameSet, settings.boards],
  )
  const lists = useMemo(
    () => snapshot.lists.filter((list) => !publishedBoardNameSet || publishedBoardNameSet.has(list.board.trim().toLowerCase())),
    [publishedBoardNameSet, snapshot.lists],
  )
  const activeBoard = boards.find((board) => board.name === activeTab) ?? null
  const isTableTab = activeTab === TABLE_TAB_ID
  // What the search and the filters work on: a board, or all of them in the Tabla.
  const scopeTasks = useMemo(
    () => (activeBoard ? visibleTasks.filter((task) => task.board === activeBoard.name) : visibleTasks),
    [activeBoard, visibleTasks],
  )

  useEffect(() => {
    onActivePanelChange?.(activeTab)
  }, [activeTab, onActivePanelChange])

  const activeBoardChatContext = useMemo(() => {
    if (!settings.activeVaultPath) return null
    return {
      scopeKey: `task-manager:panel:${activeTab}`,
      filePaths: snapshot.panelPaths[activeTab] ?? [],
    } satisfies TaskManagerChatContext
  }, [activeTab, snapshot.panelPaths, settings.activeVaultPath])

  useEffect(() => {
    onActiveChatContextChange?.(activeBoardChatContext)
  }, [activeBoardChatContext, onActiveChatContextChange])

  const publishedChatContext = useMemo(() => {
    if (!settings.activeVaultPath || !publishedBoardNameSet) return null
    return {
      scopeKey: `task-manager:panel:${activeTab}`,
      filePaths: Array.from(new Set(visibleTasks.map((task) => task.path)))
        .sort((left, right) => left.localeCompare(right, 'es')),
    } satisfies TaskManagerChatContext
  }, [activeTab, settings.activeVaultPath, publishedBoardNameSet, visibleTasks])

  useEffect(() => {
    onPublishedChatContextChange?.(publishedChatContext)
  }, [onPublishedChatContextChange, publishedChatContext])

  // --- View of the board: remembered per board on this device -------------
  const [viewMode, setViewMode] = useState<TaskBoardViewMode>('board')
  const [collapsedBoard, setCollapsedBoard] = useState<Record<string, boolean>>({})
  useEffect(() => {
    const preferences = loadBoardViewPreferences(activeTab)
    setViewMode(preferences.mode ?? 'board')
    setCollapsedBoard(preferences.collapsedBoard ?? {})
  }, [activeTab])
  const changeViewMode = useCallback((mode: TaskBoardViewMode) => {
    setViewMode(mode)
    saveBoardViewPreferences(activeTab, { mode })
  }, [activeTab])
  const toggleCollapsedBoard = useCallback((columnKey: string, collapsed: boolean) => {
    setCollapsedBoard((current) => {
      const next = { ...current, [columnKey]: collapsed }
      saveBoardViewPreferences(activeTab, { collapsedBoard: next })
      return next
    })
  }, [activeTab])
  const [collapsedTable, setCollapsedTable] = useState(loadCollapsedTableBoards)
  const toggleCollapsedTable = useCallback((boardName: string, collapsed: boolean) => {
    setCollapsedTable((current) => {
      const next = { ...current, [boardName]: collapsed }
      saveCollapsedTableBoards(next)
      return next
    })
  }, [])

  /** Opens a board, on a view when one is asked for. */
  const selectBoard = (name: string, mode?: TaskBoardViewMode) => {
    if (mode) saveBoardViewPreferences(name, { mode })
    if (mode && name === activeTab) setViewMode(mode)
    manager.setActiveTab(name)
  }

  // --- Search and filters: they only choose what shows --------------------
  const [filters, setFilters] = useState<TaskFilters>(NO_TASK_FILTERS)
  const isArchiveTab = activeTab === FINISHED_TAB_ID || activeTab === CANCELLED_TAB_ID
  useEffect(() => {
    setFilters((current) => ({ ...NO_TASK_FILTERS, query: current.query }))
  }, [activeTab])
  const archiveRows = activeTab === FINISHED_TAB_ID ? snapshot.archive.finished : snapshot.archive.cancelled
  const filtering = hasTaskFilters(filters)
  const filteredTasks = useMemo(() => filterTasks(scopeTasks, filters), [filters, scopeTasks])
  const visiblePaths = useMemo(
    () => (filtering ? new Set(filteredTasks.map((task) => task.filePath)) : null),
    [filteredTasks, filtering],
  )
  const filteredArchiveRows = useMemo(() => filterArchiveRows(archiveRows, filters), [archiveRows, filters])
  const filterFields = useMemo<FilterField[]>(() => {
    if (isArchiveTab) {
      const options = archiveFilterOptions(archiveRows)
      return [
        { key: 'board', label: 'Tablero', allLabel: 'Todos', options: asOptions(options.boards) },
        { key: 'priority', label: 'Prioridad', allLabel: 'Todas', options: PRIORITY_FILTER },
        { key: 'project', label: 'Proyecto', allLabel: 'Todos', options: asOptions(options.projects) },
        { key: 'person', label: 'Persona', allLabel: 'Todas', options: asOptions(options.people) },
      ]
    }
    const options = taskFilterOptions(scopeTasks)
    return [
      { key: 'state', label: 'Estado', allLabel: 'Todos', options: snapshot.columns.map((column) => ({ value: column.state, label: column.label })) },
      ...(activeBoard ? [] : [{ key: 'board' as const, label: 'Tablero', allLabel: 'Todos', options: asOptions(boards.map((board) => board.name)) }]),
      { key: 'priority', label: 'Prioridad', allLabel: 'Todas', options: PRIORITY_FILTER },
      { key: 'project', label: 'Proyecto', allLabel: 'Todos', options: asOptions(activeBoard?.projects.map((project) => project.name) ?? options.projects) },
      { key: 'person', label: 'Persona', allLabel: 'Todas', options: asOptions(activeBoard?.members.map((member) => member.name) ?? options.people) },
    ]
  }, [activeBoard, archiveRows, boards, isArchiveTab, scopeTasks, snapshot.columns])
  const searching = filters.query.trim().length > 0
  const resultCount = !searching
    ? null
    : isArchiveTab
      ? filteredArchiveRows.length
      : filteredTasks.filter((task) => !task.parentPath).length

  // The phone searches by words only: the desktop filters have no controls there.
  const phoneQuery = filters.query
  const phoneVisible = useMemo(() => {
    if (!isPhone || !phoneQuery.trim()) return null
    return new Set(filterTasks(scopeTasks, { ...NO_TASK_FILTERS, query: phoneQuery }).map((task) => task.filePath))
  }, [isPhone, phoneQuery, scopeTasks])
  // The phone has its own Archivo and Pomodoro sections: it shows a board or the Tabla.
  const hasBoards = boards.length > 0
  const showsPhone = isPhone && hasBoards
  const { setActiveTab } = manager
  useEffect(() => {
    if (showsPhone && !activeBoard && !isTableTab) setActiveTab(TABLE_TAB_ID)
  }, [activeBoard, isTableTab, setActiveTab, showsPhone])

  // --- Management --------------------------------------------------------
  const [managementRequest, setManagementRequest] = useState<ManagementRequest>(DEFAULT_MANAGEMENT_REQUEST)
  const management = useManagementView(
    manager.context,
    activeBoard?.name ?? null,
    managementRequest,
    snapshot.generation,
    Boolean(activeBoard) && viewMode === 'management',
  )

  // --- Ticket dialogs ------------------------------------------------------
  const [sourceDialog, setSourceDialog] = useState<TaskSourceDialogState | null>(null)
  const [commentTask, setCommentTask] = useState<TaskItem | null>(null)
  const [notice, setNotice] = useState<string | null>(null)
  const [workflowTaskPath, setWorkflowTaskPath] = useState<string | null>(null)
  const workflowTask = workflowTaskPath ? snapshot.tasks.find((task) => task.filePath === workflowTaskPath) ?? null : null
  const [showsWorkflows, setShowsWorkflows] = useState(false)
  const [showsImport, setShowsImport] = useState(false)

  const openTask = useCallback((task: TaskItem) => {
    if (!settings.activeVaultPath) return
    if (onOpenTask) onOpenTask(task)
    else onOpenTaskFile?.(task.path)
  }, [onOpenTask, onOpenTaskFile, settings.activeVaultPath])

  const openTaskByPath = useCallback((taskPath: string) => {
    const task = snapshot.tasks.find((item) => item.filePath === taskPath)
    if (task) openTask(task)
  }, [openTask, snapshot.tasks])

  const editSource = useCallback(async (task: TaskItem) => {
    setSourceDialog({ task, originalSource: '', source: '', isLoading: true, isSaving: false, loadError: null })
    try {
      const source = await manager.loadTaskSource(task.filePath)
      setSourceDialog({ task, originalSource: source, source, isLoading: false, isSaving: false, loadError: null })
    } catch (error) {
      // Without the content there is nothing to edit: saving would wipe the task.
      setSourceDialog({
        task,
        originalSource: '',
        source: '',
        isLoading: false,
        isSaving: false,
        loadError: error instanceof Error && error.message ? error.message : 'No se pudo leer la tarea.',
      })
    }
  }, [manager])

  const saveSource = useCallback(async () => {
    if (!sourceDialog) return
    setSourceDialog((previous) => previous ? { ...previous, isSaving: true } : previous)
    try {
      await manager.saveTaskSource(sourceDialog.task.filePath, sourceDialog.source)
      setSourceDialog(null)
    } catch {
      setSourceDialog((previous) => previous ? { ...previous, isSaving: false } : previous)
    }
  }, [manager, sourceDialog])

  const submitComment = useCallback(async (task: TaskItem, comment: string) => {
    await manager.addTaskComment(task.filePath, comment)
    setCommentTask(null)
  }, [manager])

  // --- Board actions -------------------------------------------
  const removeBoard = useCallback(async (boardName: string) => {
    const accepted = await confirm({
      title: 'Eliminar tablero',
      message: `¿Eliminar el tablero «${boardName}»? Solo se puede eliminar un tablero sin tareas.`,
      confirmLabel: 'Eliminar',
      cancelLabel: 'Cancelar',
      tone: 'danger',
    })
    if (!accepted) return false
    await manager.removeBoard(boardName)
    return true
  }, [confirm, manager])
  const removeActiveBoard = useCallback(async () => {
    if (activeBoard) await removeBoard(activeBoard.name)
  }, [activeBoard, removeBoard])

  const intent = useCallback((value: TaskBoardIntent) => manager.executeIntent(value), [manager])
  const quietIntent = useCallback(async (value: TaskBoardIntent) => {
    try {
      await manager.executeIntent(value)
    } catch {
      // The error toast already shows it.
    }
  }, [manager])

  const canCreateTask = boards.length > 0 && !isArchiveTab && activeTab !== POMODORO_TAB_ID

  // «Eliminar definitivamente» of the phone's Archivo: there is no undo.
  const deleteArchived = useCallback(async (taskPath: string) => {
    const accepted = await confirm({
      title: 'Eliminar definitivamente',
      message: 'La tarea se borra de la biblioteca y no se puede recuperar.',
      confirmLabel: 'Eliminar',
      cancelLabel: 'Cancelar',
      tone: 'danger',
    })
    if (accepted) await quietIntent({ kind: 'delete-tasks', taskPaths: [taskPath] })
  }, [confirm, quietIntent])

  const pomodoroPanel = (
    <PomodoroPanel
      state={settings.pomodoro}
      presets={manager.pomodoroPresets}
      today={manager.pomodoroToday}
      boards={boards}
      columns={snapshot.columns}
      tasks={openTasks}
      onAction={manager.runPomodoro}
      onNotify={setNotice}
    />
  )

  // N: new task; /: search. Never while typing or with modifiers.
  useEffect(() => {
    const handleKey = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey || event.repeat || isTyping(event.target)) return
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return
      if (event.key === '/' && activeTab !== POMODORO_TAB_ID) {
        event.preventDefault()
        searchRef.current?.focus()
      } else if ((event.key === 'n' || event.key === 'N') && canCreateTask) {
        event.preventDefault()
        manager.openNewTask()
      }
    }
    window.addEventListener('keydown', handleKey)
    return () => window.removeEventListener('keydown', handleKey)
  }, [activeTab, canCreateTask, manager])

  const boardActions = {
    onIntent: intent,
    onOpenTask: openTask,
    onEditSource: (task: TaskItem) => void editSource(task),
    onComment: setCommentTask,
    onOpenWorkflow: (task: TaskItem) => setWorkflowTaskPath(task.filePath),
    onOpenPeoplePanel: manager.openPeoplePanel,
  }
  const viewData = {
    boards,
    columns: snapshot.columns,
    lists,
    tasks: visibleTasks,
    flashTaskId: manager.flashTaskId,
    onNewTask: manager.openNewTask,
  }
  const peopleBoard = boards.find((board) => board.name === manager.peoplePanel.board) ?? null
  const openWorkflows = canManageBoards ? () => setShowsWorkflows(true) : undefined
  const openImport = canManageBoards && canImportTasks() ? () => setShowsImport(true) : undefined

  return (
    <ThemeProvider theme={theme}>
      <div ref={setRootElement} className={`tareas-root tm-shell${embedded ? ' is-embedded' : ''}${isPhone ? ' is-phone' : ''}`}>
        {showsPhone ? (
          <TaskManagerPhone
            {...boardActions}
            {...viewData}
            board={activeBoard}
            visible={phoneVisible}
            query={filters.query}
            onQueryChange={(query) => setFilters((current) => ({ ...current, query }))}
            viewMode={viewMode}
            collapsed={collapsedTable}
            onToggleCollapsed={toggleCollapsedTable}
            archive={snapshot.archive}
            finishedCount={snapshot.finishedCount}
            pomodoroRunning={settings.pomodoro.runState === 'running'}
            pomodoro={pomodoroPanel}
            management={management}
            managementRequest={managementRequest}
            onManagementRequestChange={setManagementRequest}
            context={manager.context}
            generation={snapshot.generation}
            canManageBoards={canManageBoards}
            onSelectBoard={selectBoard}
            onSelectTable={() => manager.setActiveTab(TABLE_TAB_ID)}
            onEditBoard={manager.openBoardEditDialog}
            onNewBoard={manager.openBoardCreateDialog}
            onOpenWorkflows={openWorkflows}
            onImport={openImport}
            onUndo={() => void manager.undo()}
            onRestore={(taskPath) => void quietIntent({ kind: 'restore-tasks', taskPaths: [taskPath] })}
            onDeleteArchived={(taskPath) => void deleteArchived(taskPath)}
          />
        ) : null}
        {showsPhone ? null : (<>
        <TaskManagerHeader
          library={libraryLabel(settings.activeVaultPath)}
          board={activeBoard}
          canManageBoards={canManageBoards}
          canCreateTask={canCreateTask}
          onOpenPeople={manager.openPeoplePanel}
          onRefresh={() => void manager.reload()}
          onEditBoard={() => activeBoard && manager.openBoardEditDialog(activeBoard)}
          onNewBoard={manager.openBoardCreateDialog}
          onDeleteBoard={() => void removeActiveBoard()}
          onOpenWorkflows={openWorkflows}
          onImport={openImport}
          onNewTask={() => manager.openNewTask()}
        />

        {manager.publicationConflict ? (
          <div className="tm-conflict" role="alert">
            <p>
              <strong>Conflicto de colaboración.</strong>{' '}
              La operación {manager.publicationConflict.operationId.slice(0, 8)} necesita una revisión actualizada
              (esperada {manager.publicationConflict.expectedRevision ?? '—'}, actual {manager.publicationConflict.currentRevision ?? '—'}).
            </p>
            <div className="tm-conflict-actions">
              <NotiaButton onClick={() => void manager.reloadPublicationConflict()}>Recargar estado</NotiaButton>
              <NotiaButton onClick={manager.clearPublicationConflict}>Cerrar</NotiaButton>
            </div>
          </div>
        ) : null}

        <TaskManagerTabs
          boards={boards}
          activeTab={activeTab}
          finishedCount={snapshot.finishedCount}
          cancelledCount={snapshot.cancelledCount}
          canManageBoards={canManageBoards}
          onSelect={manager.setActiveTab}
          onNewBoard={manager.openBoardCreateDialog}
          onEditBoard={manager.openBoardEditDialog}
        />

        {activeTab !== POMODORO_TAB_ID ? (
          <TaskFilterRow
            filters={filters}
            onChange={setFilters}
            fields={filterFields}
            searchLabel={activeTab === FINISHED_TAB_ID ? 'Buscar en completadas' : activeTab === CANCELLED_TAB_ID ? 'Buscar en canceladas' : 'Buscar tareas, personas o proyectos'}
            resultCount={resultCount}
            searchRef={searchRef}
            viewMode={activeBoard ? viewMode : undefined}
            onViewModeChange={activeBoard ? changeViewMode : undefined}
          />
        ) : null}

        <div className="tm-content">
          {isTableTab && boards.length > 0 ? (
            <TaskTableView
              {...boardActions}
              {...viewData}
              visible={visiblePaths}
              collapsed={collapsedTable}
              onToggleCollapsed={toggleCollapsedTable}
              canManageBoards={canManageBoards}
              onOpenBoard={manager.setActiveTab}
              onNewBoard={manager.openBoardCreateDialog}
              onEditBoard={manager.openBoardEditDialog}
              onDeleteBoard={(board) => void removeBoard(board.name)}
            />
          ) : null}
          {activeBoard && viewMode === 'board' ? (
            <TaskKanbanView
              {...boardActions}
              {...viewData}
              board={activeBoard}
              visible={visiblePaths}
              showDescriptions
              collapsed={collapsedBoard}
              onToggleCollapsed={toggleCollapsedBoard}
            />
          ) : null}
          {activeBoard && viewMode === 'management' ? (
            <TaskManagementView
              view={management.view}
              loading={management.loading}
              error={management.error}
              request={managementRequest}
              onRequestChange={setManagementRequest}
              onSetPredecessors={async (taskPath, dependencyPaths) => {
                await manager.executeIntent({ kind: 'set-dependencies', taskPath, dependencyPaths })
              }}
              onOpenTask={openTaskByPath}
              canEdit
            />
          ) : null}
          {isArchiveTab ? (
            <TaskArchiveView
              key={activeTab}
              kind={activeTab === FINISHED_TAB_ID ? 'finished' : 'cancelled'}
              rows={filteredArchiveRows}
              total={archiveRows.length}
              onOpen={(row) => openTaskByPath(row.taskPath)}
              onRestore={(taskPaths) => quietIntent({ kind: 'restore-tasks', taskPaths })}
              onDelete={(taskPaths) => quietIntent({ kind: 'delete-tasks', taskPaths })}
              canEdit
            />
          ) : null}
          {activeTab === POMODORO_TAB_ID ? pomodoroPanel : null}
          {boards.length === 0 && !isArchiveTab && activeTab !== POMODORO_TAB_ID && !manager.isLoading ? (
            <div className="tm-empty">
              <p>{settings.activeVaultPath ? 'No hay tableros todavía.' : 'Abrí una biblioteca para usar Task Manager.'}</p>
              {settings.activeVaultPath && canManageBoards ? (
                <div className="tm-empty-actions">
                  <NotiaButton variant="primary" onClick={manager.openBoardCreateDialog}>Nuevo tablero</NotiaButton>
                  {openImport ? <NotiaButton onClick={openImport}>Importar desde Obsidian</NotiaButton> : null}
                </div>
              ) : null}
            </div>
          ) : null}
        </div>
        </>)}

        <BoardEditDialog
          open={manager.boardDialog.open}
          mode={manager.boardDialog.mode}
          board={manager.boardDialog.board}
          palette={snapshot.palette}
          contexts={contexts}
          context={manager.context ?? { libraryId: '', libraryUserId: '' }}
          lockNameAndColor={manager.boardDialog.board?.name === 'default'}
          onClose={manager.closeBoardDialog}
          onSave={manager.saveBoard}
          onDelete={canManageBoards && manager.boardDialog.board && manager.boardDialog.board.name !== 'default'
            ? () => {
              const name = manager.boardDialog.board?.name
              if (name) void removeBoard(name).then((removed) => { if (removed) manager.closeBoardDialog() })
            }
            : undefined}
        />

        <BoardPeopleDrawer
          open={manager.peoplePanel.open}
          board={peopleBoard}
          palette={snapshot.palette}
          initialTab={manager.peoplePanel.tab}
          onClose={manager.closePeoplePanel}
          onAddMember={async (name) => { await intent({ kind: 'add-board-member', board: manager.peoplePanel.board, name }) }}
          onRemoveMember={async (name) => { await intent({ kind: 'remove-board-member', board: manager.peoplePanel.board, name }) }}
          onAddProject={async (name, color) => { await intent({ kind: 'add-board-project', board: manager.peoplePanel.board, name, color }) }}
          onRemoveProject={async (name) => { await intent({ kind: 'remove-board-project', board: manager.peoplePanel.board, name }) }}
        />

        {manager.newTask ? (
          <NewTaskDialog
            preset={manager.newTask}
            boards={boards}
            columns={snapshot.columns}
            tasks={visibleTasks}
            workflows={snapshot.workflows}
            onSubmit={intent}
            onClose={manager.closeNewTask}
          />
        ) : null}

        {workflowTask && manager.context ? (
          <TaskWorkflowDialog
            key={workflowTask.filePath}
            task={workflowTask}
            context={manager.context}
            generation={snapshot.generation}
            onIntent={intent}
            onManageWorkflows={openWorkflows ? () => {
              setWorkflowTaskPath(null)
              openWorkflows()
            } : undefined}
            onClose={() => setWorkflowTaskPath(null)}
          />
        ) : null}

        {showsWorkflows && manager.context ? (
          <WorkflowsDialog
            workflows={snapshot.workflows}
            tasks={snapshot.tasks}
            context={manager.context}
            onIntent={intent}
            onClose={() => setShowsWorkflows(false)}
          />
        ) : null}

        {showsImport && manager.context ? (
          <TaskImportDialog
            context={manager.context}
            onClose={() => setShowsImport(false)}
            onImported={(summary) => {
              setNotice(summary)
              void manager.reload()
            }}
          />
        ) : null}

        <TaskCommentDialog task={commentTask} onClose={() => setCommentTask(null)} onSubmit={submitComment} />

        {sourceDialog ? (
          <TaskSourceDialog
            state={sourceDialog}
            libraryId={vault?.libraryId}
            contexts={contexts}
            onSourceChange={(source) => {
              setSourceDialog((previous) => previous ? { ...previous, source } : previous)
            }}
            onSave={() => void saveSource()}
            onClose={() => setSourceDialog(null)}
            onOpenLinkedFile={onOpenTaskFile}
          />
        ) : null}

        <TaskToasts
          undo={manager.undoToast}
          onUndo={() => void manager.undo()}
          onDismissUndo={manager.dismissUndo}
          error={manager.error}
          onDismissError={() => manager.setError(null)}
          notice={notice}
          onDismissNotice={() => setNotice(null)}
        />
      </div>
    </ThemeProvider>
  )
}

export const TaskManagerApp = memo(TaskManagerAppComponent, areTaskManagerAppPropsEqual)
TaskManagerApp.displayName = 'TaskManagerApp'

function areTaskManagerAppPropsEqual(
  previous: TaskManagerAppProps,
  next: TaskManagerAppProps,
): boolean {
  return previous.embedded === next.embedded
    && (previous.vault?.path ?? '') === (next.vault?.path ?? '')
    && (previous.vault?.libraryId ?? '') === (next.vault?.libraryId ?? '')
    && (previous.vault?.androidTreeUri ?? '') === (next.vault?.androidTreeUri ?? '')
    && sameBoardNames(previous.publishedBoardNames, next.publishedBoardNames)
    && previous.canManageBoards === next.canManageBoards
    && previous.onOpenTaskFile === next.onOpenTaskFile
    && previous.onOpenTask === next.onOpenTask
    && previous.onActivePanelChange === next.onActivePanelChange
    && previous.onActiveChatContextChange === next.onActiveChatContextChange
    && previous.onPublishedChatContextChange === next.onPublishedChatContextChange
    && previous.contexts === next.contexts
}

function sameBoardNames(previous?: readonly string[], next?: readonly string[]): boolean {
  if (previous === next) return true
  if (!previous || !next || previous.length !== next.length) return false
  return previous.every((boardName, index) => boardName === next[index])
}
