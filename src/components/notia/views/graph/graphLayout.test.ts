import { describe, expect, it } from 'vitest'
import { layoutGraph } from './graphLayout'

describe('layoutGraph', () => {
  it('places every note and keeps linked notes closer than unrelated ones', () => {
    const positions = layoutGraph({
      nodes: [
        { path: 'a.md', folder: '' },
        { path: 'b.md', folder: '' },
        { path: 'c.md', folder: 'Otra' },
        { path: 'd.md', folder: 'Otra' },
      ],
      links: [{ source: 'a.md', target: 'b.md' }],
      repulsion: 120,
      linkDistance: 40,
      cohesion: 10,
      aspect: 1,
      spread: 1,
      ticks: 120,
    })
    expect(Object.keys(positions).sort()).toEqual(['a.md', 'b.md', 'c.md', 'd.md'])
    const distance = (left: string, right: string) => Math.hypot(positions[left][0] - positions[right][0], positions[left][1] - positions[right][1])
    expect(distance('a.md', 'b.md')).toBeLessThan(distance('a.md', 'c.md'))
  })
})
