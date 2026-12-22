import type { Node as ProseMirrorNode } from '@milkdown/kit/prose/model'
import { TextSelection } from '@milkdown/kit/prose/state'
import type { EditorView, NodeView } from '@milkdown/kit/prose/view'
import { isMultipleChoice, parseChoiceOptions, type ChoiceOption } from '../../../../../engines/markdown/quiz'
import { wireQuizzes } from '../../../../../engines/markdown/quizControls'
import { GitbookContainerView, type GetPos } from './gitbookBlockViews'
import { controls, el, field, iconButton, iconSpan, setNodeAttrs, switchButton, syncField, textButton } from './gitbookDom'
import { buildExercise } from './gitbookMenu'
import type { GitbookViewEnvironment } from './gitbookViewEnvironment'

/*
 * The multiple choice and exam blocks in the editor. A question is answered
 * here as on the public wiki (`quizControls.ts` does both): its options are
 * real radio buttons or checkboxes, and right or wrong shows when the
 * question gives feedback or its exam is sent. «Editar» opens the question's
 * text, its options with the right ones marked and whether it says if the
 * answer is right; every change goes back to the node's attributes. An
 * exam can hold exercises: a title, the statement under it and the
 * questions about it.
 */

let choiceCount = 0

/** A button the page's quiz controls answer, that keeps the editor's selection. */
function quizButton(label: string, attribute: string, className: string): HTMLButtonElement {
  const button = el('button', { className: `notia-gb-text-button ${className}`, text: label, attrs: { type: 'button', [attribute]: '' } })
  button.addEventListener('mousedown', (event) => event.preventDefault())
  return button
}

/** Where the quiz controls show a grade; hidden until there is one. */
function gradeRing(className: string): HTMLElement {
  const ring = el('span', { className: `notia-gb-quiz-ring ${className}`, attrs: { 'data-quiz-ring': '', role: 'img' } })
  ring.hidden = true
  return ring
}

interface OptionRow {
  row: HTMLElement
  correct: HTMLInputElement
  text: HTMLInputElement | HTMLTextAreaElement
}

export class ChoiceView implements NodeView {
  dom: HTMLElement
  private node: ProseMirrorNode
  private readonly name = `notia-choice-${(choiceCount += 1)}`
  private editing: boolean
  private rendered = ''
  private unmounts: Array<() => void> = []
  private editButton: HTMLButtonElement
  private preview: HTMLElement
  private form: HTMLElement
  private questionField: HTMLInputElement | HTMLTextAreaElement
  private rowsHost: HTMLElement
  private rows: OptionRow[] = []
  private feedbackSwitch: HTMLButtonElement

  constructor(node: ProseMirrorNode, private view: EditorView, private getPos: GetPos, private env: GitbookViewEnvironment) {
    this.node = node
    const options = parseChoiceOptions(node.attrs.options)
    this.editing = !String(node.attrs.question).trim() && options.every((option) => !option.text.trim())
    this.dom = el('div', { className: 'notia-gb notia-gb-atom notia-gb-choice', attrs: { contenteditable: 'false', 'data-quiz-choice': '' } })
    this.editButton = textButton('Editar', () => this.setEditing(!this.editing), { icon: 'notia-edit', className: 'notia-gb-choice__edit' })
    this.preview = el('div', { className: 'notia-gb-choice__preview' })
    this.questionField = field(String(node.attrs.question ?? ''), {
      label: 'Pregunta',
      placeholder: 'Escribí la pregunta (admite Markdown)',
      multiline: true,
      className: 'notia-gb-choice__question-field',
    }, (question) => this.setAttrs({ question }))
    this.rowsHost = el('div', { className: 'notia-gb-choice__rows' })
    this.feedbackSwitch = switchButton('Mostrar si la respuesta es correcta', node.attrs.feedback !== false, (feedback) => this.setAttrs({ feedback }), 'notia-gb-choice__feedback')
    this.form = controls('notia-gb-choice__form', [
      this.questionField,
      el('p', { className: 'notia-gb-choice__hint', text: 'Marcá las respuestas correctas. Con más de una, quien responde elige todas las que correspondan.' }),
      this.rowsHost,
      textButton('Opción', () => this.addOption(), { icon: 'notia-add', className: 'notia-gb-choice__add' }),
      this.feedbackSwitch,
    ])
    this.dom.append(
      controls('notia-gb-choice__header', [
        el('span', { className: 'notia-gb-choice__label' }, [iconSpan('notia-choice', 'notia-gb-icon', 14), el('span', { text: 'Multiple choice' })]),
        this.editButton,
      ]),
      this.preview,
      this.form,
    )
    wireQuizzes(view.dom)
    this.render()
  }

