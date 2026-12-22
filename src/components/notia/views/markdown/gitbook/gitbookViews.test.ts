// @vitest-environment happy-dom
import { afterEach, describe, expect, it, vi } from 'vitest'
import { Editor, defaultValueCtx, editorViewCtx, rootCtx } from '@milkdown/kit/core'
import { TextSelection } from '@milkdown/kit/prose/state'
import { commonmark } from '@milkdown/kit/preset/commonmark'
import { gfm } from '@milkdown/kit/preset/gfm'
import { getMarkdown } from '@milkdown/kit/utils'
import { createGitbookPlugins } from './gitbookPlugins'
import { addGitbookMenu, insertGitbookInline } from './gitbookMenu'
import type { Ctx } from '@milkdown/kit/ctx'
import { GitbookResolver } from './gitbookResolver'
import { strokesFromDataUrl, strokesToSvg, svgToDataUrl } from './gitbookDrawingEditor'
import type { GitbookBlocksRequest, GitbookBlocksResponse } from '../../../../../services/markdown/gitbookBlocksRuntime'

const editors: Editor[] = []

afterEach(async () => {
  await Promise.all(editors.splice(0).map((editor) => editor.destroy()))
  document.body.replaceChildren()
})

function respond(request: GitbookBlocksRequest): GitbookBlocksResponse {
  return {
    expressions: request.expressions.map((expression) => ({
      expression,
      value: expression === 'page.vars.version' ? 'v2' : null,
      dependsOnReader: false,
      error: expression === '1 +' ? 'La expresión no es válida.' : null,
    })),
    conditions: request.conditions.map((expression) => ({ expression, state: 'dependsOnReader' as const })),
    references: request.references.map((reference) => ({
      reference, kind: 'library' as const, target: `C:/lib/${reference}`, exists: reference !== 'falta.md', title: 'Guía',
    })),
    includes: request.includes.map((reference) => ({
      reference, target: `C:/lib/${reference}`, title: 'Aviso', markdown: 'Texto reusado', truncated: false, error: null,
    })),
  }
}

async function openEditor(markdown: string) {
  const root = document.createElement('div')
  document.body.append(root)
  const requester = vi.fn(async (request: GitbookBlocksRequest) => respond(request))
  const resolver = new GitbookResolver(requester, markdown)
  const openLibraryPath = vi.fn()
  const runPrompt = vi.fn()
  const editor = await Editor.make()
    .config((ctx) => {
      ctx.set(rootCtx, root)
      ctx.set(defaultValueCtx, markdown)
    })
    .use(commonmark)
    .use(gfm)
    .use(createGitbookPlugins({
      resolver,
      openLibraryPath,
      fileUrl: (path) => `asset://${path}`,
      editDrawing: async () => null,
      runPrompt,
      renderMarkdown: (host, text) => {
        host.textContent = text
        return () => {}
      },
    }))
    .create()
  editors.push(editor)
  const view = editor.action((ctx) => ctx.get(editorViewCtx))
  return { editor, root, view, resolver, requester, openLibraryPath, runPrompt, markdown: () => editor.action(getMarkdown()) }
}

async function settle(): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, 200))
}

