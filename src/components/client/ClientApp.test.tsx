// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { ConnectionView } from '../../services/connection/connectionRuntime'

const calls = vi.hoisted(() => ({
  open: vi.fn(),
  save: vi.fn(),
  status: vi.fn(),
}))

vi.mock('../../styles/notia.css', () => ({}))
vi.mock('../../App', () => ({ default: () => null }))
vi.mock('../notia/auth/LoginScreen', () => ({ LoginScreen: () => null }))
vi.mock('../../services/transport', () => ({ subscribeBackend: vi.fn(async () => () => {}) }))
vi.mock('../../services/connection/connectionRuntime', () => ({
  COPY_SYNC_EVENT: 'copy-sync',
  fetchConnection: vi.fn(),
  openClient: calls.open,
  saveConnection: calls.save,
}))
vi.mock('../../services/auth/appAuthRuntime', () => ({
  authErrorMessage: (_reason: unknown, fallback: string) => fallback,
  fetchAppAuthStatus: calls.status,
}))

const { ClientApp } = await import('./ClientApp')

const connection: ConnectionView = {
  mode: 'client',
  hostAddress: '100.76.109.39:52480',
  canHost: false,
  server: { listening: false, port: 52480, error: null },
  link: { state: 'offline', library: null, platform: null, signedIn: false, message: null },
  copyNeedsFolder: false,
  copyFolder: null,
  copyReady: false,
  copy: null,
  progress: null,
  runsServices: false,
  statusInNotification: true,
}

const showUnreachable = async () => {
  calls.open.mockResolvedValue({ opening: 'first-sync', message: 'No se pudo contactar al host de Notia.', connection })
  calls.status.mockRejectedValue(new Error('unreachable'))
  render(<ClientApp initial={connection} />)
  await screen.findByText('Sin conexión con el host')
}

describe('ClientApp unreachable host', () => {
  afterEach(() => {
    cleanup()
    vi.clearAllMocks()
  })

  it('retries against the saved host while the address is unchanged', async () => {
    await showUnreachable()
    fireEvent.click(screen.getByRole('button', { name: 'Reintentar' }))
    await waitFor(() => expect(calls.open).toHaveBeenCalledTimes(2))
    expect(calls.save).not.toHaveBeenCalled()
  })

  it('saves an edited address instead of retrying the old one', async () => {
    calls.save.mockReturnValue(new Promise(() => {}))
    await showUnreachable()
    fireEvent.change(screen.getByLabelText('Host'), { target: { value: '100.85.168.153:52480' } })
    expect(screen.queryByRole('button', { name: 'Reintentar' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Conectar a esta dirección' }))
    expect(calls.save).toHaveBeenCalledWith({ mode: 'client', hostAddress: '100.85.168.153:52480', trustNewCertificate: true })
    expect(calls.open).toHaveBeenCalledTimes(1)
  })
})
