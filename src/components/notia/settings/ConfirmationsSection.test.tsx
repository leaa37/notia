// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen } from '@testing-library/react'
import type { ConfirmationGroup } from '../../../services/ai/aiRuntime'

const runtime = vi.hoisted(() => ({ listConfirmationOperations: vi.fn() }))

vi.mock('../../../services/ai/aiRuntime', () => runtime)

const { ConfirmationsSection } = await import('./ConfirmationsSection')

const groups: ConfirmationGroup[] = [
  {
    id: 'correo',
    label: 'Gmail y Google Calendar',
    tools: [
      { name: 'mark_gmail_read', label: 'Marcar correos como leídos' },
      { name: 'send_gmail_message', label: 'Enviar un correo' },
    ],
  },
  { id: 'terminal', label: 'Terminal', tools: [{ name: 'run_terminal_command', label: 'Ejecutar un comando' }] },
]

afterEach(cleanup)

describe('ConfirmationsSection', () => {
  it('shows each group with how many operations ask and turns one off', async () => {
    runtime.listConfirmationOperations.mockResolvedValue(groups)
    const onChange = vi.fn()
    render(<ConfirmationsSection skipped={['mark_gmail_read']} onChange={onChange} />)
    expect(await screen.findByText('1 de 2 piden confirmación')).toBeTruthy()
    expect(screen.getByText('1 de 1 piden confirmación')).toBeTruthy()

    const send = screen.getByRole('switch', { name: 'Enviar un correo: pide confirmación' }) as HTMLInputElement
    expect(send.checked).toBe(true)
    expect((screen.getByRole('switch', { name: 'Marcar correos como leídos: pide confirmación' }) as HTMLInputElement).checked).toBe(false)
    fireEvent.click(send)
    expect(onChange).toHaveBeenLastCalledWith(['mark_gmail_read', 'send_gmail_message'])

    // The group switch makes every operation of the group ask again.
    fireEvent.click(screen.getByRole('switch', { name: 'Todas las operaciones de Gmail y Google Calendar piden confirmación' }))
    expect(onChange).toHaveBeenLastCalledWith([])
  })

  it('says when the list cannot be read', async () => {
    runtime.listConfirmationOperations.mockRejectedValue(new Error('Sin conexión con el host.'))
    render(<ConfirmationsSection skipped={[]} onChange={vi.fn()} />)
    expect(await screen.findByText('Sin conexión con el host.')).toBeTruthy()
  })
})
