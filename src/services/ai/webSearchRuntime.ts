import { callBackend } from '../transport'
import type { WebSearchSettings } from '../preferences/devicePreferencesStorage'

/** What «Probar conexión» found on the SearXNG server. */
export interface WebSearchCheck {
  ok: boolean
  message: string
  results: number
}

/**
 * Asks Rust to search on the SearXNG server of `settings` (the ones being
 * edited; none checks the saved ones). Rust normalizes the host and the port.
 */
export function checkWebSearch(settings?: WebSearchSettings): Promise<WebSearchCheck> {
  return callBackend<WebSearchCheck>('web_search_check', { payload: settings ? { settings } : {} })
}
