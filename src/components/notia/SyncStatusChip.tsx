import { memo, useEffect, useState } from 'react'
import { CloudOff, RefreshCw, TriangleAlert, Cloud, Loader } from 'lucide-react'
import { subscribeBackend } from '../../services/transport'
import {
  CLIENT_STATUS_EVENT,
  fetchClientStatus,
  type ClientStatus,
  type ClientStatusKind,
} from '../../services/connection/connectionRuntime'

const ICONS: Record<ClientStatusKind, typeof Cloud> = {
  connected: Cloud,
  syncing: RefreshCw,
  connecting: Loader,
  failed: TriangleAlert,
  offline: CloudOff,
}

/**
 * State of this device's sync with its host, in the rail: the same words as
 * the Android notification, so a failure (a revoked folder, the session to
 * sign in again) is seen in the app too. Touching it opens Settings, where
 * the sync can be retried. Nothing shows on a host.
 */
function SyncStatusChipComponent({ onOpen }: { onOpen: () => void }) {
  const [status, setStatus] = useState<ClientStatus | null>(null)

  useEffect(() => {
    let active = true
    let stop: (() => void) | undefined
    fetchClientStatus()
      .then((current) => {
        if (active) setStatus(current)
      })
      .catch(() => undefined)
    void subscribeBackend<ClientStatus | null>(CLIENT_STATUS_EVENT, (next) => setStatus(next ?? null)).then((unsubscribe) => {
      if (active) stop = unsubscribe
      else unsubscribe()
    })
    return () => {
      active = false
      stop?.()
    }
  }, [])

  if (!status) return null
  const Icon = ICONS[status.kind] ?? Cloud
  const label = `${status.title}. ${status.text}`
  return (
    <button
      type="button"
      className="notia-rail-button notia-sync-chip"
      data-kind={status.kind}
      aria-label={label}
      data-tip={status.title}
      onClick={onOpen}
    >
      <Icon size={18} strokeWidth={1.75} aria-hidden="true" />
    </button>
  )
}

export const SyncStatusChip = memo(SyncStatusChipComponent)
SyncStatusChip.displayName = 'SyncStatusChip'
