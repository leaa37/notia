import { memo, useCallback, useMemo, useState } from 'react'
import { shallowEqual } from 'react-redux'
import { useAppSelector, useAppDispatch } from '../../store/hooks'
import { selectIsSettingsOpen, selectIsLibraryManagerOpen } from '../../features/ui/uiSelectors'
import { setSettingsOpen, setLibraryManagerOpen } from '../../features/ui/uiSlice'
import { selectAiSettings, selectInkMathPreferences, selectExplorerRefreshIntervalMs, selectTelegramSettings } from '../../features/preferences/preferencesSelectors'
import { selectLibraries, selectSelectedLibraryId } from '../../features/library/librarySelectors'
import { selectContextMenu, selectDialogState, selectClipboardEntry } from '../../features/documents/documentsSelectors'
import { setDialogState, setPendingCreation, setRenamingPath, setClipboardEntry, setContextMenu, setTreeNodes } from '../../features/documents/documentsSlice'
import { useNotiaAction } from '../../context/notiaActions/useNotiaAction'
import { useConfirmationEngine } from '../../context/confirmation/useConfirmationEngine'
import { SettingsModal } from './SettingsModal'
import { LibraryManagerModal } from './LibraryManagerModal'
import { FileTreeContextMenu } from './FileTreeContextMenu'
import { AppDialogModal } from './AppDialogModal'
import { FolderContextDialog } from './FolderContextDialog'
import { ColdPassOwnerPasswordModal } from './ColdPassOwnerPasswordModal'
import { ColdPassCredentialModal } from './ColdPassCredentialModal'
import { mutateLibraryEntry, setFolderContext } from '../../services/libraries/libraryRuntime'
import { setFolderExpandedByPath } from '../../utils/tree/setFolderExpandedByPath'
import { store } from '../../store/index'
import { selectActiveLibrary } from '../../features/library/librarySelectors'
import type { AiPreferences } from '../../services/preferences/aiSettingsStorage'
import type { InkMathPreferences } from '../../services/preferences/inkMathSettingsStorage'
import type { TelegramPreferences } from '../../services/preferences/telegramSettingsStorage'
import type { ColdPassEntry, ColdPassEntryView } from '../../types/coldpass'
import type { ColdPassUnlockValues } from './hooks/useColdPassSession'
import type { TaskManagerPublicationPreferences } from '../../services/preferences/taskManagerPublicationSettingsStorage'
import type { LibraryContext } from '../../services/contexts/libraryContexts'

function getParentDirectory(filePath: string): string {
  const lastForwardSlash = filePath.lastIndexOf('/')
  const lastBackwardSlash = filePath.lastIndexOf('\\')
  const separatorIndex = Math.max(lastForwardSlash, lastBackwardSlash)
  if (separatorIndex < 0) { return filePath }
  if (separatorIndex === 0) { return filePath.slice(0, 1) }
  if (separatorIndex === 2 && /^[a-zA-Z]:[\\/]/.test(filePath)) { return filePath.slice(0, 3) }
  return filePath.slice(0, separatorIndex)
}

interface NotiaModalsProps {
  onAiPreferencesChange: (value: AiPreferences) => void
  onExplorerRefreshIntervalMsChange: (value: number) => void
  onInkMathPreferencesChange: (value: InkMathPreferences) => void
  onTelegramPreferencesChange: (value: TelegramPreferences) => void
  taskManagerPublicationPreferences: TaskManagerPublicationPreferences
  onTaskManagerPublicationPreferencesChange: (value: TaskManagerPublicationPreferences) => void
  contexts: LibraryContext[]
  onContextsChange: (value: LibraryContext[]) => void
  coldPassPromptState: {
    open: boolean
    isNew: boolean
    needsLegacyPasskey: boolean
    canUseBiometric: boolean
    errorMessage: string | null
    isSubmitting: boolean
  }
  coldPassDeletePromptState: {
    open: boolean
    deletingIndex: number | null
    errorMessage: string | null
    isSubmitting: boolean
  }
  coldPassImportPromptState: {
    open: boolean
    pendingImport: { importedCount: number; sourceFileName: string; skippedRowCount: number } | null
    errorMessage: string | null
    isSubmitting: boolean
    isSelectingFile: boolean
  }
  coldPassCredentialModalState: {
    open: boolean
    mode: 'create' | 'edit'
    editingIndex: number | null
    generate: boolean
    errorMessage: string | null
    isSubmitting: boolean
  }
  coldPassSession: { entries: ColdPassEntryView[] } | null
  handleSubmitColdPassUnlock: (values: ColdPassUnlockValues) => void
  handleUnlockColdPassWithBiometric: () => void
  handleCloseColdPassPrompt: () => void
  handleSubmitColdPassDeletePassword: (password: string) => void
  handleCloseColdPassDeletePrompt: () => void
  handleSubmitColdPassImportPassword: (password: string) => void
  handleCloseColdPassImportPrompt: () => void
  handleSubmitColdPassCredential: (entry: ColdPassEntry) => void
  handleCloseColdPassCredentialModal: () => void
}

