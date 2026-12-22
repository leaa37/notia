// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'

const runtime = vi.hoisted(() => ({ getOpenCodeUsage: vi.fn() }))

vi.mock('../../../services/ai/aiRuntime', () => runtime)

const { OpenCodeUsageSection } = await import('./OpenCodeUsageSection')

const preferences: AiPreferences = {
  ollamaUrl: '',
  selectedModel: '',
  opencodeApiKey: '',
  opencodeModel: 'glm-5.3',
  thinkingEnabled: true,
  thinkingLevel: 'medium',
}

describe('OpenCodeUsageSection', () => {
  beforeEach(() => runtime.getOpenCodeUsage.mockReset())
  afterEach(cleanup)

  it('shows how much is left of each limit of the plan', async () => {
    runtime.getOpenCodeUsage.mockResolvedValue([
      { id: 'rolling', label: 'Últimas 5 horas', usedPercent: 30, remainingPercent: 70, exhausted: false, resetsAt: '2026-12-05T20:00:00.000Z' },
      { id: 'weekly', label: 'Semana', usedPercent: 100, remainingPercent: 0, exhausted: true },
    ])
    render(<OpenCodeUsageSection preferences={preferences} />)

    expect((await screen.findByRole('progressbar', { name: 'Uso de Últimas 5 horas' })).getAttribute('aria-valuenow')).toBe('30')
    expect(screen.getByText('Queda 70%')).toBeTruthy()
    expect(screen.getByText('Agotado')).toBeTruthy()
    expect(runtime.getOpenCodeUsage).toHaveBeenCalledWith(preferences)
  })

  it('says why the usage could not be read and asks again on demand', async () => {
    runtime.getOpenCodeUsage.mockRejectedValueOnce(new Error('OpenCode Go rechazó la API key. Revisala en Configuración → IA.'))
    render(<OpenCodeUsageSection preferences={preferences} />)
    expect(await screen.findByText('OpenCode Go rechazó la API key. Revisala en Configuración → IA.')).toBeTruthy()

    runtime.getOpenCodeUsage.mockResolvedValueOnce([{ id: 'monthly', label: 'Mes', usedPercent: 10, remainingPercent: 90, exhausted: false }])
    fireEvent.click(screen.getByRole('button', { name: 'Actualizar' }))
    await waitFor(() => expect(screen.getByText('Queda 90%')).toBeTruthy())
  })
})
