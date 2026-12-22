import { afterEach, describe, expect, it, vi } from 'vitest'

const callBackend = vi.fn()
const windowLog = vi.fn()
vi.mock('../transport', () => ({ callBackend: (...args: unknown[]) => callBackend(...args) }))
vi.mock('../window/daemonBackend', () => ({ windowLogIfSeparate: () => windowLog() }))

import { readDiagnostics, saveDiagnostics } from './diagnosticsService'

afterEach(() => {
  callBackend.mockReset()
  windowLog.mockReset()
})

describe('diagnosticsService', () => {
  it('sends the window log to the backend, which writes the report', async () => {
    windowLog.mockResolvedValue(['WARN ventana'])
    callBackend.mockResolvedValue({ text: 'x', lines: 1 })
    await readDiagnostics()
    expect(callBackend).toHaveBeenCalledWith('diagnostics_report', { payload: { windowLog: ['WARN ventana'] } })
    await saveDiagnostics('biblioteca')
    expect(callBackend).toHaveBeenLastCalledWith('diagnostics_save', { payload: { libraryId: 'biblioteca', windowLog: ['WARN ventana'] } })
  })
})
