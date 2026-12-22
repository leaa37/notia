import { beforeEach, describe, expect, it, vi } from 'vitest'

const callBackend = vi.fn()
const backendSupports = vi.fn<(command: string) => boolean>(() => true)
vi.mock('../transport', () => ({
  callBackend: (...args: unknown[]) => callBackend(...args),
  backendSupports: (command: string) => backendSupports(command),
}))

const { prepareSvgBlock } = await import('./svgBlocksRuntime')

describe('svgBlocksRuntime', () => {
  beforeEach(() => {
    callBackend.mockReset()
    backendSupports.mockReturnValue(true)
  })

  it('asks Rust once for the same block', async () => {
    const svg = { src: 'data:image/svg+xml;base64,AA==', alt: 'Imagen SVG', animated: false, animations: 0, fluid: true, durationMs: null, loops: false, html: '<figure></figure>' }
    callBackend.mockResolvedValue(svg)
    await expect(prepareSvgBlock('<svg/>', 'static')).resolves.toEqual(svg)
    await prepareSvgBlock('<svg/>', 'static')
    expect(callBackend).toHaveBeenCalledTimes(1)
    expect(callBackend).toHaveBeenCalledWith('markdown_svg_prepare', { payload: { source: '<svg/>', kind: 'static' } })
    await prepareSvgBlock('<svg/>', 'animated')
    expect(callBackend).toHaveBeenCalledTimes(2)
  })

  it('asks again after an error, and says when there is no backend for it', async () => {
    callBackend.mockRejectedValueOnce(new Error('El bloque tiene que empezar con <svg>.'))
    await expect(prepareSvgBlock('<p/>', 'static')).rejects.toThrow('<svg>')
    callBackend.mockResolvedValueOnce({ src: 'x', alt: '', animated: false, animations: 0, fluid: true })
    await prepareSvgBlock('<p/>', 'static')
    expect(callBackend).toHaveBeenCalledTimes(2)
    backendSupports.mockReturnValue(false)
    await expect(prepareSvgBlock('<svg>nuevo</svg>', 'static')).rejects.toThrow('no está disponible')
  })
})
