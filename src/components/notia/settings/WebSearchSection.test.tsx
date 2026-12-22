// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

const preferences = vi.hoisted(() => ({ loadDevicePreferences: vi.fn(), saveDevicePreferences: vi.fn() }))
const runtime = vi.hoisted(() => ({ checkWebSearch: vi.fn() }))

vi.mock('../../../services/preferences/devicePreferencesStorage', () => preferences)
vi.mock('../../../services/ai/webSearchRuntime', () => runtime)

const { WebSearchSection } = await import('./WebSearchSection')

describe('WebSearchSection', () => {
  beforeEach(() => {
    preferences.loadDevicePreferences.mockReset().mockResolvedValue({ webSearch: { engine: 'searxng', host: 'localhost', port: 8888, https: false } })
    preferences.saveDevicePreferences.mockReset()
    runtime.checkWebSearch.mockReset()
  })
  afterEach(cleanup)

  it('shows the saved server and saves what Rust normalizes', async () => {
    render(<WebSearchSection />)
    const host = await screen.findByDisplayValue('localhost')
    expect((screen.getByLabelText('Puerto de SearXNG') as HTMLInputElement).value).toBe('8888')
    const save = screen.getByRole('button', { name: /Guardar/ }) as HTMLButtonElement
    expect(save.disabled).toBe(true)

    preferences.saveDevicePreferences.mockResolvedValueOnce({ webSearch: { engine: 'searxng', host: '192.168.1.20', port: 8080, https: false } })
    fireEvent.change(host, { target: { value: 'http://192.168.1.20:8080/' } })
    fireEvent.click(save)

    await waitFor(() => expect(preferences.saveDevicePreferences).toHaveBeenCalledWith({
      webSearch: { engine: 'searxng', host: 'http://192.168.1.20:8080/', port: 8888, https: false },
    }))
    expect(await screen.findByDisplayValue('192.168.1.20')).toBeTruthy()
    expect((screen.getByLabelText('Puerto de SearXNG') as HTMLInputElement).value).toBe('8080')
    expect(screen.getByText('Guardado. El asistente busca con este SearXNG.')).toBeTruthy()
  })

  it('chooses who searches the web', async () => {
    render(<WebSearchSection />)
    await screen.findByDisplayValue('localhost')
    expect(screen.getByRole('button', { name: 'SearXNG' }).getAttribute('aria-pressed')).toBe('true')

    preferences.saveDevicePreferences.mockResolvedValueOnce({ webSearch: { engine: 'ollama', host: 'localhost', port: 8888, https: false } })
    fireEvent.click(screen.getByRole('button', { name: 'Ollama' }))
    fireEvent.click(screen.getByRole('button', { name: /Guardar/ }))

    await waitFor(() => expect(preferences.saveDevicePreferences).toHaveBeenCalledWith({
      webSearch: { engine: 'ollama', host: 'localhost', port: 8888, https: false },
    }))
    expect(await screen.findByText('Guardado. El asistente busca con Ollama.')).toBeTruthy()
  })

  it('tests the server being edited and says what failed', async () => {
    render(<WebSearchSection />)
    await screen.findByDisplayValue('localhost')
    runtime.checkWebSearch.mockResolvedValueOnce({ ok: true, message: 'SearXNG responde en http://localhost:8888.', results: 7 })
    fireEvent.click(screen.getByRole('button', { name: /Probar SearXNG/ }))
    expect(await screen.findByText('SearXNG responde en http://localhost:8888. Encontró 7 resultados de prueba.')).toBeTruthy()
    expect(runtime.checkWebSearch).toHaveBeenCalledWith({ engine: 'searxng', host: 'localhost', port: 8888, https: false })

    runtime.checkWebSearch.mockResolvedValueOnce({ ok: false, message: 'No se pudo conectar con SearXNG en http://localhost:8888.', results: 0 })
    fireEvent.click(screen.getByRole('button', { name: /Probar SearXNG/ }))
    expect(await screen.findByRole('alert')).toBeTruthy()
  })
})
