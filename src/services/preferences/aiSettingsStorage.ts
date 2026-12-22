const AI_SETTINGS_STORAGE_KEY = 'notia:ai-settings:v1'
const DEFAULT_OLLAMA_API_URL = 'https://ollama.com'

/*
 * AI preferences of the interface: Ollama, by default, and OpenCode Go. Each
 * library stores its own in its configuration, which the backend normalizes
 * (`library_config.rs`); this module keeps the last ones used on this device
 * as the starting point of a library without them, and holds the credentials
 * only in memory.
 */

// localStorage keeps only non-secret preferences. The keys are held in
// memory here and the library config synchronizer persists them for the
// active library. Native adapters receive them only when a request is sent.

export type AiProvider = 'ollama' | 'opencode'

/** The credential of each provider. */
export interface AiSessionKeys {
  apiKey: string
  opencodeApiKey: string
}

export type AiKeyField = keyof AiSessionKeys

const NO_KEYS: AiSessionKeys = { apiKey: '', opencodeApiKey: '' }
const KEY_FIELDS: AiKeyField[] = ['apiKey', 'opencodeApiKey']

// Replaced, never mutated: `useSyncExternalStore` compares snapshots.
let sessionKeys: AiSessionKeys = NO_KEYS
const sessionKeyListeners = new Set<() => void>()

export type AiProgressMode = 'minimal' | 'standard' | 'detailed' | 'off'

/*
 * The keys (`apiKey`, `opencodeApiKey`) travel only at the boundaries: the
 * settings field, the library configuration, the native transport. Redux and
 * localStorage never carry them; without the property, saving the
 * preferences keeps the session credential.
 */
export interface AiPreferences {
  /** Who answers; Ollama without a choice. */
  provider?: AiProvider
  ollamaUrl: string
  apiKey?: string
  selectedModel: string
  /** Ollama model that reads the images; empty sends them to `selectedModel`. */
  imageModel?: string
  opencodeApiKey?: string
  opencodeModel?: string
  /** Model of the calls with images; empty uses `opencodeModel`. */
  opencodeImageModel?: string
  /** Model of the routing call of each turn; empty uses `opencodeModel`. */
  opencodeRoutingModel?: string
  /** Modules whose records the assistant saves without asking (`salud`, `gimnasio`, `rutina`). */
  autoConfirmAreas?: string[]
  /** Whether a large request of a chat may become an AI task by itself. */
  automaticTasks?: boolean
  /** Other operations that run without asking for confirmation; Rust keeps only real ones. */
  skipConfirmation?: string[]
  thinkingEnabled: boolean
  thinkingLevel: AiThinkingLevel
  progressMode?: AiProgressMode
  showPlan?: boolean
  showReasoningSummary?: boolean
  editProgressMessage?: boolean
}

export type AiThinkingLevel = 'low' | 'medium' | 'high'

// Without `provider`: Rust tells a choice from the default (Ollama).
const DEFAULT_AI_PREFERENCES: AiPreferences = {
  ollamaUrl: DEFAULT_OLLAMA_API_URL,
  selectedModel: '',
  imageModel: '',
  opencodeModel: '',
  opencodeImageModel: '',
  opencodeRoutingModel: '',
  autoConfirmAreas: [],
  automaticTasks: false,
  skipConfirmation: [],
  thinkingEnabled: true,
  thinkingLevel: 'medium',
  progressMode: 'minimal',
  showPlan: true,
  showReasoningSummary: true,
  editProgressMessage: true,
}

/** The preferences without the credentials, as Redux and localStorage keep them. */
export function withoutAiKeys<T extends Partial<AiPreferences>>(value: T): Omit<T, AiKeyField> {
  const rest: T = { ...value }
  KEY_FIELDS.forEach((field) => { delete rest[field] })
  return rest
}

/** Stored preferences of this device, without the credentials. */
export function loadAiPreferences(): AiPreferences {
  try {
    const rawValue = window.localStorage.getItem(AI_SETTINGS_STORAGE_KEY)
    const stored = rawValue ? JSON.parse(rawValue) as Partial<AiPreferences> | null : null
    if (!stored || typeof stored !== 'object') return { ...DEFAULT_AI_PREFERENCES }
    const preferences = withoutAiKeys({ ...DEFAULT_AI_PREFERENCES, ...stored })
    if (KEY_FIELDS.some((field) => stored[field])) {
      // Older versions stored the credential; it must not stay on disk.
      window.localStorage.setItem(AI_SETTINGS_STORAGE_KEY, JSON.stringify(preferences))
    }
    return preferences
  } catch {
    return { ...DEFAULT_AI_PREFERENCES }
  }
}

/**
 * Stores the preferences of this device. A session credential changes only
 * when `value` carries it (an empty one erases it): preferences taken from
 * Redux, without them, keep the credentials typed in the settings.
 */
export function saveAiPreferences(value: AiPreferences): void {
  const next: AiSessionKeys = { apiKey: value.apiKey ?? sessionKeys.apiKey, opencodeApiKey: value.opencodeApiKey ?? sessionKeys.opencodeApiKey }
  if (KEY_FIELDS.some((field) => next[field] !== sessionKeys[field])) {
    sessionKeys = next
    sessionKeyListeners.forEach((listener) => listener())
  }
  window.localStorage.setItem(AI_SETTINGS_STORAGE_KEY, JSON.stringify(withoutAiKeys(value)))
}

/*
 * An empty credential sent with the library configuration does not erase
 * the stored one (Rust keeps it). The settings ask for it explicitly when
 * the person empties the field; the next configuration write carries it.
 */
const aiKeyClears = new Set<AiKeyField>()

export function requestAiKeyClear(field: AiKeyField): void {
  aiKeyClears.add(field)
}

/** The markers that erase stored credentials on the next write; asking resets them. */
export function takeAiKeyClears(): { clearApiKey?: true, clearOpencodeApiKey?: true } {
  const markers = {
    ...(aiKeyClears.has('apiKey') ? { clearApiKey: true as const } : {}),
    ...(aiKeyClears.has('opencodeApiKey') ? { clearOpencodeApiKey: true as const } : {}),
  }
  aiKeyClears.clear()
  return markers
}

export function getSessionAiKeys(): AiSessionKeys {
  return sessionKeys
}

/** Notifies when a session credential changes; for `useSyncExternalStore`. */
export function subscribeSessionAiKeys(listener: () => void): () => void {
  sessionKeyListeners.add(listener)
  return () => {
    sessionKeyListeners.delete(listener)
  }
}

/** Adds the session credentials only at the native transport boundary. */
export function resolveAiPreferencesForTransport(value: AiPreferences): AiPreferences {
  return {
    ...value,
    apiKey: value.apiKey || sessionKeys.apiKey,
    opencodeApiKey: value.opencodeApiKey || sessionKeys.opencodeApiKey,
  }
}

export function getDefaultOllamaApiUrl(): string {
  return DEFAULT_OLLAMA_API_URL
}
