import { gradeChoice, scoreChoice, type ChoiceGrade } from './quiz'

/*
 * How a reader answers the questions and exams of a note, in the editor and
 * on the public wiki alike. Both write the same data attributes and style
 * them their own way:
 *
 * - `[data-quiz-choice]` (`data-feedback`, `data-multiple`) holds
 *   `input[data-quiz-option]` (`data-correct` when the page knows it), each
 *   inside its `[data-quiz-row]`, a `[data-quiz-check]` button for several
 *   right answers, a `[data-quiz-ring]` for their grade and a
 *   `[data-quiz-result]` line.
 * - `[data-quiz-exam]` (`data-reveal`) holds questions, `[data-quiz-submit]`,
 *   `[data-quiz-retry]`, a `[data-quiz-ring]` and a `[data-quiz-score]` line.
 *
 * A ring shows a grade from 0 to 100 in `--quiz-score`, with `data-level`
 * `high`, `mid` or `low` for its colour.
 *
 * Marks go on the rows as `data-result`: `correct`, `wrong` or `missed`.
 * Inside an exam a question says nothing until the exam is sent.
 */

const RESULT_TEXT: Record<ChoiceGrade, string> = {
  correct: '¡Correcto!',
  incorrect: 'Incorrecto. Probá de nuevo.',
  unanswered: '',
}

const EXAM_RESULT_TEXT: Record<ChoiceGrade, string> = {
  correct: 'Correcta',
  incorrect: 'Incorrecta',
  unanswered: 'Sin responder',
}

const wired = new WeakSet<HTMLElement>()

function optionsOf(choice: Element): HTMLInputElement[] {
  return [...choice.querySelectorAll<HTMLInputElement>('input[data-quiz-option]')].filter((input) => input.closest('[data-quiz-choice]') === choice)
}

function examOf(choice: Element): HTMLElement | null {
  return choice.parentElement?.closest<HTMLElement>('[data-quiz-exam]') ?? null
}

function choicesOf(exam: Element): HTMLElement[] {
  return [...exam.querySelectorAll<HTMLElement>('[data-quiz-choice]')].filter((choice) => examOf(choice) === exam)
}

function own<T extends Element>(root: Element, selector: string, owner: string): T | null {
  return [...root.querySelectorAll<T>(selector)].find((element) => element.parentElement?.closest(owner) === root) ?? null
}

function rowOf(input: HTMLInputElement): HTMLElement | null {
  return input.closest<HTMLElement>('[data-quiz-row]')
}

/** Whether the page knows the right answers of the question. */
function knowsAnswers(choice: Element): boolean {
  const options = optionsOf(choice)
  return options.length > 0 && options.every((input) => input.dataset.correct === 'true' || input.dataset.correct === 'false')
}

function grade(choice: Element): ChoiceGrade {
  const options = optionsOf(choice)
  return gradeChoice(options.map((input) => input.dataset.correct === 'true'), options.map((input) => input.checked))
}

function score(choice: Element): number {
  const options = optionsOf(choice)
  return scoreChoice(options.map((input) => input.dataset.correct === 'true'), options.map((input) => input.checked))
}

/** Shows a grade from 0 to 1 in the ring, or hides it with `null`. */
function showRing(ring: HTMLElement | null, grade: number | null): void {
  if (!ring) return
  if (grade === null) {
    ring.hidden = true
    ring.textContent = ''
    delete ring.dataset.level
    ring.style.removeProperty('--quiz-score')
    return
  }
  const percent = Math.round(grade * 100)
  ring.hidden = false
  ring.textContent = `${percent}%`
  ring.dataset.level = percent >= 70 ? 'high' : percent >= 40 ? 'mid' : 'low'
  ring.style.setProperty('--quiz-score', String(percent))
  ring.setAttribute('aria-label', `Nota: ${percent} de 100`)
}

function choiceRing(choice: Element): HTMLElement | null {
  return own<HTMLElement>(choice, '[data-quiz-ring]', '[data-quiz-choice]')
}

/** The exam's own ring, not one of its questions'. */
function examRing(exam: Element): HTMLElement | null {
  return [...exam.querySelectorAll<HTMLElement>('[data-quiz-ring]')].find((ring) => (
    ring.parentElement?.closest('[data-quiz-exam]') === exam && !exam.contains(ring.closest('[data-quiz-choice]'))
  )) ?? null
}

function setResult(choice: Element, text: string, grade: ChoiceGrade | null): void {
  const result = own<HTMLElement>(choice, '[data-quiz-result]', '[data-quiz-choice]')
  if (!result) return
  result.textContent = text
  if (grade) result.dataset.result = grade
  else delete result.dataset.result
}

function clearMarks(choice: Element): void {
  optionsOf(choice).forEach((input) => {
    const row = rowOf(input)
    if (row) delete row.dataset.result
  })
  setResult(choice, '', null)
  showRing(choiceRing(choice), null)
}

