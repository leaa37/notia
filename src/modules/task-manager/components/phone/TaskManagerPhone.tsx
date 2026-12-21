import { useEffect, useMemo, useState, type ReactNode } from 'react'
import type { TaskManagerBackendContext } from '../../services/taskManagerService'
import type { TaskBoardViewMode } from '../../services/taskManagerStorage'
import type { TaskArchive } from '../../types/taskBoardTypes'
import type { Board } from '../../types/taskManagerTypes'
import type { ManagementRequest, ManagementView } from '../../types/managementTypes'
import { buildTaskIndex } from '../card/taskDisplay'
import type { TaskBoardActions, TaskViewData } from '../card/taskViewTypes'
import { PhoneArchive } from './PhoneArchive'
import { PhoneBoard } from './PhoneBoard'
import { PhoneBoardsSheet } from './PhoneBoardsSheet'
import { PhoneBottomNav, type PhoneSection } from './PhoneBottomNav'
import { PhoneHeader, type PhoneView } from './PhoneHeader'
import { PhoneManagement } from './PhoneManagement'
import { PhoneSheet, PhoneSheetTitle } from './PhoneSheet'
import { PhoneTable } from './PhoneTable'
import { PhoneTaskDetail } from './PhoneTaskDetail'
import { PhoneIcon, type PhoneIconName } from './phoneIcons'
import '../../styles/taskManagerTokens.css'
import '../../styles/taskPhone.css'

export interface TaskManagerPhoneProps extends TaskViewData, TaskBoardActions {
  /** The open board; null shows the Tabla, with all of them. */
  board: Board | null
  query: string
  onQueryChange: (query: string) => void
  /** View of the open board. */
  viewMode: TaskBoardViewMode
  /** Boards folded in the Tabla. */
  collapsed: Record<string, boolean>
  onToggleCollapsed: (board: string, collapsed: boolean) => void
  archive: TaskArchive
  finishedCount: number
  pomodoroRunning: boolean
  /** The Pomodoro panel of the app, shown in its section. */
  pomodoro: ReactNode
  management: { view: ManagementView | null; loading: boolean; error: string | null }
  managementRequest: ManagementRequest
  onManagementRequestChange: (request: ManagementRequest) => void
  context: TaskManagerBackendContext | null
  generation: number
  canManageBoards: boolean
  onSelectBoard: (name: string, mode?: TaskBoardViewMode) => void
  onSelectTable: () => void
  onEditBoard: (board: Board) => void
  onNewBoard: () => void
  onOpenWorkflows?: () => void
  onImport?: () => void
  onUndo: () => void
  onRestore: (taskPath: string) => void
  onDeleteArchived: (taskPath: string) => void
}

const ALL_BOARDS = 'Todos los tableros'

/**
 * The Task Manager on a phone (canvas «Versión mobile»): sections at the
 * bottom, one screen at a time and sheets instead of menus. Every change
 * goes through the same intents as the desktop views.
 */
