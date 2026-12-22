import { takeBootstrapPart, takeBootstrapSnapshot } from '../runtime/windowBootstrap'
import { callBackend } from '../transport'
import type { NotiaLibrary } from '../../types/notia'

/** Keys of the catalog kept by older versions in WebView storage. */
const LEGACY_LIBRARIES_STORAGE_KEY = 'notia:libraries'
const LEGACY_ACTIVE_LIBRARY_STORAGE_KEY = 'notia:active-library-id'

export interface LibraryCatalogSnapshot {
  libraries: NotiaLibrary[]
  selectedLibraryId: string | null
}

interface BackendLibraryCatalog extends LibraryCatalogSnapshot {
  initialized: boolean
}

/** Shape of a library kept by older versions; the backend validates the rest. */
function isStoredLibrary(value: unknown): value is NotiaLibrary {
  if (!value || typeof value !== 'object') {
    return false
  }
  const candidate = value as NotiaLibrary
  return typeof candidate.id === 'string' && typeof candidate.name === 'string' && typeof candidate.path === 'string'
}

function readLegacyCatalog(): LibraryCatalogSnapshot {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(LEGACY_LIBRARIES_STORAGE_KEY) ?? '[]')
    const libraries = Array.isArray(parsed) ? parsed.filter(isStoredLibrary) : []
    return { libraries, selectedLibraryId: localStorage.getItem(LEGACY_ACTIVE_LIBRARY_STORAGE_KEY) }
  } catch {
    return { libraries: [], selectedLibraryId: null }
  }
}

function clearLegacyCatalog(): void {
  try {
    localStorage.removeItem(LEGACY_LIBRARIES_STORAGE_KEY)
    localStorage.removeItem(LEGACY_ACTIVE_LIBRARY_STORAGE_KEY)
  } catch {
    // WebView storage may be unavailable; the backend catalog is authoritative.
  }
}

/** The catalog as the backend returns it, ready to show (names and paths). */
function toSnapshot(catalog: LibraryCatalogSnapshot): LibraryCatalogSnapshot {
  return { libraries: catalog.libraries, selectedLibraryId: catalog.selectedLibraryId ?? null }
}

/** Stores the catalog in the backend and returns what it kept. */
export async function saveLibraryCatalog(snapshot: LibraryCatalogSnapshot): Promise<LibraryCatalogSnapshot> {
  const saved = await callBackend<BackendLibraryCatalog>('backend_save_library_catalog', {
    catalog: {
      libraries: snapshot.libraries.map(({ id, name, path, androidTreeUri }) => ({
        id,
        name,
        path,
        ...(androidTreeUri ? { androidTreeUri } : {}),
      })),
      selectedLibraryId: snapshot.selectedLibraryId,
    },
  })
  return toSnapshot(saved)
}

export interface AddedLibrary {
  /** The library now selected: the one added or the one that already had that folder. */
  library: NotiaLibrary
  catalog: LibraryCatalogSnapshot
}

/**
 * Adds the folder the picker bound to `library.id` and selects it. The backend
 * stores it before answering, so the library can be opened right away.
 */
export async function addLibraryToCatalog(library: NotiaLibrary): Promise<AddedLibrary> {
  const added = await callBackend<{ library: NotiaLibrary; catalog: BackendLibraryCatalog }>('backend_add_library', {
    library: {
      id: library.id,
      name: library.name,
      path: library.path,
      ...(library.androidTreeUri ? { androidTreeUri: library.androidTreeUri } : {}),
    },
  })
  return { library: added.library, catalog: toSnapshot(added.catalog) }
}

/** The catalog the last start showed, to paint before the backend answers. */
export function lastShownLibraryCatalog(): LibraryCatalogSnapshot | null {
  const catalog = takeBootstrapSnapshot<BackendLibraryCatalog>('catalog')
  return catalog?.initialized ? toSnapshot(catalog) : null
}

/**
 * Loads the library catalog from the backend. The first time, the catalog
 * kept by older versions in WebView storage is migrated and then removed.
 */
export async function loadLibraryCatalog(): Promise<LibraryCatalogSnapshot> {
  // The window's first load comes with the bootstrap answer.
  const catalog = (await takeBootstrapPart<BackendLibraryCatalog>('catalog')) ?? await callBackend<BackendLibraryCatalog>('backend_library_catalog')
  if (catalog.initialized) {
    return toSnapshot(catalog)
  }
  const migrated = await saveLibraryCatalog(readLegacyCatalog())
  clearLegacyCatalog()
  return migrated
}
