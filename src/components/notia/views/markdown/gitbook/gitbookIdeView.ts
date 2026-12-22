import type { Node as ProseMirrorNode } from '@milkdown/kit/prose/model'
import type { EditorView, NodeView } from '@milkdown/kit/prose/view'
import type * as MonacoApi from 'monaco-editor/esm/vs/editor/editor.api.js'
import {
  IDE_LANGUAGES,
  UNNAMED_FILE,
  freeIdePath,
  ideLanguage,
  ideProjectLabel,
  ideTree,
  parseIdeProjects,
  pathSegments,
  type IdeFile,
  type IdeProject,
  type IdeTreeNode,
} from '../../../../../engines/markdown/codeIde'
import { IDE_EDITOR_OPTIONS, applyIdeTheme, loadMonaco, monacoLanguageOf, type Monaco } from '../../../../../engines/markdown/monacoIde'
import { controls, el, field, iconButton, iconSpan, select, setNodeAttrs, syncField, textButton } from './gitbookDom'
import type { GetPos } from './gitbookBlockViews'

/*
 * The IDE block in the editor: a tab per variant of the example (Java,
 * .NET, C…) with its name and buttons to add or remove one, the tree of the
 * open variant's files on the left (folders open and close with a touch) and
 * the open file in Monaco on the right, with its path, its language and
 * buttons to copy or remove it. The variants live in the node's `projects`
 * attribute; each edit goes back to it, so undo, save and the Markdown see
 * them. When Monaco cannot load, a plain text area edits the code instead.
 */

/** Time without typing before the code goes back to the note. */
const COMMIT_DELAY_MS = 250

type FileModel = MonacoApi.editor.ITextModel

export class IdeView implements NodeView {
  dom: HTMLElement
  private node: ProseMirrorNode
  private projects: IdeProject[]
  private project = 0
  private active = 0
  private readonly collapsed = new Set<string>()
  private committed: string
  private titleField: HTMLInputElement | HTMLTextAreaElement
  private variantTabs: HTMLElement
  private variantField: HTMLInputElement | HTMLTextAreaElement
  private removeVariantButton: HTMLButtonElement
  private tree: HTMLElement
  private pathField: HTMLInputElement | HTMLTextAreaElement
  private languageSelect: HTMLSelectElement
  private removeButton: HTMLButtonElement
  private surface: HTMLElement
  private monaco: Monaco | null = null
  private editor: MonacoApi.editor.IStandaloneCodeEditor | null = null
  /** One model per file of each variant. */
  private modelSets: FileModel[][] = []
  private fallback: HTMLTextAreaElement | null = null
  private commitTimer: number | undefined
  private themeObserver: MutationObserver | null = null
  private destroyed = false

  constructor(node: ProseMirrorNode, private view: EditorView, private getPos: GetPos) {
    this.node = node
    this.projects = parseIdeProjects(node.attrs.projects)
    if (this.projects.length === 0) this.projects = [{ name: '', files: [] }]
    this.committed = JSON.stringify(this.projects)
    this.dom = el('div', { className: 'notia-gb notia-gb-atom notia-gb-ide', attrs: { contenteditable: 'false' } })
    this.titleField = field(String(node.attrs.title ?? ''), { label: 'Título del ejemplo', placeholder: 'Título del ejemplo', className: 'notia-gb-ide__title' }, (title) => {
      setNodeAttrs(this.view, this.getPos, this.node, { title })
    })
    this.variantTabs = el('div', { className: 'notia-gb-ide__variants', attrs: { role: 'tablist', 'aria-label': 'Variantes' } })
    this.variantField = field('', { label: 'Nombre de la variante', placeholder: 'Variante: Java, .NET, C…', className: 'notia-gb-ide__variant-name' }, (name) => this.renameProject(name))
    this.removeVariantButton = iconButton('notia-remove', 'Quitar esta variante', () => this.removeProject(), 'notia-gb-ide__remove-variant')
    this.tree = el('ul', { className: 'notia-gb-ide__tree', attrs: { role: 'tree', 'aria-label': 'Archivos' } })
    this.pathField = field('', { label: 'Ruta del archivo', placeholder: 'carpeta/archivo.ext', className: 'notia-gb-ide__path' }, (path) => this.renameActive(path))
    this.languageSelect = select('', 'Lenguaje del archivo', IDE_LANGUAGES.map((language) => [language.id, language.label]), (language) => this.setLanguage(language))
    this.languageSelect.classList.add('notia-gb-ide__language')
    this.removeButton = iconButton('notia-remove', 'Quitar este archivo', () => this.removeActive(), 'notia-gb-ide__remove')
    const copyButton = textButton('Copiar', () => void this.copyActive(copyButton), { icon: 'notia-copy', className: 'notia-gb-ide__copy' })
    this.surface = el('div', { className: 'notia-gb-ide__surface' }, [el('p', { className: 'notia-gb-ide__status', text: 'Cargando el editor…' })])
    this.dom.append(
      controls('notia-gb-ide__header', [iconSpan('notia-ide', 'notia-gb-icon', 14), this.titleField]),
      controls('notia-gb-ide__variant-bar', [
        this.variantTabs,
        this.variantField,
        iconButton('notia-add', 'Agregar una variante (copia de la abierta)', () => this.addProject(), 'notia-gb-ide__add-variant'),
        this.removeVariantButton,
      ]),
      controls('notia-gb-ide__body', [
        el('nav', { className: 'notia-gb-ide__files', attrs: { 'aria-label': 'Archivos del ejemplo' } }, [
          this.tree,
          textButton('Archivo', () => this.addFile(), { icon: 'notia-add', className: 'notia-gb-ide__add' }),
        ]),
        el('div', { className: 'notia-gb-ide__main' }, [
          el('div', { className: 'notia-gb-ide__bar' }, [this.pathField, this.languageSelect, copyButton, this.removeButton]),
          this.surface,
        ]),
      ]),
    )
    this.render()
    void this.mountEditor()
  }