describe('GitBook node views', () => {
  it('shows one tab at a time, switches by tap and adds tabs', async () => {
    const { root, markdown } = await openEditor('{% tabs %}\n{% tab title="Uno" %}\nA\n{% endtab %}\n{% tab title="Dos" %}\nB\n{% endtab %}\n{% endtabs %}')
    await Promise.resolve()
    const parts = [...root.querySelectorAll<HTMLElement>('.notia-gb-part--tab')]
    expect(parts.map((part) => part.dataset.active)).toEqual(['true', 'false'])
    const title = root.querySelector<HTMLInputElement>('.notia-gb-tabs__title')
    expect(title?.value).toBe('Uno')
    root.querySelector<HTMLButtonElement>('button.notia-gb-tabs__tab')?.click()
    await Promise.resolve()
    expect([...root.querySelectorAll<HTMLElement>('.notia-gb-part--tab')].map((part) => part.dataset.active)).toEqual(['false', 'true'])
    root.querySelector<HTMLButtonElement>('.notia-gb-tabs__add')?.click()
    await Promise.resolve()
    expect(root.querySelectorAll('.notia-gb-part--tab')).toHaveLength(3)
    expect(markdown()).toContain('{% tab title="Pestaña 3" %}')
  })

  it('shows one language of a multicode at a time and adds or removes languages', async () => {
    const source = '{% multicode %}\n```JavaScript\nconsole.log(1)\n```\n\n```Python\nprint(1)\n```\n{% endmulticode %}'
    const { root, markdown } = await openEditor(source)
    await Promise.resolve()
    const tabs = () => [...root.querySelectorAll<HTMLButtonElement>('.notia-gb-multicode__tab')]
    const multicode = root.querySelector<HTMLElement>('.notia-gb-multicode') as HTMLElement
    // The open language, and the rule that hides the other blocks.
    const shown = () => {
      const active = Number(multicode.dataset.active)
      expect(multicode.querySelector('style')?.textContent).toContain(`> :not(:nth-child(${active + 1})) { display: none; }`)
      return tabs().map((_tab, index) => String(index === active))
    }
    expect(tabs().map((tab) => tab.textContent)).toEqual(['JavaScript', 'Python'])
    expect(tabs().map((tab) => tab.getAttribute('aria-selected'))).toEqual(['true', 'false'])
    expect(shown()).toEqual(['true', 'false'])
    tabs()[1]?.click()
    await Promise.resolve()
    expect(shown()).toEqual(['false', 'true'])
    expect(tabs()[1]?.getAttribute('aria-selected')).toBe('true')
    // The arrows go through the languages.
    tabs()[1]?.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true }))
    await Promise.resolve()
    expect(shown()).toEqual(['true', 'false'])
    // Choosing a language is not an edit.
    expect(markdown()).toContain(source)

    root.querySelector<HTMLButtonElement>('.notia-gb-multicode__add')?.click()
    await Promise.resolve()
    expect(tabs().map((tab) => tab.textContent)).toEqual(['JavaScript', 'Python', 'Texto'])
    expect(shown()).toEqual(['false', 'false', 'true'])
    expect(markdown()).toContain('print(1)\n```\n\n```\n```\n{% endmulticode %}')
    root.querySelector<HTMLButtonElement>('.notia-gb-multicode__remove')?.click()
    await Promise.resolve()
    expect(markdown()).toContain(source)
    expect(shown()).toEqual(['false', 'true'])
  })

  it('renames a tab when its title field commits', async () => {
    const { root, markdown } = await openEditor('{% tabs %}\n{% tab title="Uno" %}\nA\n{% endtab %}\n{% endtabs %}')
    const title = root.querySelector<HTMLInputElement>('.notia-gb-tabs__title') as HTMLInputElement
    title.value = 'Instalación'
    title.dispatchEvent(new Event('change'))
    expect(markdown()).toContain('{% tab title="Instalación" %}')
  })

  it('changes the style of a hint from its menu', async () => {
    const { root, markdown } = await openEditor('{% hint style="info" %}\nHola\n{% endhint %}')
    const hint = root.querySelector<HTMLElement>('.notia-gb-hint')
    expect(hint?.dataset.style).toBe('info')
    root.querySelector<HTMLButtonElement>('.notia-gb-hint__style')?.click()
    const danger = [...document.querySelectorAll<HTMLButtonElement>('.notia-gb-menu__item')].find((item) => item.textContent === 'Error')
    danger?.click()
    expect(markdown()).toContain('{% hint style="danger" %}')
    expect(root.querySelector<HTMLElement>('.notia-gb-hint')?.dataset.style).toBe('danger')
  })

  it('titles a hint with its kind', async () => {
    const { root } = await openEditor('{% hint style="danger" %}\nHola\n{% endhint %}')
    expect(root.querySelector('.notia-gb-hint__title')?.textContent).toBe('Error')
  })

  it('sends a prompt to the side chat with «Ejecutar»', async () => {
    const { root, runPrompt } = await openEditor('{% prompt description="Resumir" %}\nResumí esta nota.\n{% endprompt %}')
    const run = [...root.querySelectorAll<HTMLButtonElement>('.notia-gb-prompt button')].find((button) => button.textContent === 'Ejecutar')
    run?.click()
    expect(runPrompt).toHaveBeenCalledWith('Resumí esta nota.')
  })

  it('counts the columns and stops adding at the limit', async () => {
    const { root } = await openEditor('{% columns %}\n{% column %}\nA\n{% endcolumn %}\n{% column %}\nB\n{% endcolumn %}\n{% endcolumns %}')
    expect(root.querySelector('.notia-gb-parts__count')?.textContent).toBe('2 de 2 columnas')
    expect(root.querySelector<HTMLButtonElement>('.notia-gb-parts__add')?.disabled).toBe(true)
  })

  it('shows the date and tags of an update and edits them on a press', async () => {
    const { root, markdown } = await openEditor('{% updates %}\n{% update date="2026-09-28" tags="nuevo" %}\nTexto\n{% endupdate %}\n{% endupdates %}')
    const update = root.querySelector<HTMLElement>('.notia-gb-part--update')
    expect(update?.querySelector('.notia-gb-update__date-text')?.textContent).toBe('28 sep 2026')
    expect(update?.querySelector('.notia-gb-update__tag')?.textContent).toBe('nuevo')
    expect(update?.dataset.editing).toBe('false')
    update?.querySelector<HTMLButtonElement>('.notia-gb-update__summary')?.click()
    expect(update?.dataset.editing).toBe('true')
    const tags = update?.querySelector<HTMLInputElement>('input[aria-label="Etiquetas"]') as HTMLInputElement
    tags.value = 'nuevo, mejora'
    tags.dispatchEvent(new Event('change'))
    expect(markdown()).toContain('tags="nuevo, mejora"')
  })

  it('opens a spoiler blurred and shows it on a press or when the caret enters it', async () => {
    const source = 'Antes\n\n{% spoiler %}\nEl final\n{% endspoiler %}'
    const { root, markdown } = await openEditor(source)
    const before = markdown()
    const spoiler = root.querySelector<HTMLElement>('.notia-gb-spoiler')
    const cover = root.querySelector<HTMLButtonElement>('.notia-gb-spoiler__cover')
    const reveal = root.querySelector<HTMLButtonElement>('.notia-gb-spoiler__reveal')
    expect(spoiler?.dataset.revealed).toBe('false')
    cover?.click()
    expect(spoiler?.dataset.revealed).toBe('true')
    expect(cover?.hidden).toBe(true)
    expect(reveal?.textContent).toBe('Ocultar')
    reveal?.click()
    expect(spoiler?.dataset.revealed).toBe('false')
    // Showing it is not an edit: the note stays as it was.
    expect(markdown()).toBe(before)
    expect(before).toContain('{% spoiler %}\nEl final\n{% endspoiler %}')

    // Another time the note is opened, it starts blurred again; the caret going in shows it.
    const again = await openEditor(source)
    const second = again.root.querySelector<HTMLElement>('.notia-gb-spoiler')
    expect(second?.dataset.revealed).toBe('false')
    const text = again.root.querySelector('.notia-gb-spoiler .notia-gb__content p')?.firstChild
    if (!text) throw new Error('spoiler text missing')
    document.getSelection()?.collapse(text, 1)
    document.dispatchEvent(new Event('selectionchange'))
    expect(second?.dataset.revealed).toBe('true')
  })

  it('switches «Abierto al leer» of a details block', async () => {
    const { root, markdown } = await openEditor('<details><summary>Más</summary>\nCuerpo\n</details>')
    const toggle = root.querySelector<HTMLButtonElement>('.notia-gb-details__open')
    expect(toggle?.getAttribute('role')).toBe('switch')
    expect(toggle?.getAttribute('aria-checked')).toBe('false')
    toggle?.click()
    expect(markdown()).toContain('<details open>')
  })

  it('shows what Rust resolves for expressions, conditions, page links and reusable content', async () => {
    const { root, requester, openLibraryPath } = await openEditor([
      'Versión <code class="expression">page.vars.version</code> y <code class="expression">1 +</code>',
      '',
      '{% if visitor.claims.unsigned.pro %}',
      'Pro',
      '{% endif %}',
      '',
      '{% content-ref url="guia.md" %}',
      '[guia.md](guia.md)',
      '{% endcontent-ref %}',
      '',
      '{% include "aviso.md" %}',
    ].join('\n'))
    await settle()
    // One batch for everything the views asked.
    expect(requester).toHaveBeenCalledTimes(1)
    const expressions = [...root.querySelectorAll<HTMLElement>('.notia-gb-expression')]
    expect(expressions.map((expression) => [expression.textContent, expression.dataset.state])).toEqual([['v2', 'value'], ['1 +', 'invalid']])
    expect(root.querySelector('.notia-gb-condition__status')?.textContent).toBe('Depende del lector')
    expect(root.querySelector('.notia-gb-page-link strong')?.textContent).toBe('Guía')
    root.querySelector<HTMLButtonElement>('.notia-gb-page-link__open')?.click()
    expect(openLibraryPath).toHaveBeenCalledWith('C:/lib/guia.md')
    expect(root.querySelector('.notia-gb-include__preview')?.textContent).toBe('Texto reusado')
  })

  it('asks again for expressions when the note properties change', async () => {
    const { resolver, requester } = await openEditor('<code class="expression">page.vars.version</code>')
    await settle()
    resolver.noteSourceChanged('<code class="expression">page.vars.version</code>')
    await settle()
    expect(requester).toHaveBeenCalledTimes(1)
    resolver.noteSourceChanged('---\nvars:\n  version: v3\n---\n')
    await settle()
    expect(requester).toHaveBeenCalledTimes(2)
  })

  it('edits an embed through its fields', async () => {
    const { root, markdown } = await openEditor('{% embed url="https://youtu.be/abcdefg" %}')
    expect(root.querySelector('.notia-gb-embed__thumbnail')?.getAttribute('src')).toBe('https://img.youtube.com/vi/abcdefg/hqdefault.jpg')
    root.querySelector<HTMLButtonElement>('.notia-gb-embed .notia-gb-button-icon[aria-label="Editar URL embebida"]')?.click()
    const caption = root.querySelector<HTMLInputElement>('input[aria-label="Leyenda"]') as HTMLInputElement
    caption.value = 'Demo'
    caption.dispatchEvent(new Event('change'))
    expect(markdown()).toContain('{% embed url="https://youtu.be/abcdefg" %}\nDemo\n{% endembed %}')
  })

  it('adds, edits and writes cards', async () => {
    const { root, markdown } = await openEditor('<table data-view="cards"><thead><tr><th></th><th></th><th data-hidden data-card-target data-type="content-ref"></th></tr></thead><tbody><tr><td><strong>Inicio</strong></td><td>Pasos</td><td><a href="inicio.md">inicio</a></td></tr></tbody></table>')
    expect(root.querySelector('.notia-gb-card strong')?.textContent).toBe('Inicio')
    const editButton = [...root.querySelectorAll<HTMLButtonElement>('.notia-gb-cards button')].find((button) => button.textContent === 'Editar tarjetas')
    editButton?.click()
    const title = root.querySelector<HTMLInputElement>('.notia-gb-cards__edit-card input[aria-label="Título"]') as HTMLInputElement
    title.value = 'Comienzo'
    title.dispatchEvent(new Event('change'))
    expect(markdown()).toContain('<td><strong>Comienzo</strong></td><td>Pasos</td><td><a href="inicio.md">inicio.md</a></td>')
  })

  it('keeps drawing strokes in the SVG it saves', () => {
    const strokes = [{ color: '#0D9488', width: 4, points: [[10, 20], [30.25, 40]] as Array<[number, number]> }]
    const svg = strokesToSvg(strokes)
    expect(svg).toContain('<path d="M10 20L30.3 40" stroke="#0D9488" stroke-width="4"/>')
    const again = strokesFromDataUrl(svgToDataUrl(svg))
    expect(again).toEqual([{ color: '#0D9488', width: 4, points: [[10, 20], [30.3, 40]] }])
    expect(strokesFromDataUrl('data:image/svg+xml;base64,PHN2Zy8+')).toEqual([])
  })

  it('inserts blocks on the empty line and inline elements at the cursor from the menu', async () => {
    const items = new Map<string, (ctx: Ctx) => void>()
    addGitbookMenu({ addGroup: () => ({ addItem: (key, item) => items.set(key, item.onRun) }) })
    expect([...items.keys()]).toContain('gitbook-annotation')
    const { editor, markdown } = await openEditor(['Texto', '', '/aviso'].join('\n'))
    // The `/` menu only opens on a line that holds just the command.
    const run = (key: string) => editor.action((ctx) => items.get(key)?.(ctx))
    const typeCommand = () => editor.action((ctx) => {
      const view = ctx.get(editorViewCtx)
      view.dispatch(view.state.tr.insertText('/x'))
    })
    editor.action((ctx) => {
      const view = ctx.get(editorViewCtx)
      view.dispatch(view.state.tr.setSelection(TextSelection.near(view.state.doc.resolve(view.state.doc.content.size - 1))))
    })
    run('gitbook-hint')
    expect(markdown()).toContain('Texto\n\n{% hint style="info" %}')
    expect(markdown()).not.toContain('/aviso')
    typeCommand()
    run('gitbook-expression')
    expect(markdown()).toContain('{% hint style="info" %}\n<code class="expression"></code>\n{% endhint %}')
    typeCommand()
    run('gitbook-tabs')
    typeCommand()
    run('gitbook-spoiler')
    expect(markdown()).toContain('{% spoiler %}\n<br />\n{% endspoiler %}')
    typeCommand()
    run('gitbook-multicode')
    expect(markdown()).toContain('{% multicode %}\n```JavaScript\n```\n\n```Python\n```\n{% endmulticode %}')
    const output = markdown()
    expect(output).toContain('{% tab title="Pestaña 1" %}')
    expect(output).not.toContain('/x')
  })

  it('turns the selected text into a button and adds annotations after it', async () => {
    const { view, markdown } = await openEditor('Descargá ahora mismo')
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 10, 15)))
    insertGitbookInline(view, 'button')
    expect(markdown()).toContain('Descargá <a href="" class="button primary">ahora</a> mismo')
    view.dispatch(view.state.tr.setSelection(TextSelection.create(view.state.doc, 1, 9)))
    insertGitbookInline(view, 'annotation')
    const output = markdown()
    expect(output).toContain('Descargá[^1]')
    expect(output).toMatch(/\[\^1\]:/)
  })

  it('answers a question in the editor and edits its options', async () => {
    const { root, markdown } = await openEditor('{% choice %}\n¿Cuánto es 1 + 1?\n\n- [ ] 11\n- [x] 2\n{% endchoice %}')
    const choice = root.querySelector<HTMLElement>('.notia-gb-choice') as HTMLElement
    expect(choice.dataset.feedback).toBe('true')
    const inputs = [...choice.querySelectorAll<HTMLInputElement>('input[data-quiz-option]')]
    expect(inputs.map((input) => [input.type, input.dataset.correct])).toEqual([['radio', 'false'], ['radio', 'true']])
    expect(inputs[0]?.name).toBe(inputs[1]?.name)
    inputs[1]!.checked = true
    inputs[1]!.dispatchEvent(new Event('change', { bubbles: true }))
    expect(choice.querySelector('[data-quiz-result]')?.textContent).toBe('¡Correcto!')

    const edit = choice.querySelector<HTMLButtonElement>('.notia-gb-choice__edit') as HTMLButtonElement
    edit.click()
    expect(choice.dataset.editing).toBe('true')
    const correct = choice.querySelectorAll<HTMLInputElement>('.notia-gb-choice__correct')
    correct[0]!.checked = true
    correct[0]!.dispatchEvent(new Event('change'))
    expect(markdown().trim()).toBe('{% choice %}\n¿Cuánto es 1 + 1?\n\n- [x] 11\n- [x] 2\n{% endchoice %}')
    // Two right answers: checkboxes and «Comprobar».
    expect(choice.dataset.multiple).toBe('true')
    expect(choice.querySelector('[data-quiz-check]')).not.toBeNull()
    expect(choice.querySelector<HTMLInputElement>('input[data-quiz-option]')?.type).toBe('checkbox')
  })

  it('sends an exam in the editor and shows how many are right', async () => {
    const { root } = await openEditor('{% exam title="Repaso" %}\n{% choice %}\nUno\n\n- [x] A\n- [ ] B\n{% endchoice %}\n\n{% choice %}\nDos\n\n- [ ] A\n- [x] B\n{% endchoice %}\n{% endexam %}')
    const exam = root.querySelector<HTMLElement>('.notia-gb-exam') as HTMLElement
    const inputs = [...exam.querySelectorAll<HTMLInputElement>('input[data-quiz-option]')]
    inputs[0]!.checked = true
    inputs[0]!.dispatchEvent(new Event('change', { bubbles: true }))
    // Inside an exam a question waits for «Enviar».
    expect(exam.querySelector('[data-quiz-result]')?.textContent).toBe('')
    exam.querySelector<HTMLButtonElement>('[data-quiz-submit]')?.click()
    expect(exam.querySelector('[data-quiz-score]')?.textContent).toBe('Respondiste bien 1 de 2.')
    expect(exam.querySelector<HTMLButtonElement>('[data-quiz-retry]')?.hidden).toBe(false)
  })

  it('adds an exercise to an exam with its title, statement and a question', async () => {
    const { root, markdown } = await openEditor('{% exam title="Repaso" %}\n{% choice %}\nUno\n\n- [x] A\n{% endchoice %}\n{% endexam %}')
    root.querySelector<HTMLButtonElement>('.notia-gb-exam__add-exercise')?.click()
    const exercise = root.querySelector<HTMLElement>('.notia-gb-exercise') as HTMLElement
    const title = exercise.querySelector<HTMLInputElement>('.notia-gb-exercise__title') as HTMLInputElement
    title.value = 'Ejercicio 2'
    title.dispatchEvent(new Event('change'))
    expect(markdown()).toContain('{% exercise title="Ejercicio 2" %}')
    expect(markdown()).toContain('{% endexercise %}\n{% endexam %}')
  })
})
