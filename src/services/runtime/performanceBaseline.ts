import { getRuntimeDevice } from '../../utils/platform/getRuntimeDevice'
import { notiaLog, redactDiagnosticData, redactDiagnosticText } from './notiaLogger'

const PERFORMANCE_BASELINE_STORAGE_KEY = 'notia.perfBaseline.enabled'
const PERFORMANCE_BASELINE_MAX_ENTRIES = 400
const PERFORMANCE_SAFE_META_KEY = /^(?:phase|stage|status|operation|source|viewKind|device|isAndroid|nodeCount|entryCount|fileCount|loadedFileCount|descriptorCount|filesLoaded|edgeCount|sourceCount|nodeTreeSize|durationMs|revision|pageCount|batchSize|batchCount|queueDepth|renderCount|actualDurationMs|baseDurationMs|commitDurationMs|memoryUsedBytes|memoryDeltaBytes)$/

export type NotiaPerformanceMeasurementStatus = 'success' | 'error' | 'canceled'

export interface NotiaPerformanceMeasurementEntry {
  id: number
  name: string
  device: string
  startedAtMs: number
  endedAtMs: number
  durationMs: number
  status: NotiaPerformanceMeasurementStatus
  meta?: Record<string, unknown>
  errorMessage?: string
}

export interface NotiaPerformanceMeasurementController {
  success: (meta?: Record<string, unknown>) => void
  error: (error: unknown, meta?: Record<string, unknown>) => void
  cancel: (meta?: Record<string, unknown>) => void
}

interface NotiaPerformanceBaselineApi {
  getEntries: () => NotiaPerformanceMeasurementEntry[]
  clearEntries: () => void
  setEnabled: (enabled: boolean) => void
  isEnabled: () => boolean
}

declare global {
  interface Window {
    __NOTIA_PERF_BASELINE__?: NotiaPerformanceMeasurementEntry[]
    __NOTIA_PERF_BASELINE_API__?: NotiaPerformanceBaselineApi
  }
}

let nextMeasurementId = 1

function canUsePerformanceApi(): boolean {
  return typeof window !== 'undefined' && typeof performance !== 'undefined'
}

function roundMilliseconds(value: number): number {
  return Math.round(value * 100) / 100
}

function readBooleanStorageValue(key: string, fallback: boolean): boolean {
  if (typeof window === 'undefined') {
    return fallback
  }

  try {
    const storedValue = window.localStorage.getItem(key)
    if (storedValue === '1' || storedValue === 'true') {
      return true
    }
    if (storedValue === '0' || storedValue === 'false') {
      return false
    }
  } catch {
    return fallback
  }

  return fallback
}

function writeBooleanStorageValue(key: string, enabled: boolean): void {
  if (typeof window === 'undefined') {
    return
  }

  try {
    window.localStorage.setItem(key, enabled ? '1' : '0')
  } catch {
    // Ignore storage failures in private browsing / restricted contexts.
  }
}

export function isPerformanceBaselineEnabled(): boolean {
  return readBooleanStorageValue(PERFORMANCE_BASELINE_STORAGE_KEY, true)
}

function getStoredEntries(): NotiaPerformanceMeasurementEntry[] {
  if (typeof window === 'undefined') {
    return []
  }

  if (!Array.isArray(window.__NOTIA_PERF_BASELINE__)) {
    window.__NOTIA_PERF_BASELINE__ = []
  }

  return window.__NOTIA_PERF_BASELINE__
}

function buildConsoleSummary(entry: NotiaPerformanceMeasurementEntry): string {
  const roundedDuration = entry.durationMs.toFixed(2)
  return `[notia:perf] ${entry.name} ${entry.status} ${roundedDuration}ms`
}

function normalizeErrorMessage(error: unknown): string | undefined {
  if (error instanceof Error && error.message.trim()) {
    return error.message.trim()
  }

  if (typeof error === 'string' && error.trim()) {
    return error.trim()
  }

  return undefined
}

