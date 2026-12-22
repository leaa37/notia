// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const saveDiagnostics = vi.fn()
vi.mock('../../../services/diagnostics/diagnosticsService', () => ({
  readDiagnostics: vi.fn(),
  saveDiagnostics: (libraryId: string) => saveDiagnostics(libraryId),
}))

import { DiagnosticsSection } from './DiagnosticsSection'

describe('DiagnosticsSection', () => {
  afterEach(cleanup)

  it('saves the diagnostics in the library and says where', async () => {
    saveDiagnostics.mockResolvedValueOnce({ path: 'Diagnóstico/notia-android-1.txt' })
    render(<DiagnosticsSection libraryId="lib-1" />)
    fireEvent.click(screen.getByRole('button', { name: 'Guardar en la biblioteca' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('Diagnóstico/notia-android-1.txt'))
    expect(saveDiagnostics).toHaveBeenCalledWith('lib-1')
  })

  it('shows the error of the backend', async () => {
    saveDiagnostics.mockRejectedValueOnce({ code: 'storage', message: 'No se pudo guardar el diagnóstico.' })
    render(<DiagnosticsSection libraryId="lib-1" />)
    fireEvent.click(screen.getByRole('button', { name: 'Guardar en la biblioteca' }))
    await waitFor(() => expect(screen.getByRole('status').textContent).toContain('No se pudo guardar el diagnóstico.'))
  })

  it('cannot save without a library', () => {
    render(<DiagnosticsSection libraryId={null} />)
    expect(screen.getByRole('button', { name: 'Guardar en la biblioteca' })).toHaveProperty('disabled', true)
  })
})
