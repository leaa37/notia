import { beforeEach, describe, expect, it } from 'vitest'

import {
  getSessionAiKeys,
  loadAiPreferences,
  requestAiKeyClear,
  resolveAiPreferencesForTransport,
  saveAiPreferences,
  takeAiKeyClears,
  withoutAiKeys,
} from './aiSettingsStorage'

const values = new Map<string, string>()

beforeEach(() => {
  values.clear()
  Object.defineProperty(globalThis, 'window', {
    configurable: true,
    value: {
      localStorage: {
        getItem: (key: string) => values.get(key) ?? null,
        setItem: (key: string, value: string) => values.set(key, value),
        removeItem: (key: string) => values.delete(key),
      },
    },
  })
})

// The backend normalizes the preferences (`backend-core::library_config`,
// `backend-core::ai_settings`); this storage only caches them on the device.
describe('aiSettingsStorage', () => {
  const preferences = { ollamaUrl: 'https://ollama.com', selectedModel: 'qwen3', opencodeModel: 'glm-5.3', thinkingEnabled: true, thinkingLevel: 'medium' } as const

  it('starts from the defaults when nothing is stored', () => {
    expect(loadAiPreferences()).toMatchObject({
      ollamaUrl: 'https://ollama.com', selectedModel: '', opencodeModel: '', automaticTasks: false,
      thinkingEnabled: true, thinkingLevel: 'medium',
    })
    // Nobody chose a provider: Rust takes the library's, or Ollama.
    for (const key of ['provider', 'apiKey', 'opencodeApiKey']) expect(loadAiPreferences()).not.toHaveProperty(key)
  })

  it.each(['apiKey', 'opencodeApiKey'] as const)('keeps %s out of localStorage while exposing it only to transport resolution', (field) => {
    saveAiPreferences({ ...preferences, [field]: 'fixture-credential' })

    expect(values.get('notia:ai-settings:v1')).not.toContain('fixture-credential')
    expect(loadAiPreferences()).toMatchObject({ selectedModel: 'qwen3', opencodeModel: 'glm-5.3' })
    expect(loadAiPreferences()).not.toHaveProperty(field)
    expect(getSessionAiKeys()).toEqual({ apiKey: '', opencodeApiKey: '', [field]: 'fixture-credential' })
    expect(resolveAiPreferencesForTransport({ ...preferences, [field]: '' })[field]).toBe('fixture-credential')

    saveAiPreferences({ ...preferences, [field]: '' })
    expect(getSessionAiKeys()).toEqual({ apiKey: '', opencodeApiKey: '' })
  })

  it('drops the credentials older versions stored on the device and keeps the rest', () => {
    values.set('notia:ai-settings:v1', JSON.stringify({
      ollamaUrl: 'http://localhost:11434',
      apiKey: 'legacy-credential',
      selectedModel: 'qwen3',
      opencodeApiKey: 'stored-credential',
      opencodeModel: 'kimi-k3',
    }))

    const loaded = loadAiPreferences()
    expect(loaded).toMatchObject({ ollamaUrl: 'http://localhost:11434', selectedModel: 'qwen3', opencodeModel: 'kimi-k3' })
    for (const key of ['apiKey', 'opencodeApiKey']) expect(loaded).not.toHaveProperty(key)
    const stored = values.get('notia:ai-settings:v1') ?? ''
    expect(stored).not.toContain('legacy-credential')
    expect(stored).not.toContain('stored-credential')
  })

  // Settings → IA picks the first model of the list with the preferences
  // of Redux, which never carry the key: that must not erase the key just
  // typed (it did, so the key was lost when the window closed).
  it('keeps the session credential when preferences without it are saved', () => {
    saveAiPreferences({ ...preferences, apiKey: 'ollama-key', opencodeApiKey: 'typed-key' })
    saveAiPreferences({ ...withoutAiKeys({ ...preferences, opencodeApiKey: 'typed-key' }), opencodeModel: 'kimi-k3' })
    expect(getSessionAiKeys()).toEqual({ apiKey: 'ollama-key', opencodeApiKey: 'typed-key' })
    expect(withoutAiKeys({ ...preferences, opencodeApiKey: 'typed-key' })).not.toHaveProperty('opencodeApiKey')
    // Only an explicit empty key (the person emptied the field, or a library without one) erases it, and only that one.
    saveAiPreferences({ ...preferences, opencodeApiKey: '' })
    expect(getSessionAiKeys()).toEqual({ apiKey: 'ollama-key', opencodeApiKey: '' })
    saveAiPreferences({ ...preferences, apiKey: '' })
    expect(getSessionAiKeys()).toEqual({ apiKey: '', opencodeApiKey: '' })
  })

  it('asks to erase the stored credential only once, when the settings request it', () => {
    expect(takeAiKeyClears()).toEqual({})
    requestAiKeyClear('apiKey')
    expect(takeAiKeyClears()).toEqual({ clearApiKey: true })
    requestAiKeyClear('opencodeApiKey')
    expect(takeAiKeyClears()).toEqual({ clearOpencodeApiKey: true })
    expect(takeAiKeyClears()).toEqual({})
  })
})
