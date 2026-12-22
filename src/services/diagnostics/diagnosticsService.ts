import { callBackend } from '../transport'
import { windowLogIfSeparate } from '../window/daemonBackend'

export interface DiagnosticsReport {
  text: string
  lines: number
}

export interface SavedDiagnostics {
  path: string
}

/** Recent log of this device's backend, without private content. With the
 * backend in another process, the window's own log goes with it. */
export async function readDiagnostics(): Promise<DiagnosticsReport> {
  const windowLog = await windowLogIfSeparate()
  return callBackend<DiagnosticsReport>('diagnostics_report', { payload: { windowLog } })
}

/** Saves the diagnostics as a text file of the library. */
export async function saveDiagnostics(libraryId: string): Promise<SavedDiagnostics> {
  const windowLog = await windowLogIfSeparate()
  return callBackend<SavedDiagnostics>('diagnostics_save', { payload: { libraryId, windowLog } })
}