  update(node: ProseMirrorNode): boolean {
    if (node.type !== this.node.type) return false
    this.node = node
    this.render()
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
    this.unmounts.forEach((unmount) => unmount())
    this.unmounts = []
  }

  private get options(): ChoiceOption[] {
    return parseChoiceOptions(this.node.attrs.options)
  }

  private setAttrs(attrs: Record<string, unknown>): void {
    setNodeAttrs(this.view, this.getPos, this.node, attrs)
  }

  private setOptions(options: ChoiceOption[]): void {
    this.setAttrs({ options: JSON.stringify(options) })
  }

  private setEditing(editing: boolean): void {
    this.editing = editing
    this.render()
    if (editing) this.questionField.focus()
  }

  private render(): void {
    const options = this.options
    const feedback = this.node.attrs.feedback !== false
    this.dom.dataset.feedback = String(feedback)
    this.dom.dataset.multiple = String(isMultipleChoice(options))
    this.dom.dataset.editing = String(this.editing)
    this.form.hidden = !this.editing
    this.editButton.setAttribute('aria-expanded', String(this.editing))
    const label = this.editButton.querySelector('span:last-child')
    if (label) label.textContent = this.editing ? 'Listo' : 'Editar'
    syncField(this.questionField, String(this.node.attrs.question ?? ''))
    this.feedbackSwitch.setAttribute('aria-checked', String(feedback))
    this.renderRows(options)
    const key = JSON.stringify(this.node.attrs)
    if (key !== this.rendered) {
      this.rendered = key
      this.renderPreview(options, feedback)
    }
  }

  /** The question as the reader answers it. */
  private renderPreview(options: ChoiceOption[], feedback: boolean): void {
    this.unmounts.forEach((unmount) => unmount())
    this.unmounts = []
    const multiple = isMultipleChoice(options)
    const question = String(this.node.attrs.question ?? '').trim()
    const questionHost = el('div', { className: 'notia-gb-choice__question' })
    if (question) this.unmounts.push(this.env.renderMarkdown(questionHost, question))
    else questionHost.append(el('p', { className: 'notia-gb-choice__empty', text: 'Pregunta sin texto' }))
    const list = el('ul', { className: 'notia-gb-choice__options', attrs: { role: multiple ? 'group' : 'radiogroup', 'aria-label': question || 'Opciones' } })
    options.filter((option) => option.text.trim()).forEach((option) => {
      const input = el('input', {
        className: 'notia-gb-choice__input',
        attrs: { type: multiple ? 'checkbox' : 'radio', name: this.name, 'data-quiz-option': '', 'data-correct': String(option.correct) },
      })
      const text = el('span', { className: 'notia-gb-choice__text' })
      this.unmounts.push(this.env.renderMarkdown(text, option.text))
      list.append(el('li', {}, [el('label', { className: 'notia-gb-choice__option', attrs: { 'data-quiz-row': '' } }, [input, text])]))
    })
    if (list.childElementCount === 0) list.append(el('li', { className: 'notia-gb-choice__empty', text: 'Sin opciones: tocá «Editar» para agregarlas.' }))
    const footer = el('div', { className: 'notia-gb-choice__footer' }, [
      multiple && feedback ? quizButton('Comprobar', 'data-quiz-check', 'notia-gb-choice__check') : null,
      multiple ? gradeRing('notia-gb-choice__ring') : null,
      el('p', { className: 'notia-gb-choice__result', attrs: { 'data-quiz-result': '', role: 'status', 'aria-live': 'polite' } }),
    ])
    this.preview.replaceChildren(questionHost, ...(multiple ? [el('p', { className: 'notia-gb-choice__hint', text: 'Elegí todas las que correspondan.' })] : []), list, footer)
  }