function normalizeMeta(meta: Record<string, unknown> | undefined): Record<string, unknown> | undefined {
  if (!meta) {
    return undefined
  }

  const entries = Object.entries(meta).filter(([, value]) => value !== undefined)
  return entries.length > 0 ? Object.fromEntries(entries) : undefined
}

function normalizePerformanceMeta(meta: Record<string, unknown> | undefined): Record<string, unknown> | undefined {
  if (!meta) {
    return undefined
  }

  // Keep only aggregate values and categories. Paths, identifiers, queries
  // and file contents must never enter the baseline, including relative paths.
  const safeEntries = Object.entries(meta).filter(([key, value]) => (
    value !== undefined && PERFORMANCE_SAFE_META_KEY.test(key)
  ))
  return safeEntries.length > 0 ? Object.fromEntries(safeEntries) : undefined
}

/** A measurement this slow reaches the backend's log (Diagnóstico). */
export const SLOW_MEASUREMENT_MS = 800
/** A main-thread task this long froze the interface: it is logged too. */
export const LONG_TASK_MS = 300

/** Sends a line to the backend's log, which «Exportar diagnóstico» saves. */
function logSlowToHost(module: string, message: string, data: string): void {
  if (typeof window === 'undefined') return
  import('../window/windowRuntime')
    .then(({ logToHost }) => logToHost({ level: 'warn', module, message, data }))
    .catch(() => undefined)
}

let longTasksWatched = false

/**
 * Logs the tasks that hold the main thread for {@link LONG_TASK_MS} or more
 * (the interface does not answer meanwhile), where the WebView reports
 * them (Chromium on Android and WebView2 on Windows).
 */
export function watchLongTasks(): void {
  if (longTasksWatched || typeof PerformanceObserver === 'undefined') return
  if (!PerformanceObserver.supportedEntryTypes?.includes('longtask')) return
  longTasksWatched = true
  try {
    new PerformanceObserver((list) => {
      for (const task of list.getEntries()) {
        if (task.duration >= LONG_TASK_MS) {
          logSlowToHost('longtask', 'main thread blocked', `durationMs=${Math.round(task.duration)} device=${resolveRuntimeDeviceSafe()}`)
        }
      }
    }).observe({ type: 'longtask', buffered: true })
  } catch {
    longTasksWatched = false
  }
}

function recordEntry(entry: NotiaPerformanceMeasurementEntry): void {
  if (!isPerformanceBaselineEnabled()) {
    return
  }
  if (entry.durationMs >= SLOW_MEASUREMENT_MS && entry.status !== 'error') {
    logSlowToHost('slow', redactDiagnosticText(entry.name), `durationMs=${Math.round(entry.durationMs)} device=${entry.device}`)
  }

  const entries = getStoredEntries()
  entries.push(entry)

  if (entries.length > PERFORMANCE_BASELINE_MAX_ENTRIES) {
    entries.splice(0, entries.length - PERFORMANCE_BASELINE_MAX_ENTRIES)
  }

  if (entry.status === 'error') console.error(buildConsoleSummary(entry))

  if (entry.status === 'error') {
    const data: Record<string, unknown> = {
      durationMs: entry.durationMs,
      status: entry.status,
      device: entry.device,
    }
    if (entry.meta) Object.assign(data, redactDiagnosticData(entry.meta))
    if (entry.errorMessage) {
      data.errorMessage = redactDiagnosticText(entry.errorMessage)
    }
    notiaLog('perf', entry.name, data, 'error')
  }
}

function ensurePerformanceBaselineApi(): void {
  if (typeof window === 'undefined' || window.__NOTIA_PERF_BASELINE_API__) {
    return
  }

  window.__NOTIA_PERF_BASELINE_API__ = {
    getEntries: () => [...getStoredEntries()],
    clearEntries: () => {
      getStoredEntries().splice(0)
    },
    setEnabled: (enabled: boolean) => {
      writeBooleanStorageValue(PERFORMANCE_BASELINE_STORAGE_KEY, enabled)
    },
    isEnabled: () => isPerformanceBaselineEnabled(),
  }
}