/** Marks the chosen options right or wrong; `missed` also marks the right ones left out. */
function markChoice(choice: Element, missed: boolean): void {
  optionsOf(choice).forEach((input) => {
    const row = rowOf(input)
    if (!row) return
    const correct = input.dataset.correct === 'true'
    if (input.checked) row.dataset.result = correct ? 'correct' : 'wrong'
    else if (missed && correct) row.dataset.result = 'missed'
    else delete row.dataset.result
  })
}

function onOptionChange(input: HTMLInputElement): void {
  const choice = input.closest<HTMLElement>('[data-quiz-choice]')
  if (!choice) return
  clearMarks(choice)
  // An exam grades when it is sent; several answers wait for «Comprobar».
  if (examOf(choice) || choice.dataset.multiple === 'true') return
  if (choice.dataset.feedback !== 'true' || !knowsAnswers(choice)) return
  const result = grade(choice)
  markChoice(choice, false)
  setResult(choice, RESULT_TEXT[result], result)
}

function onCheck(button: HTMLElement): void {
  const choice = button.closest<HTMLElement>('[data-quiz-choice]')
  if (!choice || examOf(choice) || !knowsAnswers(choice)) return
  const result = grade(choice)
  markChoice(choice, false)
  setResult(choice, result === 'unanswered' ? 'Elegí al menos una opción.' : RESULT_TEXT[result], result === 'unanswered' ? null : result)
  showRing(choiceRing(choice), result === 'unanswered' ? null : score(choice))
}

function setExamSent(exam: HTMLElement, sent: boolean): void {
  exam.dataset.sent = String(sent)
  const submit = own<HTMLElement>(exam, '[data-quiz-submit]', '[data-quiz-exam]')
  const retry = own<HTMLElement>(exam, '[data-quiz-retry]', '[data-quiz-exam]')
  if (submit) submit.hidden = sent
  if (retry) retry.hidden = !sent
  choicesOf(exam).forEach((choice) => optionsOf(choice).forEach((input) => { input.disabled = sent }))
}

function onSubmit(button: HTMLElement): void {
  const exam = button.closest<HTMLElement>('[data-quiz-exam]')
  if (!exam) return
  const choices = choicesOf(exam)
  const reveal = exam.dataset.reveal !== 'false'
  let right = 0
  let total = 0
  choices.forEach((choice) => {
    const result = grade(choice)
    const points = score(choice)
    if (result === 'correct') right += 1
    total += points
    clearMarks(choice)
    if (!reveal) return
    markChoice(choice, true)
    setResult(choice, EXAM_RESULT_TEXT[result], result)
    if (choice.dataset.multiple === 'true') showRing(choiceRing(choice), points)
  })
  const line = own<HTMLElement>(exam, '[data-quiz-score]', '[data-quiz-exam]')
  if (line) line.textContent = choices.length === 0 ? 'El examen no tiene preguntas.' : `Respondiste bien ${right} de ${choices.length}.`
  showRing(examRing(exam), choices.length === 0 ? null : total / choices.length)
  setExamSent(exam, true)
}

function onRetry(button: HTMLElement): void {
  const exam = button.closest<HTMLElement>('[data-quiz-exam]')
  if (!exam) return
  choicesOf(exam).forEach((choice) => {
    optionsOf(choice).forEach((input) => { input.checked = false })
    clearMarks(choice)
  })
  const line = own<HTMLElement>(exam, '[data-quiz-score]', '[data-quiz-exam]')
  if (line) line.textContent = ''
  showRing(examRing(exam), null)
  setExamSent(exam, false)
}

/** Answers the questions and exams inside `root`, now and later added; once per root. */
export function wireQuizzes(root: HTMLElement): void {
  if (wired.has(root)) return
  wired.add(root)
  root.addEventListener('change', (event) => {
    const input = event.target
    if (input instanceof HTMLInputElement && input.hasAttribute('data-quiz-option')) onOptionChange(input)
  })
  root.addEventListener('click', (event) => {
    const target = event.target instanceof Element ? event.target : null
    const button = target?.closest<HTMLElement>('[data-quiz-check], [data-quiz-submit], [data-quiz-retry]')
    if (!button || !root.contains(button)) return
    if (button.hasAttribute('data-quiz-check')) onCheck(button)
    else if (button.hasAttribute('data-quiz-submit')) onSubmit(button)
    else onRetry(button)
  })
}

/** Gives the options of each question of `root` a group name of their own, so one radio unchecks the others. */
export function nameQuizOptions(root: ParentNode, prefix: string): void {
  root.querySelectorAll<HTMLElement>('[data-quiz-choice]').forEach((choice, index) => {
    optionsOf(choice).forEach((input) => { input.name = `${prefix}-${index}` })
  })
}
