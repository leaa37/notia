import { describe, expect, it } from 'vitest'
import { addNode, EMPTY_WORKFLOW, moveNode, removeNode, setNodeKind, updateNode } from './workflowDraft'

const three = [1, 2, 3].reduce((workflow) => addNode(workflow, 'step'), EMPTY_WORKFLOW)

describe('workflow draft', () => {
  it('links each new step to the one that ended the workflow', () => {
    expect(three.start).toBe('paso-1')
    expect(three.nodes.map((node) => node.next)).toEqual(['paso-2', 'paso-3', null])
  })

  it('gives a new node an id nobody has', () => {
    const without = removeNode(three, 'paso-2')
    expect(addNode(without, 'decision').nodes.map((node) => node.id)).toEqual(['paso-1', 'paso-3', 'paso-4'])
  })

  it('joins what led to a removed step with what followed it', () => {
    const removed = removeNode(three, 'paso-2')
    expect(removed.nodes.map((node) => [node.id, node.next])).toEqual([['paso-1', 'paso-3'], ['paso-3', null]])
    expect(removeNode(three, 'paso-1').start).toBe('paso-2')
    // A loop between two steps ends when one of them goes.
    const loop = updateNode(three, 'paso-3', { next: 'paso-2' })
    expect(removeNode(loop, 'paso-2').nodes.map((node) => node.next)).toEqual(['paso-3', null])
  })

  it('keeps where a step led as the first branch of the decision', () => {
    const decided = setNodeKind(three, 'paso-1', 'decision')
    expect(decided.nodes[0]).toMatchObject({ type: 'decision', branches: [{ label: 'Sí', next: 'paso-2' }, { label: 'No', next: null }] })
    expect(setNodeKind(decided, 'paso-1', 'step').nodes[0]).toMatchObject({ type: 'step', next: 'paso-2' })
  })

  it('sorts the list without touching the arrows', () => {
    const moved = moveNode(three, 0, 1)
    expect(moved.nodes.map((node) => node.id)).toEqual(['paso-2', 'paso-1', 'paso-3'])
    expect(moved.nodes[1].next).toBe('paso-2')
    expect(moveNode(three, 0, -1)).toBe(three)
  })
})
