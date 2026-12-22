import { callBackend } from '../transport'
import type { ColdPassEntry, ColdPassEntryView } from '../../types/coldpass'
import type { ColdPassGeneratedPassword, ColdPassPasswordOptions, ColdPassPasswordRating } from './passwordGenerator'

/** Unlocked vault as rendered by the UI. The vault key stays in the backend. */
export interface ColdPassSessionData {
  entries: ColdPassEntryView[]
}

/** CSV parsed by the backend and waiting for the Owner's password. */
export interface ColdPassImportPreview {
  sourceFileName: string
  importedCount: number
  skippedRowCount: number
}

/** Whether the library has a vault and whether it still uses its old passkey. */
export interface ColdPassStatus {
  exists: boolean
  needsLegacyPasskey: boolean
}

/** Whether this device can unlock ColdPass with a fingerprint. */
export type ColdPassBiometricAvailability = 'available' | 'not-enrolled' | 'unsupported'

export interface ColdPassBiometricStatus {
  availability: ColdPassBiometricAvailability
  /** The fingerprint opens this library's vault on this device. */
  enabled: boolean
}

/** A ColdPass failure with the backend's error code (`cancelled`, `forbidden`…). */
export class ColdPassError extends Error {
  readonly code: string | null

  constructor(message: string, code: string | null) {
    super(message)
    this.name = 'ColdPassError'
    this.code = code
  }
}

/** The person closed the fingerprint prompt: nothing to report. */
export function isColdPassCancellation(error: unknown): boolean {
  return error instanceof ColdPassError && error.code === 'cancelled'
}

async function invokeColdPass<T>(command: string, payload: Record<string, unknown>): Promise<T> {
  try {
    return await callBackend<T>(command, { payload })
  } catch (error) {
    if (error instanceof Error) throw error
    const failure = error && typeof error === 'object' ? error as { message?: unknown; code?: unknown } : {}
    const message = typeof failure.message === 'string'
      ? failure.message
      : 'No se pudo completar la operación de ColdPass.'
    throw new ColdPassError(message, typeof failure.code === 'string' ? failure.code : null)
  }
}

/**
 * Opens the vault with the Owner's password. `legacyPasskey` is the passkey
 * of a vault from before, asked once to move it to the Owner's key.
 */
export async function unlockColdPassSession(
  libraryId: string,
  password: string,
  legacyPasskey?: string,
): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_unlock', {
    libraryId,
    password,
    ...(legacyPasskey ? { legacyPasskey } : {}),
  })
}

/** The unlocked vault read again if another device changed it (sync). */
export async function refreshColdPassSession(libraryId: string): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_refresh', { libraryId })
}

/** Opens the vault with this device's fingerprint (Android). */
export async function unlockColdPassWithBiometric(libraryId: string): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_unlock_biometric', { libraryId })
}

export async function getColdPassBiometricStatus(libraryId: string): Promise<ColdPassBiometricStatus> {
  return invokeColdPass<ColdPassBiometricStatus>('coldpass_biometric_status', { libraryId })
}

/** Turns the fingerprint on with the vault open; asks for the finger. */
export async function enableColdPassBiometric(libraryId: string, password: string): Promise<ColdPassBiometricStatus> {
  return invokeColdPass<ColdPassBiometricStatus>('coldpass_enable_biometric', { libraryId, password })
}

export async function disableColdPassBiometric(libraryId: string): Promise<ColdPassBiometricStatus> {
  return invokeColdPass<ColdPassBiometricStatus>('coldpass_disable_biometric', { libraryId })
}

export async function lockColdPassSession(libraryId: string): Promise<void> {
  await invokeColdPass('coldpass_lock', { libraryId })
}

/** Adds a credential, or edits `entryId` keeping its password history. */
export async function saveColdPassEntry(
  libraryId: string,
  entry: ColdPassEntry,
  entryId?: string,
): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_save_entry', {
    libraryId,
    entry,
    ...(entryId ? { entryId } : {}),
  })
}

export async function deleteColdPassEntry(
  libraryId: string,
  entryId: string,
  password: string,
): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_delete_entry', { libraryId, entryId, password })
}

/** Opens the native picker in the backend; `null` when cancelled. */
export async function pickColdPassCsvImport(libraryId: string): Promise<ColdPassImportPreview | null> {
  return invokeColdPass<ColdPassImportPreview | null>('coldpass_pick_csv_import', { libraryId })
}

export async function confirmColdPassImport(libraryId: string, password: string): Promise<ColdPassSessionData> {
  return invokeColdPass<ColdPassSessionData>('coldpass_confirm_import', { libraryId, password })
}

export async function getColdPassStatus(libraryId: string): Promise<ColdPassStatus> {
  return invokeColdPass<ColdPassStatus>('coldpass_status', { libraryId })
}

/** A random password generated by the backend and its brute-force estimate. */
export async function generateColdPassPassword(
  options: ColdPassPasswordOptions,
): Promise<ColdPassGeneratedPassword> {
  return invokeColdPass<ColdPassGeneratedPassword>('coldpass_generate_password', { options })
}

/**
 * Rates the password being typed; the name, site and user are the words it
 * should not be made of.
 */
export async function rateColdPassPassword(fields: {
  password: string
  name: string
  website: string
  username: string
}): Promise<ColdPassPasswordRating> {
  return invokeColdPass<ColdPassPasswordRating>('coldpass_rate_password', fields)
}

/**
 * Copies a secret to the clipboard of this device. The backend clears it
 * after `clearsAfterSeconds` if nothing else was copied; `null` means this
 * device cannot, and the text was copied without the automatic clearing.
 */
export async function copyColdPassSecret(text: string): Promise<{ clearsAfterSeconds: number } | null> {
  try {
    return await callBackend<{ clearsAfterSeconds: number }>('coldpass_copy_secret', { payload: { text } })
  } catch {
    await navigator.clipboard.writeText(text)
    return null
  }
}
