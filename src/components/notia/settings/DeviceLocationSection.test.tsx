// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

const callBackend = vi.fn()
let platform = 'android'
vi.mock('../../../services/transport', () => ({
  backendPlatform: () => platform,
  callBackend: (command: string, args?: unknown) => callBackend(command, args),
}))

import { DeviceLocationSection } from './DeviceLocationSection'

const off = { state: 'off', enabled: false, message: 'Tu computadora no recibe la ubicación de este dispositivo.', canAllowAlways: false }
const whileOpen = {
  state: 'needsAllTheTime',
  enabled: true,
  message: 'Se comparte solo con Notia abierto. Para que siga con la app cerrada, elegí «Permitir todo el tiempo».',
  lastSent: 1_800_000_000_000,
  canAllowAlways: true,
}

describe('DeviceLocationSection', () => {
  afterEach(() => {
    cleanup()
    callBackend.mockReset()
  })

  it('turns the sharing on in Rust and offers «Permitir todo el tiempo» on a phone', async () => {
    platform = 'android'
    callBackend.mockImplementation((command: string) => {
      if (command === 'location_sharing_status') return Promise.resolve(off)
      if (command === 'location_sharing_set') return Promise.resolve(whileOpen)
      if (command === 'location_sharing_allow_always') return Promise.resolve({ ...whileOpen, state: 'sharing', canAllowAlways: false })
      return Promise.reject(new Error(command))
    })
    render(<DeviceLocationSection />)
    const toggle = await screen.findByRole('switch', { name: 'Compartir la ubicación con tu computadora' })
    await waitFor(() => expect((toggle as HTMLInputElement).disabled).toBe(false))
    fireEvent.click(toggle)
    await waitFor(() => expect(callBackend).toHaveBeenCalledWith('location_sharing_set', { enabled: true }))
    await screen.findByText(whileOpen.message)
    expect(screen.getByText(/Última enviada:/)).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Permitir todo el tiempo' }))
    await waitFor(() => expect(callBackend).toHaveBeenCalledWith('location_sharing_allow_always', undefined))
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Permitir todo el tiempo' })).toBeNull())
  })

  it('shows the error Rust gives when Android refuses the permission', async () => {
    platform = 'android'
    callBackend.mockImplementation((command: string) => {
      if (command === 'location_sharing_status') return Promise.resolve(off)
      return Promise.reject({ code: 'forbidden', message: 'Android no le dio la ubicación a Notia.' })
    })
    render(<DeviceLocationSection />)
    const toggle = await screen.findByRole('switch', { name: 'Compartir la ubicación con tu computadora' })
    await waitFor(() => expect((toggle as HTMLInputElement).disabled).toBe(false))
    fireEvent.click(toggle)
    expect((await screen.findByRole('alert')).textContent).toContain('Android no le dio la ubicación a Notia.')
    expect((toggle as HTMLInputElement).checked).toBe(false)
  })

  it('lists where each phone was on a computer, with its map, and forgets one', async () => {
    platform = 'linux'
    const fix = (at: number) => ({ latitude: -34.6, longitude: -58.38, accuracy: 12.4, at, mapUrl: `https://www.openstreetmap.org/?mlat=-34.6&mlon=-58.38&at=${at}` })
    const phone = { deviceId: 'tel-1', name: 'Pixel 8', receivedAt: 2, last: fix(2_000), history: [fix(1_000)] }
    callBackend.mockImplementation((command: string) => {
      if (command === 'device_locations') return Promise.resolve([phone])
      if (command === 'device_location_forget') return Promise.resolve([])
      return Promise.reject(new Error(command))
    })
    render(<DeviceLocationSection />)
    await screen.findByText('Pixel 8')
    const map = screen.getByRole('link', { name: 'Ver en el mapa' })
    expect(map.getAttribute('href')).toBe(phone.last.mapUrl)
    expect(screen.getByText('Ubicaciones anteriores (1)')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Olvidar' }))
    await waitFor(() => expect(callBackend).toHaveBeenCalledWith('device_location_forget', { deviceId: 'tel-1' }))
    await screen.findByText(/Ningún dispositivo compartió su ubicación/)
  })
  it('asks the phones for their location from the computer and shows what Rust says', async () => {
    platform = 'windows'
    const fix = (at: number) => ({ latitude: -34.6, longitude: -58.38, at, mapUrl: `https://www.openstreetmap.org/?at=${at}` })
    const phone = { deviceId: 'tel-1', name: 'Pixel 8', receivedAt: 2, last: fix(2_000), history: [] }
    let answer: (value: unknown) => void = () => undefined
    callBackend.mockImplementation((command: string) => {
      if (command === 'device_locations') return Promise.resolve([phone])
      if (command === 'device_location_request') return new Promise((resolve) => { answer = resolve })
      return Promise.reject(new Error(command))
    })
    render(<DeviceLocationSection />)
    await screen.findByText('Cada teléfono envía su ubicación cada minuto.')
    fireEvent.click(screen.getByRole('button', { name: 'Pedir ubicación ahora' }))
    await screen.findByText(/Pidiendo la ubicación a tus dispositivos/)
    expect((screen.getByRole('button', { name: 'Pidiendo…' }) as HTMLButtonElement).disabled).toBe(true)
    answer({ devices: [{ ...phone, last: fix(3_000), history: [fix(2_000)] }], message: 'Llegó la ubicación actualizada de Pixel 8.' })
    await screen.findByText('Llegó la ubicación actualizada de Pixel 8.')
    expect(screen.getByText('Ubicaciones anteriores (1)')).toBeTruthy()
  })
})
