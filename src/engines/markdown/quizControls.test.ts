// @vitest-environment happy-dom
import { describe, expect, it } from 'vitest'
import { nameQuizOptions, wireQuizzes } from './quizControls'

function choice(correct: boolean[], options: { feedback?: boolean; multiple?: boolean; known?: boolean } = {}): string {
  const { feedback = true, multiple = false, known = true } = options
  const rows = correct.map((right) => (
    `<label data-quiz-row><input type="${multiple ? 'checkbox' : 'radio'}" data-quiz-option${known ? ` data-correct="${right}"` : ''}></label>`
  )).join('')
  const check = multiple && feedback ? '<button type="button" data-quiz-check>Comprobar</button>' : ''
  const ring = multiple ? '<span data-quiz-ring hidden></span>' : ''
  return `<div data-quiz-choice data-feedback="${feedback}" data-multiple="${multiple}">${rows}${check}${ring}<p data-quiz-result></p></div>`
}

function mount(html: string): HTMLElement {
  const root = document.createElement('div')
  root.innerHTML = html
  document.body.append(root)
  wireQuizzes(root)
  nameQuizOptions(root, 'q')
  return root
}

function pick(root: HTMLElement, index: number): void {
  const input = root.querySelectorAll<HTMLInputElement>('input[data-quiz-option]')[index] as HTMLInputElement
  input.checked = !input.checked || input.type === 'radio'
  input.dispatchEvent(new Event('change', { bubbles: true }))
}

const results = (root: HTMLElement) => [...root.querySelectorAll<HTMLElement>('[data-quiz-row]')].map((row) => row.dataset.result ?? '')
const text = (root: HTMLElement, selector: string) => root.querySelector(selector)?.textContent ?? ''

describe('quiz controls', () => {
  it('says right away whether one answer is right', () => {
    const root = mount(choice([false, true]))
    pick(root, 0)
    expect(results(root)).toEqual(['wrong', ''])
    expect(text(root, '[data-quiz-result]')).toBe('Incorrecto. Probá de nuevo.')
    pick(root, 1)
    expect(results(root)).toEqual(['', 'correct'])
    expect(text(root, '[data-quiz-result]')).toBe('¡Correcto!')
  })

  it('says nothing when the question gives no feedback', () => {
    const root = mount(choice([false, true], { feedback: false, known: false }))
    pick(root, 0)
    expect(results(root)).toEqual(['', ''])
    expect(text(root, '[data-quiz-result]')).toBe('')
  })

  it('checks several answers with «Comprobar»', () => {
    const root = mount(choice([true, true, false], { multiple: true }))
    pick(root, 0)
    expect(results(root)).toEqual(['', '', ''])
    root.querySelector<HTMLButtonElement>('[data-quiz-check]')?.click()
    expect(text(root, '[data-quiz-result]')).toBe('Incorrecto. Probá de nuevo.')
    pick(root, 1)
    root.querySelector<HTMLButtonElement>('[data-quiz-check]')?.click()
    expect(results(root)).toEqual(['correct', 'correct', ''])
    expect(text(root, '[data-quiz-result]')).toBe('¡Correcto!')
    const ring = root.querySelector<HTMLElement>('[data-quiz-ring]') as HTMLElement
    expect([ring.hidden, ring.textContent, ring.dataset.level, ring.style.getPropertyValue('--quiz-score')]).toEqual([false, '100%', 'high', '100'])
    pick(root, 2)
    // Changing the answer hides the grade until it is checked again.
    expect(ring.hidden).toBe(true)
    root.querySelector<HTMLButtonElement>('[data-quiz-check]')?.click()
    expect([ring.textContent, ring.dataset.level]).toEqual(['50%', 'mid'])
  })

  it('grades an exam when it is sent, and starts again', () => {
    const exam = (reveal: boolean) => mount(
      `<div data-quiz-exam data-reveal="${reveal}">${choice([true, false], { feedback: false })}${choice([false, true], { feedback: false })}${choice([true, false], { feedback: false })}`
      + `${choice([true, true, false], { feedback: false, multiple: true })}`
      + '<button type="button" data-quiz-submit>Enviar</button><button type="button" data-quiz-retry hidden>Reintentar</button><span data-quiz-ring id="exam-ring" hidden></span><p data-quiz-score></p></div>',
    )
    const root = exam(true)
    pick(root, 0)
    pick(root, 2)
    pick(root, 6)
    expect(results(root)).toEqual(['', '', '', '', '', '', '', '', ''])
    root.querySelector<HTMLButtonElement>('[data-quiz-submit]')?.click()
    expect(text(root, '[data-quiz-score]')).toBe('Respondiste bien 1 de 4.')
    expect(results(root)).toEqual(['correct', '', 'wrong', 'missed', 'missed', '', 'correct', 'missed', ''])
    expect([...root.querySelectorAll('[data-quiz-result]')].map((result) => result.textContent)).toEqual(['Correcta', 'Incorrecta', 'Sin responder', 'Incorrecta'])
    // The exam's grade adds half of the question with two right answers: 1.5 of 4.
    const examRing = root.querySelector<HTMLElement>('#exam-ring') as HTMLElement
    expect([examRing.hidden, examRing.textContent, examRing.dataset.level]).toEqual([false, '38%', 'low'])
    expect(root.querySelector<HTMLElement>('[data-quiz-choice] [data-quiz-ring]')?.textContent).toBe('50%')
    expect([...root.querySelectorAll<HTMLInputElement>('input')].every((input) => input.disabled)).toBe(true)
    root.querySelector<HTMLButtonElement>('[data-quiz-retry]')?.click()
    expect([...root.querySelectorAll<HTMLInputElement>('input')].some((input) => input.checked || input.disabled)).toBe(false)
    expect(text(root, '[data-quiz-score]')).toBe('')
    expect(examRing.hidden).toBe(true)
    expect(root.querySelector<HTMLButtonElement>('[data-quiz-submit]')?.hidden).toBe(false)

    const scoreOnly = exam(false)
    pick(scoreOnly, 0)
    scoreOnly.querySelector<HTMLButtonElement>('[data-quiz-submit]')?.click()
    expect(text(scoreOnly, '[data-quiz-score]')).toBe('Respondiste bien 1 de 4.')
    expect(results(scoreOnly)).toEqual(['', '', '', '', '', '', '', '', ''])
    expect(scoreOnly.querySelector<HTMLElement>('#exam-ring')?.textContent).toBe('25%')
    expect(scoreOnly.querySelector<HTMLElement>('[data-quiz-choice] [data-quiz-ring]')?.hidden).toBe(true)
  })

  it('grades the questions of the exercises of an exam', () => {
    const root = mount(
      `<div data-quiz-exam data-reveal="true"><section>Ejercicio 1${choice([true, false], { feedback: false })}</section>`
      + `<section>Ejercicio 2${choice([false, true], { feedback: false })}</section>`
      + '<button type="button" data-quiz-submit>Enviar</button><span data-quiz-ring id="exam-ring" hidden></span><p data-quiz-score></p></div>',
    )
    pick(root, 0)
    root.querySelector<HTMLButtonElement>('[data-quiz-submit]')?.click()
    expect(text(root, '[data-quiz-score]')).toBe('Respondiste bien 1 de 2.')
    expect(root.querySelector('#exam-ring')?.textContent).toBe('50%')
  })

  it('groups the radio buttons of each question', () => {
    const root = mount(choice([true, false]) + choice([true, false]))
    expect([...root.querySelectorAll<HTMLInputElement>('input')].map((input) => input.name)).toEqual(['q-0', 'q-0', 'q-1', 'q-1'])
  })
})