export function TaskManagerPhone(props: TaskManagerPhoneProps) {
  const {
    boards,
    board,
    columns,
    lists,
    tasks,
    visible,
    flashTaskId,
    onNewTask,
    query,
    onQueryChange,
    viewMode,
    collapsed,
    onToggleCollapsed,
    archive,
    finishedCount,
    pomodoroRunning,
    pomodoro,
    management,
    managementRequest,
    onManagementRequestChange,
    context,
    generation,
    canManageBoards,
    onSelectBoard,
    onSelectTable,
    onEditBoard,
    onNewBoard,
    onOpenWorkflows,
    onImport,
    onUndo,
    onRestore,
    onDeleteArchived,
    onIntent,
    onOpenTask,
    onEditSource,
    onComment,
    onOpenWorkflow,
    onOpenPeoplePanel,
  } = props
  const [section, setSection] = useState<Exclude<PhoneSection, 'settings'>>('tasks')
  /** Tasks opened one from the other: a task, then one of its subtasks. */
  const [detailPaths, setDetailPaths] = useState<string[]>([])
  const [openSheet, setOpenSheet] = useState<'boards' | 'settings' | null>(null)
  const [searchOpen, setSearchOpen] = useState(false)
  /** Board «Tablero» and «Management» go back to from the Tabla. */
  const [lastBoard, setLastBoard] = useState(board?.name ?? boards[0]?.name ?? '')
  useEffect(() => {
    if (board) setLastBoard(board.name)
  }, [board])
  const boardToOpen = (boards.find((candidate) => candidate.name === lastBoard) ?? boards[0])?.name ?? ''
  const index = useMemo(() => buildTaskIndex(tasks), [tasks])
  const actions: TaskBoardActions = { onIntent, onOpenTask, onEditSource, onComment, onOpenWorkflow, onOpenPeoplePanel }
  const data: TaskViewData = { boards, columns, lists, tasks, visible, flashTaskId, onNewTask }
  const view: PhoneView = board ? viewMode : 'table'
  const results = visible ? tasks.filter((task) => visible.has(task.filePath) && !task.parentPath).length : null
  const boardName = board?.name ?? ALL_BOARDS
  const boardColor = board?.color ?? 'var(--tm-teal)'

  const changeView = (next: PhoneView) => {
    if (next === 'table') onSelectTable()
    else onSelectBoard(board?.name ?? boardToOpen, next)
  }

  const header = (extra: ReactNode, withSearch: boolean) => (
    <PhoneHeader
      boardName={boardName}
      boardColor={boardColor}
      boardCount={view === 'management' ? null : board ? board.counts.active : boards.reduce((sum, candidate) => sum + candidate.counts.active, 0)}
      onOpenBoards={() => setOpenSheet('boards')}
      search={withSearch ? {
        open: searchOpen,
        query,
        resultLabel: results === null ? null : results === 1 ? '1 resultado' : `${results} resultados`,
        onToggle: () => {
          if (searchOpen) onQueryChange('')
          setSearchOpen(!searchOpen)
        },
        onChange: onQueryChange,
      } : undefined}
      onEditBoard={board && canManageBoards ? () => onEditBoard(board) : undefined}
      view={view}
      onViewChange={changeView}
    >
      {extra}
    </PhoneHeader>
  )

  const openDetail = (path: string) => setDetailPaths((current) => {
    // From a subtask to its task: back to it, not one level deeper.
    const known = current.indexOf(path)
    return known >= 0 ? current.slice(0, known + 1) : [...current, path]
  })
  const closeDetail = () => setDetailPaths((current) => current.slice(0, -1))
  const detailPath = detailPaths[detailPaths.length - 1]
  const detailTask = detailPath ? index.taskByPath.get(detailPath) ?? null : null
  const selectSection = (next: PhoneSection) => {
    if (next === 'settings') {
      setOpenSheet('settings')
      return
    }
    setDetailPaths([])
    setSection(next)
  }
  const fromSheet = (action: () => void) => () => {
    setOpenSheet(null)
    action()
  }

  let screen: ReactNode
  if (detailPath) {
    const parentPath = detailTask?.parentPath
    const previous = detailPaths.length > 1 ? index.taskByPath.get(detailPaths[detailPaths.length - 2]) : undefined
    screen = (
      <PhoneTaskDetail
        key={detailPath}
        task={detailTask}
        subtasks={index.subtasksByParent.get(detailPath) ?? []}
        parent={parentPath ? index.taskByPath.get(parentPath) ?? null : null}
        board={boards.find((candidate) => candidate.name === detailTask?.board) ?? board ?? boards[0]}
        boards={boards}
        columns={columns}
        backLabel={previous?.title ?? (board ? board.name : 'Tabla')}
        backColor={boardColor}
        context={context}
        generation={generation}
        onIntent={onIntent}
        onBack={closeDetail}
        onOpenNote={onOpenTask}
        onOpenWorkflow={onOpenWorkflow}
        onOpenDetail={openDetail}
        onUndo={onUndo}
      />
    )
  } else if (section === 'pomodoro') {
    screen = (
      <div className="tmp-screen">
        <header className="tmp-header tmp-header--plain">
          <div className="tmp-title-row"><h1 className="tmp-screen-title">Pomodoro</h1></div>
        </header>
        <main className="tmp-main tmp-main--pomodoro">{pomodoro}</main>
      </div>
    )
  } else if (section === 'archive') {
    screen = (
      <PhoneArchive
        boardName={board?.name ?? null}
        finished={board ? archive.finished.filter((row) => row.board === board.name) : archive.finished}
        cancelled={board ? archive.cancelled.filter((row) => row.board === board.name) : archive.cancelled}
        onRestore={onRestore}
        onDelete={onDeleteArchived}
      />
    )
  } else if (!board) {
    screen = (
      <PhoneTable
        {...data}
        {...actions}
        collapsed={collapsed}
        onToggleCollapsed={onToggleCollapsed}
        renderHeader={(filters) => header(filters, true)}
        newTaskBoard={boardToOpen}
        onOpenDetail={openDetail}
      />
    )
  } else if (viewMode === 'management') {
    screen = (
      <PhoneManagement
        view={management.view}
        loading={management.loading}
        error={management.error}
        request={managementRequest}
        onRequestChange={onManagementRequestChange}
        onOpenTask={openDetail}
        renderHeader={(extra) => header(extra, false)}
      />
    )
  } else {
    screen = (
      <PhoneBoard
        {...data}
        {...actions}
        key={board.name}
        board={board}
        renderHeader={(chips) => header(chips, true)}
        onOpenDetail={openDetail}
      />
    )
  }

  const settings: Array<{ label: string; icon: PhoneIconName; hint?: string; run: () => void }> = [
    ...(board ? [
      { label: 'Editar tablero', icon: 'pencil' as const, hint: board.name, run: () => onEditBoard(board) },
      { label: 'Personas y proyectos', icon: 'personAdd' as const, hint: board.name, run: () => onOpenPeoplePanel('people', board.name) },
    ] : []),
    { label: 'Nuevo tablero', icon: 'plus', run: onNewBoard },
    ...(onOpenWorkflows ? [{ label: 'Workflows', icon: 'workflow' as const, run: onOpenWorkflows }] : []),
    ...(onImport ? [{ label: 'Importar desde Obsidian', icon: 'importInto' as const, run: onImport }] : []),
  ]

  return (
    <div className={`tmp-root${detailPath ? ' is-detail' : ''}`}>
      {screen}
      {detailPath ? null : (
        <PhoneBottomNav
          section={section}
          archiveCount={finishedCount}
          pomodoroRunning={pomodoroRunning}
          canEditBoard={canManageBoards}
          onSelect={selectSection}
        />
      )}
      {openSheet === 'boards' ? (
        <PhoneBoardsSheet
          boards={boards}
          activeBoard={board?.name ?? null}
          onEditBoard={board && canManageBoards ? fromSheet(() => onEditBoard(board)) : undefined}
          onNewBoard={canManageBoards ? fromSheet(onNewBoard) : undefined}
          onSelect={(name) => fromSheet(() => { setDetailPaths([]); onSelectBoard(name) })()}
          onSelectTable={fromSheet(() => { setDetailPaths([]); onSelectTable() })}
          onClose={() => setOpenSheet(null)}
        />
      ) : null}
      {openSheet === 'settings' ? (
        <PhoneSheet label="Ajustes" onClose={() => setOpenSheet(null)}>
          <PhoneSheetTitle title="Ajustes" />
          <div className="tmp-group">
            {settings.map((item) => (
              <button key={item.label} type="button" className="tmp-row" onClick={fromSheet(item.run)}>
                <PhoneIcon name={item.icon} size={18} className="tmp-row-icon" />
                <span className="tmp-row-label">{item.label}</span>
                {item.hint ? <span className="tmp-row-value">{item.hint}</span> : null}
              </button>
            ))}
          </div>
        </PhoneSheet>
      ) : null}
    </div>
  )
}
