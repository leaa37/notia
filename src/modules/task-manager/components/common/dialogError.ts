/** The backend's reason, or what the dialog was doing. */
export function dialogErrorMessage(error: unknown, fallback: string): string {
  return error instanceof Error && error.message.trim() ? error.message : fallback
}
