/*
 * Multiple choice questions and exams, as the note keeps them. A question is
 * `{% choice %}` with its text and a task list of options, where the checked
 * ones are the right answers:
 *
 *   {% choice %}
 *   ¿Qué imprime `1 + 1`?
 *
 *   - [ ] 11
 *   - [x] 2
 *   {% endchoice %}
 *
 * `feedback="false"` hides whether a choice is right. `{% exam %}` holds
 * several questions (and any other block) and grades them when it is sent;
 * `reveal="false"` shows only the score, not which answers were right.
 * Inside it, `{% exercise title="…" %}` groups a statement (any Markdown)
 * with the questions about it, so several exercises make one exam.
 * GitBook shows the tags as text and the options as a task list.
 */

export interface ChoiceOption {
  /** Markdown of one line. */
  text: string
  correct: boolean
}

export type ChoiceGrade = 'correct' | 'incorrect' | 'unanswered'

export function parseChoiceOptions(value: unknown): ChoiceOption[] {
  if (typeof value !== 'string') return []
  try {
    const parsed: unknown = JSON.parse(value)
    if (!Array.isArray(parsed)) return []
    return parsed.flatMap((option: unknown) => {
      if (!option || typeof option !== 'object') return []
      const { text, correct } = option as Record<string, unknown>
      return [{ text: typeof text === 'string' ? text : '', correct: correct === true }]
    })
  } catch {
    return []
  }
}

/** More than one right answer: the reader marks every one that applies. */
export function isMultipleChoice(options: ChoiceOption[]): boolean {
  return options.filter((option) => option.correct).length > 1
}

/** Right when exactly the right options are chosen. */
export function gradeChoice(correct: boolean[], selected: boolean[]): ChoiceGrade {
  if (!selected.some(Boolean)) return 'unanswered'
  return correct.every((isRight, index) => isRight === Boolean(selected[index])) ? 'correct' : 'incorrect'
}

/**
 * The share of the question answered right, from 0 to 1: each right option
 * chosen adds, each wrong one chosen takes one away. A question with one
 * right answer scores 1 or 0.
 */
export function scoreChoice(correct: boolean[], selected: boolean[]): number {
  const total = correct.filter(Boolean).length
  if (total === 0) return 0
  let hits = 0
  let misses = 0
  correct.forEach((isRight, index) => {
    if (!selected[index]) return
    if (isRight) hits += 1
    else misses += 1
  })
  return Math.max(0, (hits - misses) / total)
}

function oneLine(text: string): string {
  return text.replace(/\s*\r?\n\s*/g, ' ').trim()
}

/**
 * The question with its options. Options go on one line each; empty ones
 * are left out. A question that ends with a `-` list gets `*` options, so
 * the two lists do not merge.
 */
export function writeChoice(question: string, options: ChoiceOption[], feedback: boolean): string {
  const text = question.trim()
  const marker = /(^|\n)\s*-\s/.test(text.split(/\n\s*\n/).pop() ?? '') ? '*' : '-'
  const lines = options
    .map((option) => ({ ...option, text: oneLine(option.text) }))
    .filter((option) => option.text)
    .map((option) => `${marker} [${option.correct ? 'x' : ' '}] ${option.text}`)
  const body = [text, lines.join('\n')].filter(Boolean).join('\n\n')
  return `{% choice${feedback ? '' : ' feedback="false"'} %}\n${body}\n{% endchoice %}`
}
