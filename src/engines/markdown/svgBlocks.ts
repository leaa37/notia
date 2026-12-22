/*
 * SVG blocks of the Markdown editor and the public wiki: a ```svg fence is a
 * still picture and a ```svg-animated fence one animated with SMIL. Rust
 * checks and cleans the SVG and writes the figure with its controls
 * (`markdown_svg_prepare` in the editor, the page's HTML in the wiki). This
 * module names the fences and, the same in both, draws an animated block
 * inside the page (in a shadow root, so its styles stay inside) to run its
 * controls: «Reiniciar», «Pausar»/«Reproducir», «Bucle» and «Una vez».
 */

export type SvgKind = 'static' | 'animated'

/** What Rust gives for a block (`app::markdown_svg::SvgFigure`). */
export interface PreparedSvg {
  src: string
  alt: string
  animated: boolean
  animations: number
  fluid: boolean
  /** One pass of the animations, in milliseconds, when it can be known. */
  durationMs: number | null
  /** Whether the block starts with «Bucle» on. */
  loops: boolean
  /** The figure, with its controls when animated. */
  html: string
}

export const SVG_LANGUAGE = 'svg'
export const SVG_ANIMATED_LANGUAGE = 'svg-animated'

/** The SVG block a fence's language names, if any. */
export function svgKindOf(language: string): SvgKind | null {
  const normalized = language.trim().toLowerCase()
  if (normalized === SVG_LANGUAGE) return 'static'
  if (normalized === SVG_ANIMATED_LANGUAGE) return 'animated'
  return null
}

/** What a new block starts with, from the `/` menu. */
export const SVG_STARTERS: Record<SvgKind, string> = {
  static: [
    '<svg viewBox="0 0 120 80" width="240">',
    '  <title>Figura</title>',
    '  <rect x="10" y="10" width="100" height="60" rx="10" fill="#4FD1C5"/>',
    '  <circle cx="60" cy="40" r="18" fill="#0F1420"/>',
    '</svg>',
  ].join('\n'),
  animated: [
    '<svg viewBox="0 0 120 80" width="240">',
    '  <title>Punto que se mueve</title>',
    '  <line x1="15" y1="40" x2="105" y2="40" stroke="#8892A6" stroke-width="2"/>',
    '  <circle cx="15" cy="40" r="8" fill="#4FD1C5">',
    '    <animate attributeName="cx" values="15;105;15" dur="2s" repeatCount="indefinite"/>',
    '  </circle>',
    '</svg>',
  ].join('\n'),
}

function escapeHtml(value: string): string {
  return value.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;')
}

/** What to fix in a block, as the wiki shows it. */
export function svgErrorHtml(message: string): string {
  return `<p class="notia-svg-error" role="alert">SVG: ${escapeHtml(message)}</p>`
}

/* ------------------------------------------------------------------------ */
/* The player of an animated block                                          */
/* ------------------------------------------------------------------------ */

/** The SMIL clock of an SVG drawn in the page. */
type SmilClock = Pick<SVGSVGElement, 'pauseAnimations' | 'unpauseAnimations' | 'getCurrentTime' | 'setCurrentTime'>

interface Player {
  figure: HTMLElement
  clock: SmilClock
  /** One pass, in milliseconds; without it there is no loop nor once. */
  durationMs: number | null
  loop: boolean
  /** Plays one pass from the beginning and pauses at its end. */
  once: boolean
  playing: boolean
  frame: number | null
}

const SHADOW_STYLE = ':host{display:block;max-width:100%}svg{display:block;max-width:100%;height:auto;margin:0 auto}'
const FLUID_STYLE = 'svg{width:100%}'
/** It pauses this much before the end, so the last frame stays drawn. */
const END_MARGIN_MS = 1

const players = new WeakMap<Element, Player>()

function decodedSvg(src: string): string | null {
  const match = /^data:image\/svg\+xml;base64,([A-Za-z0-9+/=]+)$/.exec(src.split('#')[0])
  if (!match) return null
  try {
    const bytes = Uint8Array.from(atob(match[1]), (character) => character.charCodeAt(0))
    return new TextDecoder().decode(bytes)
  } catch {
    return null
  }
}

function isClock(element: Element): element is SVGSVGElement {
  const svg = element as Partial<SmilClock>
  return typeof svg.pauseAnimations === 'function'
    && typeof svg.unpauseAnimations === 'function'
    && typeof svg.getCurrentTime === 'function'
    && typeof svg.setCurrentTime === 'function'
}

function control(player: Player, action: string): HTMLButtonElement | null {
  return player.figure.querySelector<HTMLButtonElement>(`[data-svg-action="${action}"]`)
}

function showState(player: Player): void {
  player.figure.dataset.svgState = player.playing ? 'playing' : 'paused'
  const toggle = control(player, 'toggle')
  const label = player.playing ? 'Pausar' : 'Reproducir'
  toggle?.setAttribute('aria-label', label)
  toggle?.setAttribute('title', label)
  control(player, 'loop')?.setAttribute('aria-pressed', String(player.loop))
}