  /** The option fields; rebuilt only when options come or go, so typing keeps its place. */
  private renderRows(options: ChoiceOption[]): void {
    if (this.rows.length === options.length) {
      options.forEach((option, index) => {
        const row = this.rows[index]
        if (!row) return
        row.correct.checked = option.correct
        syncField(row.text, option.text)
      })
      return
    }
    this.rows = options.map((option, index) => {
      const correct = el('input', { className: 'notia-gb-choice__correct', attrs: { type: 'checkbox', 'aria-label': `Opción ${index + 1} correcta`, title: 'Respuesta correcta' } })
      correct.checked = option.correct
      correct.addEventListener('change', () => this.changeOption(index, { correct: correct.checked }))
      const text = field(option.text, { label: `Opción ${index + 1}`, placeholder: `Opción ${index + 1}` }, (value) => this.changeOption(index, { text: value }))
      const row = el('div', { className: 'notia-gb-choice__row' }, [
        correct,
        text,
        iconButton('notia-remove', `Quitar la opción ${index + 1}`, () => this.removeOption(index), 'notia-gb-choice__remove'),
      ])
      return { row, correct, text }
    })
    this.rowsHost.replaceChildren(...this.rows.map(({ row }) => row))
  }

  private changeOption(index: number, change: Partial<ChoiceOption>): void {
    this.setOptions(this.options.map((option, current) => (current === index ? { ...option, ...change } : option)))
  }

  private addOption(): void {
    this.setOptions([...this.options, { text: '', correct: false }])
    this.rows[this.rows.length - 1]?.text.focus()
  }

  private removeOption(index: number): void {
    this.setOptions(this.options.filter((_, current) => current !== index))
  }
}

export class ExamView extends GitbookContainerView {
  private titleField: HTMLInputElement | HTMLTextAreaElement
  private revealSwitch: HTMLButtonElement

  constructor(node: ProseMirrorNode, view: EditorView, getPos: GetPos, env: GitbookViewEnvironment) {
    super(node, view, getPos, env, 'notia-gb-exam')
    this.dom.setAttribute('data-quiz-exam', '')
    this.titleField = field(String(node.attrs.title ?? ''), { label: 'Título del examen', placeholder: 'Título del examen', className: 'notia-gb-exam__title' }, (title) => this.setAttrs({ title }))
    this.revealSwitch = switchButton('Al enviar, mostrar las correctas', node.attrs.reveal !== false, (reveal) => this.setAttrs({ reveal }), 'notia-gb-exam__reveal')
    const retry = quizButton('Reintentar', 'data-quiz-retry', 'notia-gb-exam__retry')
    retry.hidden = true
    this.dom.append(
      controls('notia-gb-exam__header', [
        iconSpan('notia-exam', 'notia-gb-icon', 14),
        this.titleField,
        textButton('Ejercicio', () => this.addExercise(), { icon: 'notia-add', className: 'notia-gb-exam__add-exercise' }),
        this.revealSwitch,
      ]),
      this.contentDOM,
      controls('notia-gb-exam__footer', [
        quizButton('Enviar', 'data-quiz-submit', 'notia-gb-exam__submit'),
        retry,
        gradeRing('notia-gb-exam__ring'),
        el('p', { className: 'notia-gb-exam__score', attrs: { 'data-quiz-score': '', role: 'status', 'aria-live': 'polite' } }),
      ]),
    )
    wireQuizzes(view.dom)
    this.render()
  }

  render(): void {
    const reveal = this.node.attrs.reveal !== false
    this.dom.dataset.reveal = String(reveal)
    syncField(this.titleField, String(this.node.attrs.title ?? ''))
    this.revealSwitch.setAttribute('aria-checked', String(reveal))
  }

  /** Adds an exercise at the end of the exam and moves to its statement. */
  private addExercise(): void {
    const pos = this.getPos()
    const exercise = buildExercise(this.view.state.schema)
    if (pos === undefined || !exercise) return
    const at = pos + this.node.nodeSize - 1
    const tr = this.view.state.tr.insert(at, exercise)
    tr.setSelection(TextSelection.near(tr.doc.resolve(at + 2)))
    this.view.dispatch(tr.scrollIntoView())
    this.view.focus()
  }
}

export class ExerciseView extends GitbookContainerView {
  private titleField: HTMLInputElement | HTMLTextAreaElement

  constructor(node: ProseMirrorNode, view: EditorView, getPos: GetPos, env: GitbookViewEnvironment) {
    super(node, view, getPos, env, 'notia-gb-exercise')
    this.titleField = field(String(node.attrs.title ?? ''), {
      label: 'Título del ejercicio',
      placeholder: 'Título del ejercicio (debajo va el enunciado)',
      className: 'notia-gb-exercise__title',
    }, (title) => this.setAttrs({ title }))
    this.dom.append(controls('notia-gb-exercise__header', [iconSpan('notia-exercise', 'notia-gb-icon', 14), this.titleField]), this.contentDOM)
    this.render()
  }

  render(): void {
    syncField(this.titleField, String(this.node.attrs.title ?? ''))
  }
}
