import { describe, expect, it } from 'vitest'
import { gradeChoice, isMultipleChoice, parseChoiceOptions, scoreChoice, writeChoice } from './quiz'

describe('multiple choice', () => {
  it('grades a question right only with exactly the right options', () => {
    expect(gradeChoice([false, true], [false, true])).toBe('correct')
    expect(gradeChoice([false, true], [true, false])).toBe('incorrect')
    expect(gradeChoice([true, true, false], [true, false, false])).toBe('incorrect')
    expect(gradeChoice([true, true, false], [true, true, true])).toBe('incorrect')
    expect(gradeChoice([true, false], [false, false])).toBe('unanswered')
  })

  it('scores the share answered right, each wrong choice taking one away', () => {
    expect(scoreChoice([false, true], [false, true])).toBe(1)
    expect(scoreChoice([false, true], [true, false])).toBe(0)
    expect(scoreChoice([true, true, true, false], [true, true, false, false])).toBeCloseTo(2 / 3)
    expect(scoreChoice([true, true, false, false], [true, false, true, false])).toBe(0)
    expect(scoreChoice([true, true, false], [true, true, true])).toBe(0.5)
    expect(scoreChoice([false, false], [true, false])).toBe(0)
  })

  it('has several answers when more than one option is right', () => {
    expect(isMultipleChoice([{ text: 'a', correct: true }, { text: 'b', correct: false }])).toBe(false)
    expect(isMultipleChoice([{ text: 'a', correct: true }, { text: 'b', correct: true }])).toBe(true)
  })

  it('reads only well formed options', () => {
    expect(parseChoiceOptions('[{"text":"a","correct":true},{"text":3},null]')).toEqual([{ text: 'a', correct: true }, { text: '', correct: false }])
    expect(parseChoiceOptions('no')).toEqual([])
    expect(parseChoiceOptions(undefined)).toEqual([])
  })

  it('writes options on one line each and leaves out the empty ones', () => {
    expect(writeChoice('¿Cuál?', [{ text: 'uno\ndos', correct: true }, { text: ' ', correct: false }, { text: 'tres', correct: false }], true))
      .toBe('{% choice %}\n¿Cuál?\n\n- [x] uno dos\n- [ ] tres\n{% endchoice %}')
    expect(writeChoice('', [], false)).toBe('{% choice feedback="false" %}\n\n{% endchoice %}')
  })

  it('uses other bullets when the question ends with a list', () => {
    expect(writeChoice('Elegí:\n\n- algo', [{ text: 'a', correct: true }], true)).toBe('{% choice %}\nElegí:\n\n- algo\n\n* [x] a\n{% endchoice %}')
  })
})