function NotiaModalsComponent({
  onAiPreferencesChange,
  onExplorerRefreshIntervalMsChange,
  onInkMathPreferencesChange,
  onTelegramPreferencesChange,
  taskManagerPublicationPreferences,
  onTaskManagerPublicationPreferencesChange,
  contexts,
  onContextsChange,
  coldPassPromptState,
  coldPassDeletePromptState,
  coldPassImportPromptState,
  coldPassCredentialModalState,
  coldPassSession,
  handleSubmitColdPassUnlock,
  handleUnlockColdPassWithBiometric,
  handleCloseColdPassPrompt,
  handleSubmitColdPassDeletePassword,
  handleCloseColdPassDeletePrompt,
  handleSubmitColdPassImportPassword,
  handleCloseColdPassImportPrompt,
  handleSubmitColdPassCredential,
  handleCloseColdPassCredentialModal,
}: NotiaModalsProps) {
  const dispatch = useAppDispatch()
  const closeTab = useNotiaAction('closeTab')
  const openFile = useNotiaAction('openFile')
  const chatWorkspaceTreeChanged = useNotiaAction('chatWorkspaceTreeChanged')
  const libraryAdded = useNotiaAction('libraryAdded')
  const libraryRemoved = useNotiaAction('libraryRemoved')
  const { confirm } = useConfirmationEngine()

  const isSettingsOpen = useAppSelector(selectIsSettingsOpen)
  const isLibraryManagerOpen = useAppSelector(selectIsLibraryManagerOpen)
  const explorerRefreshIntervalMs = useAppSelector(selectExplorerRefreshIntervalMs)
  const inkMathPreferences = useAppSelector(selectInkMathPreferences, shallowEqual)
  const aiPreferences = useAppSelector(selectAiSettings, shallowEqual)
  const telegramPreferences = useAppSelector(selectTelegramSettings, shallowEqual)
  const libraries = useAppSelector(selectLibraries)
  const activeLibraryId = useAppSelector(selectSelectedLibraryId)
  const contextMenu = useAppSelector(selectContextMenu, shallowEqual)
  const dialogState = useAppSelector(selectDialogState, shallowEqual)
  const clipboardEntry = useAppSelector(selectClipboardEntry, shallowEqual)
  const activeLibrary = useAppSelector(selectActiveLibrary)
  const [folderContextTarget, setFolderContextTarget] = useState<{ path: string; name: string; context: string | null } | null>(null)
  const [folderContextSaving, setFolderContextSaving] = useState(false)
  const [folderContextError, setFolderContextError] = useState<string | null>(null)

  const handleCloseFolderContext = useCallback(() => {
    setFolderContextTarget(null)
    setFolderContextError(null)
  }, [])

  const handleSaveFolderContext = useCallback(async (context: string | null) => {
    if (!activeLibrary || !folderContextTarget) {
      return
    }
    setFolderContextSaving(true)
    setFolderContextError(null)
    const result = await setFolderContext(activeLibrary.id, folderContextTarget.path, context)
    setFolderContextSaving(false)
    if (!result.ok) {
      setFolderContextError(result.error ?? 'No se pudo cambiar el contexto de la carpeta.')
      return
    }
    setFolderContextTarget(null)
    chatWorkspaceTreeChanged(folderContextTarget.path)
  }, [activeLibrary, chatWorkspaceTreeChanged, folderContextTarget])

  // --- Context menu action handler (self-contained, no longer passed from NotiaMenu) ---

  const handleContextMenuAction = useCallback(async (actionId: string) => {
    const currentContextMenu = store.getState().documents.contextMenu
    if (!activeLibrary || !currentContextMenu) {
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-folder-root') {
      dispatch(setPendingCreation({ id: `pending-folder-${Date.now()}`, kind: 'folder', initialName: 'Nueva carpeta', parentPath: activeLibrary.path }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-note-root') {
      dispatch(setPendingCreation({ id: `pending-note-${Date.now()}`, kind: 'note', initialName: 'Nueva nota', parentPath: activeLibrary.path }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-mermaid-root') {
      dispatch(setPendingCreation({ id: `pending-mermaid-${Date.now()}`, kind: 'mermaid', initialName: 'Nuevo diagrama', parentPath: activeLibrary.path }))
      dispatch(setContextMenu(null))
      return
    }
    if (currentContextMenu.type !== 'node') { dispatch(setContextMenu(null)); return }
    const targetNode = currentContextMenu.node
    const targetPath = targetNode.path
    if (!targetPath) { dispatch(setContextMenu(null)); return }
    const targetDirectory = targetNode.type === 'folder' ? targetPath : getParentDirectory(targetPath)

    if (actionId === 'copy') {
      dispatch(setClipboardEntry({ path: targetPath, mode: 'copy' }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'copy-system-path') {
      try { await navigator.clipboard.writeText(targetPath) } catch {
        dispatch(setDialogState({ type: 'info', title: 'No se pudo copiar', message: 'No se pudo copiar el path al portapapeles.' }))
      }
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'move') {
      dispatch(setClipboardEntry({ path: targetPath, mode: 'move' }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'paste') {
      const currentClipboardEntry = store.getState().documents.clipboardEntry
      if (!currentClipboardEntry) { dispatch(setContextMenu(null)); return }
      const pasteResult = await mutateLibraryEntry(activeLibrary, {
        action: 'paste', sourcePath: currentClipboardEntry.path,
        targetDirectoryPath: targetDirectory || activeLibrary.path, mode: currentClipboardEntry.mode,
      })
      if (!pasteResult.ok) {
        dispatch(setDialogState({ type: 'info', title: 'No se pudo pegar', message: pasteResult.error ?? 'No se pudo pegar el elemento.' }))
      } else if (currentClipboardEntry.mode === 'move') {
        closeTab(currentClipboardEntry.path)
        dispatch(setClipboardEntry(null))
      }
      dispatch(setContextMenu(null))
      chatWorkspaceTreeChanged(targetDirectory || currentClipboardEntry.path)
      return
    }
    if (actionId === 'delete') {
      const shouldDelete = await confirm({
        title: 'Confirmar eliminacion',
        message: `Eliminar "${targetNode.name}"? Esta accion no se puede deshacer.`,
        confirmLabel: 'Eliminar', cancelLabel: 'Cancelar', tone: 'danger',
      })
      if (!shouldDelete) { dispatch(setContextMenu(null)); return }
      const deleteResult = await mutateLibraryEntry(activeLibrary, { action: 'delete', targetPath })
      if (!deleteResult.ok) {
        dispatch(setDialogState({ type: 'info', title: 'No se pudo eliminar', message: deleteResult.error ?? 'No se pudo eliminar el elemento.' }))
        dispatch(setContextMenu(null))
        return
      }
      closeTab(targetPath)
      dispatch(setContextMenu(null))
      chatWorkspaceTreeChanged(targetPath)
      return
    }
    if (actionId === 'folder-context' && targetNode.type === 'folder') {
      setFolderContextError(null)
      setFolderContextTarget({ path: targetPath, name: targetNode.name, context: targetNode.context ?? null })
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'rename') {
      dispatch(setRenamingPath(targetPath))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-subfolder' && targetNode.type === 'folder') {
      const currentTreeNodes = store.getState().documents.treeNodes
      store.dispatch(setTreeNodes(setFolderExpandedByPath(currentTreeNodes, targetPath, true)))
      dispatch(setPendingCreation({ id: `pending-subfolder-${Date.now()}`, kind: 'folder', initialName: 'Nueva carpeta', parentPath: targetPath }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-note' && targetNode.type === 'folder') {
      const currentTreeNodes = store.getState().documents.treeNodes
      store.dispatch(setTreeNodes(setFolderExpandedByPath(currentTreeNodes, targetPath, true)))
      dispatch(setPendingCreation({ id: `pending-note-${Date.now()}`, kind: 'note', initialName: 'Nueva nota', parentPath: targetPath }))
      dispatch(setContextMenu(null))
      return
    }
    if (actionId === 'new-mermaid' && targetNode.type === 'folder') {
      const currentTreeNodes = store.getState().documents.treeNodes
      store.dispatch(setTreeNodes(setFolderExpandedByPath(currentTreeNodes, targetPath, true)))
      dispatch(setPendingCreation({ id: `pending-mermaid-${Date.now()}`, kind: 'mermaid', initialName: 'Nuevo diagrama', parentPath: targetPath }))
      dispatch(setContextMenu(null))
      return
    }
    dispatch(setContextMenu(null))
  }, [activeLibrary, chatWorkspaceTreeChanged, closeTab, confirm, dispatch])

  const handleCloseSettings = useMemo(() => () => dispatch(setSettingsOpen(false)), [dispatch])
  const openFileFromSettings = useCallback((path: string) => {
    handleCloseSettings()
    void openFile(path)
  }, [handleCloseSettings, openFile])
  const handleCloseLibraryManager = useMemo(() => () => dispatch(setLibraryManagerOpen(false)), [dispatch])
  const contextMenuPosition = useMemo(
    () => ({ x: contextMenu?.x ?? 0, y: contextMenu?.y ?? 0 }),
    [contextMenu?.x, contextMenu?.y],
  )
  const handleContextMenuActionWrapped = useMemo(
    () => (id: string) => { void handleContextMenuAction(id) },
    [handleContextMenuAction],
  )
  const handleContextMenuClose = useMemo(
    () => () => dispatch(setContextMenu(null)),
    [dispatch],
  )
  const handleAppDialogConfirm = useMemo(
    () => () => dispatch(setDialogState(null)),
    [dispatch],
  )
  const handleDialogClose = useMemo(
    () => () => dispatch(setDialogState(null)),
    [dispatch],
  )

  const contextMenuItems = contextMenu?.type === 'empty'
    ? [
        { id: 'new-folder-root', label: 'Crear carpeta nueva' },
        { id: 'new-note-root', label: 'Crear nota nueva' },
        { id: 'new-mermaid-root', label: 'Crear diagrama nuevo' },
      ]
    : contextMenu?.type === 'node'
      ? [
          { id: 'copy', label: 'Copiar' },
          ...(contextMenu.node.type === 'file'
            ? [{ id: 'copy-system-path', label: 'Copiar path del sistema' }]
            : []),
          { id: 'paste', label: 'Pegar', disabled: !clipboardEntry },
          { id: 'move', label: 'Mover' },
          { id: 'rename', label: 'Renombrar' },
          { id: 'delete', label: 'Eliminar', danger: true },
          ...(contextMenu.node.type === 'folder'
            ? [
                { id: 'new-subfolder', label: 'Crear subcarpeta' },
                { id: 'new-note', label: 'Crear nota' },
                { id: 'new-mermaid', label: 'Crear diagrama' },
                { id: 'folder-context', label: 'Contexto de la carpeta…' },
              ]
            : []),
        ]
      : []

  return (
    <>
      <SettingsModal
        open={isSettingsOpen}
        onClose={handleCloseSettings}
        explorerRefreshIntervalMs={explorerRefreshIntervalMs}
        onExplorerRefreshIntervalMsChange={onExplorerRefreshIntervalMsChange}
        inkMathPreferences={inkMathPreferences}
        onInkMathPreferencesChange={onInkMathPreferencesChange}
        aiPreferences={aiPreferences}
        onAiPreferencesChange={onAiPreferencesChange}
        telegramPreferences={telegramPreferences}
        onTelegramPreferencesChange={onTelegramPreferencesChange}
        taskManagerPublicationPreferences={taskManagerPublicationPreferences}
        onTaskManagerPublicationPreferencesChange={onTaskManagerPublicationPreferencesChange}
        contexts={contexts}
        onContextsChange={onContextsChange}
        onOpenFile={openFileFromSettings}
      />
      <LibraryManagerModal
        open={isLibraryManagerOpen}
        libraries={libraries}
        activeLibraryId={activeLibraryId}
        onLibraryAdded={libraryAdded}
        onLibraryRemoved={libraryRemoved}
        onClose={handleCloseLibraryManager}
      />
      <FileTreeContextMenu
        open={Boolean(contextMenu)}
        position={contextMenuPosition}
        items={contextMenuItems}
        onAction={handleContextMenuActionWrapped}
        onClose={handleContextMenuClose}
      />
      <FolderContextDialog
        folderName={folderContextTarget?.name ?? null}
        current={folderContextTarget?.context ?? null}
        contexts={contexts}
        saving={folderContextSaving}
        error={folderContextError}
        onSave={(context) => { void handleSaveFolderContext(context) }}
        onClose={handleCloseFolderContext}
      />
      <AppDialogModal
        open={Boolean(dialogState)}
        title={dialogState?.title ?? ''}
        message={dialogState?.message ?? ''}
        confirmLabel="Aceptar"
        onConfirm={handleAppDialogConfirm}
        onClose={handleDialogClose}
      />
      <ColdPassOwnerPasswordModal
        open={coldPassPromptState.open}
        title={coldPassPromptState.isNew ? 'Crear ColdPass' : 'Desbloquear ColdPass'}
        message={coldPassPromptState.isNew
          ? 'ColdPass se cifra con la contraseña del Owner. Si la olvidás, no hay forma de recuperar las credenciales.'
          : coldPassPromptState.needsLegacyPasskey
            ? 'ColdPass ahora usa la contraseña del Owner. Ingresala junto con la passkey anterior del vault para pasarlo, una sola vez.'
            : 'Ingresá la contraseña del Owner. El vault se descifra solo en memoria y se bloquea al salir de ColdPass.'}
        submitLabel={coldPassPromptState.isNew ? 'Crear' : 'Desbloquear'}
        submittingLabel={coldPassPromptState.isNew ? 'Creando…' : 'Desbloqueando…'}
        needsLegacyPasskey={coldPassPromptState.needsLegacyPasskey}
        errorMessage={coldPassPromptState.errorMessage}
        isSubmitting={coldPassPromptState.isSubmitting}
        onUseBiometric={coldPassPromptState.canUseBiometric ? handleUnlockColdPassWithBiometric : undefined}
        autoBiometric={coldPassPromptState.canUseBiometric}
        onSubmit={handleSubmitColdPassUnlock}
        onClose={handleCloseColdPassPrompt}
      />
      <ColdPassOwnerPasswordModal
        open={coldPassDeletePromptState.open}
        title="Confirmar eliminación"
        message="Ingresá la contraseña del Owner para eliminar esta credencial."
        submitLabel="Eliminar"
        submittingLabel="Eliminando…"
        errorMessage={coldPassDeletePromptState.errorMessage}
        isSubmitting={coldPassDeletePromptState.isSubmitting}
        onSubmit={({ password }) => handleSubmitColdPassDeletePassword(password)}
        onClose={handleCloseColdPassDeletePrompt}
      />
      <ColdPassOwnerPasswordModal
        open={coldPassImportPromptState.open}
        title="Confirmar importación"
        message={coldPassImportPromptState.pendingImport
          ? `Se validaron ${coldPassImportPromptState.pendingImport.importedCount} credenciales desde ${coldPassImportPromptState.pendingImport.sourceFileName}. Ingresá la contraseña del Owner para importarlas al vault.`
          : 'Ingresá la contraseña del Owner para confirmar la importación del vault.'}
        submitLabel="Importar"
        submittingLabel="Importando…"
        errorMessage={coldPassImportPromptState.errorMessage}
        isSubmitting={coldPassImportPromptState.isSubmitting}
        onSubmit={({ password }) => handleSubmitColdPassImportPassword(password)}
        onClose={handleCloseColdPassImportPrompt}
      />
      <ColdPassCredentialModal
        open={coldPassCredentialModalState.open}
        mode={coldPassCredentialModalState.mode}
        initialEntry={
          coldPassCredentialModalState.mode === 'edit'
            && coldPassCredentialModalState.editingIndex !== null
            ? coldPassSession?.entries[coldPassCredentialModalState.editingIndex] ?? null
            : null
        }
        openGenerator={coldPassCredentialModalState.generate}
        isSubmitting={coldPassCredentialModalState.isSubmitting}
        errorMessage={coldPassCredentialModalState.errorMessage}
        onSubmit={handleSubmitColdPassCredential}
        onClose={handleCloseColdPassCredentialModal}
      />
    </>
  )
}

export const NotiaModals = memo(NotiaModalsComponent)
NotiaModals.displayName = 'NotiaModals'
