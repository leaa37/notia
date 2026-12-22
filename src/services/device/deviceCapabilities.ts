import { useEffect, useState } from 'react'
import { callBackend } from '../transport'

/** What the backend's device offers (`device_capabilities.rs`). */
export interface DeviceCapabilities {
  platform: string
  telegram: boolean
  whatsapp: boolean
  webhook: boolean
  backups: boolean
  publication: boolean
  terminal: boolean
  browser: boolean
  scripts: boolean
  meetingFinalPass: boolean
}

let cached: Promise<DeviceCapabilities> | null = null

export function fetchDeviceCapabilities(): Promise<DeviceCapabilities> {
  cached ??= callBackend<DeviceCapabilities>('device_capabilities').catch((error: unknown) => {
    cached = null
    throw error
  })
  return cached
}

/** The device's capabilities, `null` until the backend answers. */
export function useDeviceCapabilities(): DeviceCapabilities | null {
  const [capabilities, setCapabilities] = useState<DeviceCapabilities | null>(null)
  useEffect(() => {
    let active = true
    fetchDeviceCapabilities()
      .then((value) => {
        if (active) setCapabilities(value)
      })
      .catch(() => undefined)
    return () => {
      active = false
    }
  }, [])
  return capabilities
}