function resolveRuntimeDeviceSafe(): string {
  try {
    return getRuntimeDevice()
  } catch {
    return 'Unknown'
  }
}

export function startPerformanceMeasurement(
  name: string,
  meta?: Record<string, unknown>,
): NotiaPerformanceMeasurementController {
  if (!canUsePerformanceApi()) {
    return {
      success: () => {},
      error: () => {},
      cancel: () => {},
    }
  }

  ensurePerformanceBaselineApi()

  const measurementId = nextMeasurementId
  nextMeasurementId += 1

  const startedAt = performance.now()
  const memoryBeforeBytes = readHeapUsageBytes()
  let finished = false

  const finish = (
    status: NotiaPerformanceMeasurementStatus,
    nextMeta?: Record<string, unknown>,
    error?: unknown,
  ) => {
    if (finished) {
      return
    }

    finished = true
    const endedAt = performance.now()
    const startedAtMs = performance.timeOrigin + startedAt
    const endedAtMs = performance.timeOrigin + endedAt
    const memoryAfterBytes = readHeapUsageBytes()

    const normalizedMeta = normalizePerformanceMeta(normalizeMeta({
      ...meta,
      ...nextMeta,
      memoryUsedBytes: memoryAfterBytes,
      memoryDeltaBytes: memoryBeforeBytes !== undefined && memoryAfterBytes !== undefined
        ? memoryAfterBytes - memoryBeforeBytes
        : undefined,
    }))
    const normalizedErrorMessage = normalizeErrorMessage(error)
    recordEntry({
      id: measurementId,
      name,
      device: resolveRuntimeDeviceSafe(),
      startedAtMs: roundMilliseconds(startedAtMs),
      endedAtMs: roundMilliseconds(endedAtMs),
      durationMs: roundMilliseconds(endedAt - startedAt),
      status,
      meta: normalizedMeta ? redactDiagnosticData(normalizedMeta) : undefined,
      errorMessage: normalizedErrorMessage ? redactDiagnosticText(normalizedErrorMessage) : undefined,
    })
  }

  return {
    success: (nextMeta) => finish('success', nextMeta),
    error: (error, nextMeta) => finish('error', nextMeta, error),
    cancel: (nextMeta) => finish('canceled', nextMeta),
  }
}

function readHeapUsageBytes(): number | undefined {
  if (typeof performance === 'undefined') return undefined
  const memory = (performance as Performance & {
    memory?: { usedJSHeapSize?: number }
  }).memory
  return typeof memory?.usedJSHeapSize === 'number' ? memory.usedJSHeapSize : undefined
}

export function recordPerformanceSample(
  name: string,
  durationMs: number,
  meta?: Record<string, unknown>,
): void {
  if (!canUsePerformanceApi() || !Number.isFinite(durationMs) || durationMs < 0) {
    return
  }

  ensurePerformanceBaselineApi()
  const now = performance.now()
  const startedAt = Math.max(0, now - durationMs)
  recordEntry({
    id: nextMeasurementId++,
    name,
    device: resolveRuntimeDeviceSafe(),
    startedAtMs: roundMilliseconds(performance.timeOrigin + startedAt),
    endedAtMs: roundMilliseconds(performance.timeOrigin + now),
    durationMs: roundMilliseconds(durationMs),
    status: 'success',
    meta: normalizePerformanceMeta(normalizeMeta(meta)),
  })
}

export async function measurePerformanceAsync<T>(
  name: string,
  task: () => Promise<T>,
  meta?: Record<string, unknown>,
): Promise<T> {
  const measurement = startPerformanceMeasurement(name, meta)

  try {
    const result = await task()
    measurement.success()
    return result
  } catch (error) {
    measurement.error(error)
    throw error
  }
}

export function measurePerformanceSync<T>(
  name: string,
  task: () => T,
  meta?: Record<string, unknown>,
): T {
  const measurement = startPerformanceMeasurement(name, meta)

  try {
    const result = task()
    measurement.success()
    return result
  } catch (error) {
    measurement.error(error)
    throw error
  }
}

ensurePerformanceBaselineApi()