  update(node: ProseMirrorNode): boolean {
    if (node.type !== this.node.type) return false
    this.node = node
    syncField(this.titleField, String(node.attrs.title ?? ''))
    const incoming = parseIdeProjects(node.attrs.projects)
    const json = JSON.stringify(incoming)
    // An undo or a change from outside the block: the variants are read again.
    if (incoming.length > 0 && json !== this.committed && json !== JSON.stringify(this.projects)) {
      window.clearTimeout(this.commitTimer)
      this.projects = incoming
      this.committed = json
      this.project = Math.min(this.project, this.projects.length - 1)
      this.active = Math.min(this.active, Math.max(0, this.files.length - 1))
      this.rebuildModels()
      this.render()
    }
    return true
  }

  stopEvent(event: Event): boolean {
    return event.target instanceof Node && event.target !== this.dom && this.dom.contains(event.target)
  }

  ignoreMutation(): boolean {
    return true
  }

  selectNode(): void {
    this.dom.classList.add('ProseMirror-selectednode')
  }

  deselectNode(): void {
    this.dom.classList.remove('ProseMirror-selectednode')
  }

  destroy(): void {
    this.destroyed = true
    window.clearTimeout(this.commitTimer)
    this.themeObserver?.disconnect()
    this.editor?.dispose()
    this.modelSets.flat().forEach((model) => model.dispose())
    this.modelSets = []
  }

  // ---------- Variants ----------

  /** The files of the open variant. */
  private get files(): IdeFile[] {
    return this.projects[this.project]?.files ?? []
  }

  private set files(files: IdeFile[]) {
    this.projects = this.projects.map((project, index) => (index === this.project ? { ...project, files } : project))
  }

  /** The models of the open variant's files. */
  private get models(): FileModel[] {
    return this.modelSets[this.project] ?? []
  }

  private openProject(index: number): void {
    this.commit()
    this.project = index
    this.active = 0
    this.render()
    this.showActive()
  }

  /** A new variant starts as a copy of the open one, to change its code. */
  private addProject(): void {
    const source = this.projects[this.project]
    const copy: IdeProject = { name: '', files: (source?.files ?? []).map((file) => ({ ...file })) }
    // The first variant gets a name too, so both have a tab with a name.
    this.projects = [...this.projects.map((project, index) => (index === 0 && !project.name.trim() ? { ...project, name: ideProjectLabel(project, 0) } : project)), copy]
    this.modelSets.push(this.createModels(copy.files))
    this.openProject(this.projects.length - 1)
    this.commit()
    this.variantField.focus()
  }

  private removeProject(): void {
    if (this.projects.length <= 1) return
    const index = this.project
    this.projects = this.projects.filter((_, position) => position !== index)
    this.modelSets.splice(index, 1).flat().forEach((model) => model.dispose())
    this.project = Math.max(0, index - 1)
    this.active = 0
    this.commit()
    this.render()
    this.showActive()
  }

  private renameProject(name: string): void {
    this.projects = this.projects.map((project, index) => (index === this.project ? { ...project, name: name.trim() } : project))
    this.commit()
    this.render()
  }

