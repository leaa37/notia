// @vitest-environment happy-dom
import { renderHook } from '@testing-library/react'
import { describe, expect, it } from 'vitest'
import { LONG_MARKDOWN_CHARS, useMarkdownBlocks } from './useMarkdownBlocks'

describe('useMarkdownBlocks', () => {
  it('parses here, at once, short texts and long ones without a worker', () => {
    const short = renderHook(() => useMarkdownBlocks('# Título\n\nTexto'))
    expect(short.result.current?.map((block) => block.type)).toEqual(['heading', 'paragraph'])

    const long = `${'Una línea de texto.\n'.repeat(Math.ceil(LONG_MARKDOWN_CHARS / 20))}\n- uno\n- dos`
    const parsed = renderHook(() => useMarkdownBlocks(long))
    expect(parsed.result.current?.at(-1)?.type).toBe('unordered-list')
  })
})
