import { callBackend } from '../transport'

/** How this device shares its location (Rust decides, `device_location.rs`). */
export type LocationSharingState = 'unavailable' | 'off' | 'needsPermission' | 'needsAllTheTime' | 'needsKeepRunning' | 'sharing'

export interface LocationSharingView {
  state: LocationSharingState
  enabled: boolean
  message: string
  /** When the last fix reached the host (ms). */
  lastSent?: number
  lastError?: string
  /** Android lets the location «todo el tiempo» only from its own page. */
  canAllowAlways: boolean
}

export interface DeviceFix {
  latitude: number
  longitude: number
  /** Radius in meters. */
  accuracy?: number
  at: number
  mapUrl: string
}

export interface DeviceLocation {
  deviceId: string
  name: string
  receivedAt: number
  last: DeviceFix
  /** Earlier fixes, newest first. */
  history: DeviceFix[]
}

export function fetchLocationSharing(): Promise<LocationSharingView> {
  return callBackend<LocationSharingView>('location_sharing_status')
}

/** Turns the sharing on (Android asks for the permission) or off. */
export function setLocationSharing(enabled: boolean): Promise<LocationSharingView> {
  return callBackend<LocationSharingView>('location_sharing_set', { enabled })
}

/** Opens the page where Android offers «Permitir todo el tiempo». */
export function allowLocationAlways(): Promise<LocationSharingView> {
  return callBackend<LocationSharingView>('location_sharing_allow_always')
}

export function sendLocationNow(): Promise<LocationSharingView> {
  return callBackend<LocationSharingView>('location_sharing_send_now')
}

/** The devices that shared their location with this computer. */
export function fetchDeviceLocations(): Promise<DeviceLocation[]> {
  return callBackend<DeviceLocation[]>('device_locations')
}

/** What the computer shows after asking its phones for their location. */
export interface LocationRequestView {
  devices: DeviceLocation[]
  message: string
}

/**
 * Asks the phones that share for a fix now; Rust answers once they did, or
 * after waiting up to 45 seconds (a write: no read timeout).
 */
export function requestDeviceLocations(): Promise<LocationRequestView> {
  return callBackend<LocationRequestView>('device_location_request')
}

export function forgetDeviceLocation(deviceId: string): Promise<DeviceLocation[]> {
  return callBackend<DeviceLocation[]>('device_location_forget', { deviceId })
}
