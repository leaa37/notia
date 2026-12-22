import { useCallback } from 'react'
import { useAppDispatch } from '../../../store/hooks'
import { hydrateLibraryCatalog, removeLibraryById } from '../../../features/library/librarySlice'
import { setLibraryManagerOpen } from '../../../features/ui/uiSlice'
import { useConfirmationEngine } from '../../../context/confirmation/useConfirmationEngine'
import type { NotiaLibrary } from '../../../types/notia'
import { revokeLibraryBinding } from '../../../services/libraries/libraryRuntime'
import { addLibraryToCatalog } from '../../../services/libraries/libraryStorage'

interface UseLibraryManagerActionsParams {
  closeTabsByPath: (path: string) => Promise<boolean>
  persistDirtyTextDocuments: () => Promise<boolean>
}

export function useLibraryManagerActions({
  closeTabsByPath,
  persistDirtyTextDocuments,
}: UseLibraryManagerActionsParams) {
  const dispatch = useAppDispatch()
  const { confirm } = useConfirmationEngine()

  const handleLibraryAdded = useCallback(async (library: NotiaLibrary) => {
    if (!(await persistDirtyTextDocuments())) {
      throw new Error('No se pudieron guardar los cambios pendientes antes de agregar la libreria.')
    }
    // The backend stores and selects it (or the library that already has that
    // folder) before the explorer opens it.
    const { catalog } = await addLibraryToCatalog(library)
    dispatch(hydrateLibraryCatalog(catalog))
    dispatch(setLibraryManagerOpen(false))
  }, [dispatch, persistDirtyTextDocuments])

  const handleLibraryRemoved = useCallback(async (library: NotiaLibrary) => {
    const shouldRemove = await confirm({
      title: 'Quitar libreria',
      message: `Quitar "${library.name}" de Notia? Esta accion no borra la carpeta en disco.`,
      confirmLabel: 'Quitar', cancelLabel: 'Cancelar', tone: 'danger',
    })
    if (!shouldRemove) { return }
    if (!(await closeTabsByPath(library.path))) { return }
    try {
      await revokeLibraryBinding(library.id)
    } catch {
      // The native binding may already be absent after a restart.
    }
    dispatch(removeLibraryById(library.id))
  }, [closeTabsByPath, confirm, dispatch])

  return {
    handleLibraryAdded,
    handleLibraryRemoved,
  }
}
