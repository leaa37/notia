import type * as MonacoApi from 'monaco-editor/esm/vs/editor/editor.api.js'
import { ideLanguage } from '../../../engines/markdown/codeIde'
import { IDE_EDITOR_OPTIONS, applyIdeTheme, loadMonaco, monacoLanguageOf } from '../../../engines/markdown/monacoIde'

/*
 * The IDE blocks of a page the server wrote (`render/ide.rs`). Each variant
 * of an example (`.ps-ide-body`, one per tab of `.ps-ide-variants`, which the
 * page's tab script switches) has its own tree and editor: the files and
 * folders respond to touch, click and keys, «Copiar» copies the open file,
 * and Monaco draws the open file read-only. Until Monaco loads, or when it
 * cannot, the server's code block of each file is what shows.
 */

interface MountedIde {
  /** A variant's body: its tree and its files. */
  body: HTMLElement
  editor: MonacoApi.editor.IStandaloneCodeEditor
  models: MonacoApi.editor.ITextModel[]
}

const mounted = new Set<MountedIde>()

function panelsOf(body: HTMLElement): HTMLElement[] {
  return Array.from(body.querySelectorAll<HTMLElement>(':scope > .ps-ide-main > .ps-ide-panel'))
}

/** The code of a file panel, one line per row of the server's block. */
function panelCode(panel: HTMLElement): string {
  return Array.from(panel.querySelectorAll<HTMLElement>('pre.ps-code > code > .ps-line')).map((line) => line.textContent ?? '').join('\n')
}

function activeIndex(body: HTMLElement): number {
  return Math.max(0, panelsOf(body).findIndex((panel) => !panel.hidden))
}

function openFile(body: HTMLElement, index: number): void {
  body.querySelectorAll<HTMLButtonElement>('.ps-ide-file').forEach((button) => {
    const current = Number(button.dataset.file) === index
    if (current) button.setAttribute('aria-current', 'true')
    else button.removeAttribute('aria-current')
    button.parentElement?.setAttribute('aria-selected', String(current))
  })
  panelsOf(body).forEach((panel, position) => { panel.hidden = position !== index })
  for (const entry of mounted) {
    if (entry.body === body) entry.editor.setModel(entry.models[index] ?? null)
  }
}

function toggleFolder(button: HTMLButtonElement): void {
  const open = button.getAttribute('aria-expanded') !== 'true'
  button.setAttribute('aria-expanded', String(open))
  button.parentElement?.setAttribute('aria-expanded', String(open))
  const group = button.nextElementSibling
  if (group instanceof HTMLElement) group.hidden = !open
}

/** The tree's buttons in the order they show, without those of closed folders. */
function visibleTreeButtons(body: HTMLElement): HTMLButtonElement[] {
  return Array.from(body.querySelectorAll<HTMLButtonElement>('.ps-ide-tree button')).filter((button) => !button.closest('ul[hidden]'))
}

/** ↑ and ↓ move along the tree, as in an IDE. */
function moveInTree(body: HTMLElement, from: HTMLButtonElement, event: KeyboardEvent): void {
  const step = event.key === 'ArrowDown' ? 1 : event.key === 'ArrowUp' ? -1 : 0
  if (!step) return
  const buttons = visibleTreeButtons(body)
  const next = buttons[buttons.indexOf(from) + step]
  if (!next) return
  event.preventDefault()
  next.focus()
}

/** One set of listeners per variant: the tree, the folders and «Copiar». */
export function wireIdes(root: HTMLElement, copy: (text: string) => Promise<boolean>): void {
  for (const ide of Array.from(root.querySelectorAll<HTMLElement>('.ps-ide .ps-ide-body:not([data-wired])'))) {
    ide.dataset.wired = 'true'
    ide.addEventListener('click', (event) => {
      const target = event.target as Element | null
      const file = target?.closest<HTMLButtonElement>('button.ps-ide-file')
      if (file && ide.contains(file)) {
        openFile(ide, Number(file.dataset.file))
        return
      }
      const folder = target?.closest<HTMLButtonElement>('button.ps-ide-folder')
      if (folder && ide.contains(folder)) {
        toggleFolder(folder)
        return
      }
      const copyButton = target?.closest<HTMLButtonElement>('button.ps-ide-copy')
      const panel = copyButton?.closest<HTMLElement>('.ps-ide-panel')
      if (!copyButton || !panel) return
      const label = copyButton.querySelector('span')
      void copy(panelCode(panel)).then((copied) => {
        if (!label) return
        label.textContent = copied ? 'Copiado' : 'No se pudo copiar'
        window.setTimeout(() => { label.textContent = 'Copiar' }, 1600)
      })
    })
    ide.addEventListener('keydown', (event) => {
      const button = (event.target as Element | null)?.closest<HTMLButtonElement>('.ps-ide-tree button')
      if (button) moveInTree(ide, button, event)
    })
  }
}

/**
 * Draws each variant's open file in Monaco, read-only, and paints every
 * editor with the page's theme; editors of blocks that left the page are freed.
 */
export async function drawIdes(root: HTMLElement): Promise<void> {
  for (const entry of Array.from(mounted)) {
    if (entry.body.isConnected) continue
    entry.editor.dispose()
    entry.models.forEach((model) => model.dispose())
    mounted.delete(entry)
  }
  const ide = root.querySelector<HTMLElement>('.ps-ide')
  if (!ide) return
  const monaco = await loadMonaco()
  applyIdeTheme(monaco, ide)
  // A variant in a hidden tab gets its size when it shows (`automaticLayout`).
  for (const body of Array.from(root.querySelectorAll<HTMLElement>('.ps-ide .ps-ide-body'))) {
    const main = body.querySelector<HTMLElement>(':scope > .ps-ide-main')
    if (body.dataset.monaco || !main) continue
    body.dataset.monaco = 'true'
    const models = panelsOf(body).map((panel) => monaco.editor.createModel(panelCode(panel), monacoLanguageOf(ideLanguage(panel.dataset.language ?? '').monaco)))
    const host = document.createElement('div')
    host.className = 'ps-ide-monaco'
    main.append(host)
    const editor = monaco.editor.create(host, {
      ...IDE_EDITOR_OPTIONS,
      model: models[activeIndex(body)] ?? null,
      readOnly: true,
      // No keyboard pops up on a phone: the code is for reading.
      domReadOnly: true,
      ariaLabel: 'Código del archivo',
    })
    mounted.add({ body, editor, models })
  }
}
