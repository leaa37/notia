// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import type { AiPreferences } from '../../../services/preferences/aiSettingsStorage'

const callBackend = vi.fn()
vi.mock('../../../services/transport', () => ({
  callBackend: (...args: unknown[]) => callBackend(...args),
  subscribeBackend: () => Promise.resolve(() => undefined),
}))
vi.mock('../../../services/ai/agentPromptRuntime', () => ({ loadSelectedAgentPromptFileName: () => Promise.resolve('notia.md') }))
// The thread's Markdown renderer (KaTeX) is not what these tests look at.
vi.mock('../../../components/notia/views/chat/ChatMarkdownMessage', () => ({ ChatMarkdownMessage: ({ source }: { source: string }) => <p>{source}</p> }))
vi.mock('../../../components/notia/views/chat/ChatAgentPanel', () => ({ ChatAgentAvatar: () => null }))

import { AiTaskEphemeralChat } from './AiTaskEphemeralChat'
import { setAiTaskChatFocus } from '../services/aiTaskChatFocus'

const LIBRARY = { id: 'lib-1', name: 'gaia', path: 'C:/gaia' }
const PREFERENCES: AiPreferences = { ollamaUrl: 'https://ollama.com', selectedModel: '', thinkingEnabled: true, thinkingLevel: 'medium' }

function focusOn(taskId: string, node: string | null, nodeLabel: string) {
  act(() => setAiTaskChatFocus({ libraryId: 'lib-1', taskId, taskTitle: `Tarea ${taskId}`, node, nodeLabel }))
}

function send(text: string) {
  fireEvent.change(screen.getByRole('textbox', { name: 'Mensaje sobre la tarea' }), { target: { value: text } })
  fireEvent.click(screen.getByRole('button', { name: 'Enviar mensaje' }))
}

describe('AiTaskEphemeralChat', () => {
  beforeEach(() => {
    callBackend.mockReset()
    callBackend.mockImplementation((command: string) => Promise.resolve(command === 'ai_chat_send' ? { answer: 'Listo, se lo pasé al Ejecutor.', dataChanged: true } : undefined))
  })
  afterEach(() => {
    cleanup()
    setAiTaskChatFocus(null)
  })

  it('sends only the task and the tapped node, keeps nothing and starts over with another task', async () => {
    render(<AiTaskEphemeralChat aiPreferences={PREFERENCES} library={LIBRARY} onClose={() => undefined} />)
    expect(screen.getByText('Elegí una tarea')).toBeTruthy()
    expect((screen.getByRole('textbox', { name: 'Mensaje sobre la tarea' }) as HTMLTextAreaElement).disabled).toBe(true)

    focusOn('t1', 's2', 'Paso 2 · Reordenar')
    expect(screen.getByText('Sobre: Paso 2 · Reordenar')).toBeTruthy()
    expect(screen.getByText('Efímero · no se guarda')).toBeTruthy()
    send('En este paso usá la planilla de 2026')
    expect(await screen.findByText('Listo, se lo pasé al Ejecutor.')).toBeTruthy()
    expect(callBackend).toHaveBeenCalledWith('ai_chat_send', {
      payload: expect.objectContaining({
        libraryId: 'lib-1',
        mode: 'ai-task',
        aiTask: { taskId: 't1', node: 's2' },
        chat: { kind: 'transient', messages: [] },
      }),
    })

    // The next message carries the conversation and the part tapped now.
    focusOn('t1', 'plan', 'Plan')
    send('¿Y el plan?')
    await waitFor(() => expect(callBackend).toHaveBeenLastCalledWith('ai_chat_send', {
      payload: expect.objectContaining({
        aiTask: { taskId: 't1', node: 'plan' },
        chat: { kind: 'transient', messages: [{ role: 'user', content: 'En este paso usá la planilla de 2026' }, { role: 'assistant', content: 'Listo, se lo pasé al Ejecutor.' }] },
      }),
    }))

    // Another task: the conversation starts over.
    focusOn('t2', null, 'Toda la tarea')
    expect(screen.queryByText('Listo, se lo pasé al Ejecutor.')).toBeNull()
    expect(screen.getByText('Preguntá o corregí la tarea')).toBeTruthy()
  })

  it('keeps the turn running on another tab and the task when the view lets go of it', async () => {
    let finish: (value: unknown) => void = () => undefined
    callBackend.mockImplementation((command: string) => command === 'ai_chat_send'
      ? new Promise((resolve) => { finish = resolve })
      : Promise.resolve(undefined))
    const view = render(<AiTaskEphemeralChat aiPreferences={PREFERENCES} library={LIBRARY} onClose={() => undefined} />)
    focusOn('t1', null, 'Toda la tarea')
    send('¿Qué hiciste en el paso 2?')
    await waitFor(() => expect(callBackend).toHaveBeenCalledWith('ai_chat_send', expect.anything()))

    // Another tab: the chat is hidden and the tasks view lets go of the task.
    view.rerender(<AiTaskEphemeralChat aiPreferences={PREFERENCES} library={LIBRARY} onClose={() => undefined} hidden />)
    act(() => setAiTaskChatFocus(null))
    await act(async () => finish({ answer: 'Moví tres tarjetas.', dataChanged: false }))

    view.rerender(<AiTaskEphemeralChat aiPreferences={PREFERENCES} library={LIBRARY} onClose={() => undefined} />)
    expect(await screen.findByText('Moví tres tarjetas.')).toBeTruthy()
    expect(screen.getByText('Tarea t1')).toBeTruthy()
    expect(callBackend).not.toHaveBeenCalledWith('ai_chat_cancel', expect.anything())
  })
})