function cancelFrame(player: Player): void {
  if (player.frame !== null) cancelAnimationFrame(player.frame)
  player.frame = null
}

/** Watches the end of the pass while it plays. */
function schedule(player: Player): void {
  if (player.durationMs === null || player.frame !== null || !player.playing) return
  player.frame = requestAnimationFrame(() => {
    player.frame = null
    tick(player)
  })
}

function pause(player: Player): void {
  player.clock.pauseAnimations()
  player.playing = false
  cancelFrame(player)
  showState(player)
}

function play(player: Player): void {
  player.clock.unpauseAnimations()
  player.playing = true
  showState(player)
  schedule(player)
}

/** At the end of a pass: again from the beginning in a loop, or paused on its last frame. */
function tick(player: Player): void {
  if (!player.figure.isConnected || player.durationMs === null) return
  const elapsed = player.clock.getCurrentTime() * 1000
  if (elapsed >= player.durationMs) {
    if (player.loop && !player.once) {
      player.clock.setCurrentTime((elapsed % player.durationMs) / 1000)
    } else {
      player.clock.setCurrentTime(Math.max(0, player.durationMs - END_MARGIN_MS) / 1000)
      player.once = false
      pause(player)
      return
    }
  }
  schedule(player)
}

function atEnd(player: Player): boolean {
  return player.durationMs !== null && player.clock.getCurrentTime() * 1000 >= player.durationMs - END_MARGIN_MS - 1
}

/** Runs a control of the block. */
export function runSvgControl(figure: Element, action: string): void {
  const player = players.get(figure)
  if (!player) return
  switch (action) {
    case 'restart':
      player.once = false
      player.clock.setCurrentTime(0)
      play(player)
      break
    case 'toggle':
      if (player.playing) {
        pause(player)
      } else {
        if (atEnd(player)) player.clock.setCurrentTime(0)
        play(player)
      }
      break
    case 'loop':
      if (player.durationMs === null) return
      player.loop = !player.loop
      showState(player)
      break
    case 'once':
      if (player.durationMs === null) return
      player.once = true
      player.clock.setCurrentTime(0)
      play(player)
      break
  }
}

/** Draws an animated block inside the page, where its controls reach its
 * clock. A block the browser cannot run stays an image, without controls. */
export function livenSvgBlock(figure: HTMLElement): void {
  if (figure.dataset.svgLive) return
  figure.dataset.svgLive = 'off'
  const image = figure.querySelector<HTMLImageElement>(':scope > img')
  const markup = image ? decodedSvg(image.getAttribute('src') ?? '') : null
  if (!image || !markup) return
  const parsed = new DOMParser().parseFromString(markup, 'image/svg+xml')
  const root = parsed.documentElement
  if (root.localName !== 'svg' || parsed.getElementsByTagName('parsererror').length > 0) return
  const svg = document.importNode(root, true)
  if (!isClock(svg)) return
  const stage = document.createElement('div')
  stage.className = `${figure.classList[0] ?? 'notia-svg'}-stage`
  stage.setAttribute('role', 'img')
  stage.setAttribute('aria-label', image.alt)
  const style = document.createElement('style')
  style.textContent = SHADOW_STYLE + (image.dataset.fluid === 'true' ? FLUID_STYLE : '')
  svg.setAttribute('aria-hidden', 'true')
  stage.attachShadow({ mode: 'open' }).append(style, svg)
  image.hidden = true
  image.after(stage)
  const duration = Number(figure.dataset.duration)
  const player: Player = {
    figure,
    clock: svg,
    durationMs: Number.isFinite(duration) && duration > 0 ? duration : null,
    loop: figure.dataset.loops === 'true',
    once: false,
    playing: true,
    frame: null,
  }
  players.set(figure, player)
  figure.dataset.svgLive = 'on'
  play(player)
}

function livenAll(root: Element): void {
  root.querySelectorAll<HTMLElement>('[data-svg-block][data-animated="true"]:not([data-svg-live])').forEach(livenSvgBlock)
}

const wired = new WeakSet<Element>()

/** The animated blocks under `root`, also the ones drawn later, and their controls. */
export function wireSvgBlocks(root: Element): void {
  if (wired.has(root)) return
  wired.add(root)
  livenAll(root)
  new MutationObserver(() => livenAll(root)).observe(root, { childList: true, subtree: true })
  root.addEventListener('click', (event) => {
    const button = (event.target as Element | null)?.closest<HTMLButtonElement>('[data-svg-action]')
    const figure = button?.closest('[data-svg-block]')
    if (!button || !figure || !root.contains(figure) || button.disabled) return
    event.preventDefault()
    event.stopPropagation()
    runSvgControl(figure, button.dataset.svgAction ?? '')
  })
}
