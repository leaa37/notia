// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { SVG_STARTERS, svgErrorHtml, svgKindOf, wireSvgBlocks } from './svgBlocks'

const SOURCE = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><circle r="2"><animate attributeName="r" dur="2s" repeatCount="indefinite"/></circle></svg>'

/** The figure as Rust writes it (`svg_blocks::figure_html`). */
function figure({ duration = '2000', loops = true } = {}): string {
  const timed = duration ? '' : ' disabled'
  const durationAttribute = duration ? ` data-duration="${duration}"` : ''
  const button = (action: string, label: string, extra = '') => `<button type="button" class="ps-svg-control" data-svg-action="${action}" aria-label="${label}" title="${label}"${extra}><span>${label}</span></button>`
  return `<figure class="ps-svg" data-svg-block data-animated="true"${durationAttribute} data-loops="${loops}" data-svg-state="playing"><img src="data:image/svg+xml;base64,${btoa(SOURCE)}" alt="Punto" data-fluid="true" decoding="async"><div class="ps-svg-controls" role="group">${button('restart', 'Reiniciar')}${button('toggle', 'Pausar')}${button('loop', 'Bucle', ` aria-pressed="${loops}"${timed}`)}${button('once', 'Reproducir una vez', timed)}</div></figure>`
}

/** A SMIL clock: happy-dom draws no animation. */
let now = 0
let paused = false
let frames: FrameRequestCallback[] = []
const clock = {
  pauseAnimations() { paused = true },
  unpauseAnimations() { paused = false },
  getCurrentTime() { return now / 1000 },
  setCurrentTime(seconds: number) { now = seconds * 1000 },
}

function nextFrame(): void {
  const pending = frames
  frames = []
  pending.forEach((callback) => callback(0))
}

function mount(html: string): { root: HTMLElement; block: HTMLElement; press: (action: string) => void } {
  document.body.innerHTML = `<article>${html}</article>`
  const root = document.querySelector('article') as HTMLElement
  wireSvgBlocks(root)
  const block = root.querySelector('[data-svg-block]') as HTMLElement
  const press = (action: string) => (block.querySelector(`[data-svg-action="${action}"]`) as HTMLButtonElement).click()
  return { root, block, press }
}

beforeEach(() => {
  now = 0
  paused = false
  frames = []
  Object.assign(window.SVGSVGElement.prototype, clock)
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => frames.push(callback))
  vi.stubGlobal('cancelAnimationFrame', () => { frames = [] })
})

afterEach(() => {
  document.body.replaceChildren()
  for (const name of Object.keys(clock)) delete (window.SVGSVGElement.prototype as unknown as Record<string, unknown>)[name]
  vi.unstubAllGlobals()
})

describe('svgBlocks', () => {
  it('names the two blocks by their fence', () => {
    expect(svgKindOf('svg')).toBe('static')
    expect(svgKindOf(' SVG-Animated ')).toBe('animated')
    expect(svgKindOf('xml')).toBeNull()
    expect(SVG_STARTERS.animated).toContain('<animate ')
    expect(SVG_STARTERS.static).not.toContain('<animate')
    expect(svgErrorHtml('Falta <svg>')).toBe('<p class="notia-svg-error" role="alert">SVG: Falta &lt;svg&gt;</p>')
  })

  it('draws an animated block inside the page, playing', () => {
    const { block } = mount(figure())
    const stage = block.querySelector('.ps-svg-stage') as HTMLElement
    expect(block.dataset.svgLive).toBe('on')
    expect((block.querySelector('img') as HTMLImageElement).hidden).toBe(true)
    expect(stage.getAttribute('aria-label')).toBe('Punto')
    expect(stage.shadowRoot?.querySelector('svg circle')).not.toBeNull()
    expect(block.dataset.svgState).toBe('playing')
    expect(paused).toBe(false)
  })

  it('pauses and plays again', () => {
    const { block, press } = mount(figure())
    now = 700
    press('toggle')
    expect(paused).toBe(true)
    expect(block.dataset.svgState).toBe('paused')
    expect(block.querySelector('[data-svg-action="toggle"]')?.getAttribute('aria-label')).toBe('Reproducir')
    press('toggle')
    expect(now).toBe(700)
    expect(paused).toBe(false)
    expect(block.dataset.svgState).toBe('playing')
  })

  it('loops at the end of a pass, or pauses on its last frame without the loop', () => {
    const { block, press } = mount(figure())
    now = 2100
    nextFrame()
    expect(now).toBe(100)
    expect(block.dataset.svgState).toBe('playing')

    press('loop')
    expect(block.querySelector('[data-svg-action="loop"]')?.getAttribute('aria-pressed')).toBe('false')
    now = 2050
    nextFrame()
    expect(now).toBe(1999)
    expect(paused).toBe(true)
    expect(block.dataset.svgState).toBe('paused')
    // «Reproducir» at the end starts again.
    press('toggle')
    expect(now).toBe(0)
    expect(paused).toBe(false)
  })

  it('plays once from the beginning and pauses at the end, also with the loop on', () => {
    const { block, press } = mount(figure())
    now = 1500
    press('once')
    expect(paused).toBe(false)
    expect(now).toBe(0)
    now = 2500
    nextFrame()
    expect(now).toBe(1999)
    expect(block.dataset.svgState).toBe('paused')
    // The next play loops again.
    press('restart')
    now = 2300
    nextFrame()
    expect(now).toBe(300)
    expect(block.dataset.svgState).toBe('playing')
  })

  it('restarts from the beginning', () => {
    const { press } = mount(figure())
    press('toggle')
    now = 1200
    press('restart')
    expect(now).toBe(0)
    expect(paused).toBe(false)
  })

  it('without a known pass, only restarts and pauses', () => {
    const { block, press } = mount(figure({ duration: '', loops: false }))
    expect((block.querySelector('[data-svg-action="once"]') as HTMLButtonElement).disabled).toBe(true)
    now = 900
    press('once')
    expect(now).toBe(900)
    nextFrame()
    expect(frames).toHaveLength(0)
    press('toggle')
    expect(paused).toBe(true)
  })

  it('also draws the blocks added later, and leaves an image where there is no SMIL clock', async () => {
    const { root } = mount('')
    root.insertAdjacentHTML('beforeend', figure())
    await new Promise((resolve) => setTimeout(resolve, 0))
    expect((root.querySelector('[data-svg-block]') as HTMLElement).dataset.svgLive).toBe('on')

    for (const name of Object.keys(clock)) delete (window.SVGSVGElement.prototype as unknown as Record<string, unknown>)[name]
    const { block } = mount(figure())
    expect(block.dataset.svgLive).toBe('off')
    expect((block.querySelector('img') as HTMLImageElement).hidden).toBe(false)
    expect(block.querySelector('.ps-svg-stage')).toBeNull()
  })
})