  private moveAmongProjects(event: KeyboardEvent, index: number): void {
    const step = event.key === 'ArrowRight' ? 1 : event.key === 'ArrowLeft' ? -1 : 0
    if (!step) return
    event.preventDefault()
    this.openProject((index + step + this.projects.length) % this.projects.length)
    this.variantTabs.querySelector<HTMLButtonElement>('[aria-selected="true"]')?.focus()
  }

  // ---------- Files ----------

  private get activeFile(): IdeFile | undefined {
    return this.files[this.active]
  }

  private commitSoon(): void {
    window.clearTimeout(this.commitTimer)
    this.commitTimer = window.setTimeout(() => this.commit(), COMMIT_DELAY_MS)
  }

  private commit(): void {
    window.clearTimeout(this.commitTimer)
    const json = JSON.stringify(this.projects)
    if (this.destroyed || this.view.isDestroyed || json === this.committed) return
    this.committed = json
    setNodeAttrs(this.view, this.getPos, this.node, { projects: json })
  }

  private open(index: number): void {
    this.commit()
    this.active = index
    this.render()
    this.showActive()
  }

  private addFile(): void {
    const near = this.activeFile
    const language = ideLanguage(near?.language ?? '')
    const extension = /\.([\w-]+)$/.exec(near?.path ?? '')?.[1] ?? 'txt'
    this.files = [...this.files, { path: freeIdePath(this.files, near?.path ?? '', 'nuevo', extension), language: language.id, code: '' }]
    this.modelSets[this.project] = [...this.models, ...this.createModels(this.files.slice(-1))]
    this.open(this.files.length - 1)
    this.commit()
    this.pathField.focus()
    this.pathField.select()
  }

  private removeActive(): void {
    if (this.files.length <= 1) return
    const index = this.active
    this.files = this.files.filter((_, position) => position !== index)
    this.models[index]?.dispose()
    this.modelSets[this.project] = this.models.filter((_, position) => position !== index)
    this.active = Math.max(0, index - 1)
    this.commit()
    this.render()
    this.showActive()
  }

  private renameActive(path: string): void {
    const file = this.activeFile
    const clean = pathSegments(path).join('/')
    if (!file || clean === file.path) {
      syncField(this.pathField, file?.path ?? '')
      return
    }
    this.files = this.files.map((candidate, index) => (index === this.active ? { ...candidate, path: clean } : candidate))
    this.commit()
    this.render()
  }

  private setLanguage(language: string): void {
    const file = this.activeFile
    if (!file || file.language === language) return
    this.files = this.files.map((candidate, index) => (index === this.active ? { ...candidate, language } : candidate))
    const model = this.models[this.active]
    if (this.monaco && model) this.monaco.editor.setModelLanguage(model, monacoLanguageOf(ideLanguage(language).monaco))
    this.commit()
    this.render()
  }

  private setCode(code: string): void {
    const file = this.activeFile
    if (!file || file.code === code) return
    this.files = this.files.map((candidate, index) => (index === this.active ? { ...candidate, code } : candidate))
    this.commitSoon()
  }

  private async copyActive(button: HTMLButtonElement): Promise<void> {
    const label = button.querySelector('span:last-child')
    try {
      await navigator.clipboard.writeText(this.activeFile?.code ?? '')
      if (label) label.textContent = 'Copiado'
    } catch {
      if (label) label.textContent = 'No se pudo copiar'
    }
    window.setTimeout(() => { if (label) label.textContent = 'Copiar' }, 1600)
  }

  // ---------- Drawing ----------

  private render(): void {
    this.renderVariants()
    this.tree.replaceChildren(...this.treeItems(ideTree(this.files)))
    const file = this.activeFile
    syncField(this.pathField, file?.path ?? '')
    const language = ideLanguage(file?.language ?? '')
    // A language the selector does not list stays selected under its own name.
    if (![...this.languageSelect.options].some((option) => option.value === language.id)) {
      this.languageSelect.append(el('option', { text: language.label, attrs: { value: language.id } }))
    }
    this.languageSelect.value = language.id
    this.removeButton.hidden = this.files.length <= 1
  }

  private renderVariants(): void {
    const tabs = this.projects.map((project, index) => {
      const selected = index === this.project
      const tab = textButton(ideProjectLabel(project, index), () => this.openProject(index), { className: 'notia-gb-ide__variant' })
      tab.setAttribute('role', 'tab')
      tab.setAttribute('aria-selected', String(selected))
      tab.tabIndex = selected ? 0 : -1
      tab.addEventListener('keydown', (event) => this.moveAmongProjects(event, index))
      return tab
    })
    this.variantTabs.replaceChildren(...tabs)
    syncField(this.variantField, this.projects[this.project]?.name ?? '')
    this.removeVariantButton.hidden = this.projects.length <= 1
  }

  private treeItems(nodes: IdeTreeNode[]): HTMLElement[] {
    return nodes.map((node) => {
      if (node.kind === 'file') {
        const current = node.index === this.active
        const button = el('button', {
          className: 'notia-gb-ide__file',
          attrs: { type: 'button', title: this.files[node.index]?.path || UNNAMED_FILE },
        }, [iconSpan('notia-page', 'notia-gb-icon', 14), el('span', { text: node.name })])
        if (current) button.setAttribute('aria-current', 'true')
        button.addEventListener('click', () => this.open(node.index))
        return el('li', { attrs: { role: 'treeitem', 'aria-selected': String(current) } }, [button])
      }
      const open = !this.collapsed.has(node.path)
      const toggle = el('button', {
        className: 'notia-gb-ide__folder',
        attrs: { type: 'button', 'aria-expanded': String(open) },
      }, [iconSpan(open ? 'notia-folder-open' : 'notia-folder', 'notia-gb-icon', 14), el('span', { text: node.name })])
      toggle.addEventListener('click', () => {
        if (open) this.collapsed.add(node.path)
        else this.collapsed.delete(node.path)
        this.render()
      })
      const children = el('ul', { attrs: { role: 'group' } }, this.treeItems(node.children))
      children.hidden = !open
      return el('li', { attrs: { role: 'treeitem', 'aria-expanded': String(open) } }, [toggle, children])
    })
  }

  // ---------- Code surface ----------

  private async mountEditor(): Promise<void> {
    let monaco: Monaco
    try {
      monaco = await loadMonaco()
    } catch {
      if (!this.destroyed) this.mountFallback()
      return
    }
    if (this.destroyed) return
    this.monaco = monaco
    const host = el('div', { className: 'notia-gb-ide__monaco' })
    this.surface.replaceChildren(host)
    applyIdeTheme(monaco, this.dom)
    this.watchTheme(monaco)
    this.modelSets = this.projects.map((project) => this.createModels(project.files))
    this.editor = monaco.editor.create(host, { ...IDE_EDITOR_OPTIONS, model: this.models[this.active] ?? null, ariaLabel: 'Código del archivo' })
    this.editor.onDidChangeModelContent(() => {
      const value = this.editor?.getModel()?.getValue()
      if (value !== undefined) this.setCode(value)
    })
    this.editor.onDidBlurEditorText(() => this.commit())
  }

  private mountFallback(): void {
    const area = el('textarea', { className: 'notia-gb-ide__fallback', attrs: { spellcheck: 'false', 'aria-label': 'Código del archivo' } })
    area.value = this.activeFile?.code ?? ''
    area.addEventListener('input', () => this.setCode(area.value))
    area.addEventListener('blur', () => this.commit())
    this.fallback = area
    this.surface.replaceChildren(el('p', { className: 'notia-gb-ide__status', text: 'No se pudo cargar Monaco: el código se edita como texto.' }), area)
  }

  private createModels(files: IdeFile[]): FileModel[] {
    const monaco = this.monaco
    if (!monaco) return []
    return files.map((file) => monaco.editor.createModel(file.code, monacoLanguageOf(ideLanguage(file.language).monaco)))
  }

  private rebuildModels(): void {
    if (!this.monaco) {
      if (this.fallback) this.fallback.value = this.activeFile?.code ?? ''
      return
    }
    const old = this.modelSets
    this.modelSets = this.projects.map((project) => this.createModels(project.files))
    this.editor?.setModel(this.models[this.active] ?? null)
    old.flat().forEach((model) => model.dispose())
  }

  private showActive(): void {
    if (this.fallback) {
      this.fallback.value = this.activeFile?.code ?? ''
      return
    }
    this.editor?.setModel(this.models[this.active] ?? null)
  }

  /** The colours follow the app's theme when it changes. */
  private watchTheme(monaco: Monaco): void {
    const shell = this.dom.closest('.notia-app-shell')
    if (!shell) return
    this.themeObserver = new MutationObserver(() => applyIdeTheme(monaco, this.dom))
    this.themeObserver.observe(shell, { attributes: true, attributeFilter: ['class'] })
  }
}
