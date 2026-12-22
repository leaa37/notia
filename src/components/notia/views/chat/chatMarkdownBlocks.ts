/**
 * Blocks of the Markdown of a chat answer or a reusable-content preview.
 * Pure (no React, no DOM), so it also runs in a Web Worker
 * (`chatMarkdown.worker.ts`) for long texts.
 */

export type MarkdownBlockType =
  | 'heading'
  | 'paragraph'
  | 'unordered-list'
  | 'ordered-list'
  | 'code'
  | 'math'
  | 'blockquote'
  | 'table'
  | 'horizontal-rule'

export interface MarkdownTableCell {
  content: string
  align: 'left' | 'center' | 'right' | null
}

export interface MarkdownTableRow {
  cells: MarkdownTableCell[]
  isHeader: boolean
}

export interface ParsedBlock {
  type: MarkdownBlockType
  level?: number
  lines?: string[]
  items?: MarkdownListItem[]
  language?: string
  content?: string
  rows?: MarkdownTableRow[]
}

export interface MarkdownListItem {
  content: string
  children: MarkdownListItem[]
}

function parseDisplayMathBlock(
  lines: string[],
  startIndex: number,
): { block: ParsedBlock; nextIndex: number } | null {
  const firstLine = lines[startIndex]?.trim() ?? ''
  const delimiter = firstLine === '$$' ? '$$' : firstLine === '\\[' ? '\\]' : null
  if (!delimiter) {
    const sameLineMatch = firstLine.match(/^\$\$([\s\S]+)\$\$$/)
    if (!sameLineMatch) return null
    return {
      block: { type: 'math', content: sameLineMatch[1] },
      nextIndex: startIndex + 1,
    }
  }

  const mathLines: string[] = []
  let index = startIndex + 1
  while (index < lines.length) {
    const line = lines[index] ?? ''
    if (line.trim() === delimiter) {
      return {
        block: { type: 'math', content: mathLines.join('\n') },
        nextIndex: index + 1,
      }
    }
    mathLines.push(line)
    index += 1
  }

  return null
}

function stripLeadingIndent(lines: string[]): string[] {
  const nonEmptyLines = lines.filter((line) => line.trim().length > 0)
  if (nonEmptyLines.length === 0) {
    return lines
  }

  const minIndent = Math.min(...nonEmptyLines.map((line) => {
    const match = line.match(/^(\s*)/)
    return match?.[1].length ?? 0
  }))

  if (minIndent === 0) {
    return lines
  }

  return lines.map((line) => line.slice(minIndent))
}

function parseListBlock(
  lines: string[],
  startIndex: number,
): { items: MarkdownListItem[]; nextIndex: number } {
  const items: MarkdownListItem[] = []
  let index = startIndex

  while (index < lines.length) {
    const line = lines[index] ?? ''
    const trimmedLine = line.trim()
    const listMarkerMatch = trimmedLine.match(/^([-*+]|\d+\.)\s+(.*)$/)
    if (!listMarkerMatch) {
      break
    }

    const itemIndent = line.length - line.trimStart().length
    const contentLines: string[] = [listMarkerMatch[2]]
    index += 1

    while (index < lines.length) {
      const nextLine = lines[index] ?? ''
      const nextTrimmed = nextLine.trim()
      if (!nextTrimmed) {
        index += 1
        continue
      }

      const nextIndent = nextLine.length - nextLine.trimStart().length
      const isSiblingListItem = /^([-*+]|\d+\.)\s+/.test(nextTrimmed)
      const isNestedList = /^([-*+]|\d+\.)\s+/.test(nextTrimmed) && nextIndent > itemIndent

      if (isSiblingListItem && !isNestedList) {
        break
      }
      if (nextIndent <= itemIndent) {
        break
      }

      contentLines.push(nextLine)
      index += 1
    }

    const normalizedContentLines = stripLeadingIndent(contentLines)
    const rootContent = normalizedContentLines[0] ?? ''
    const nestedLines = normalizedContentLines.slice(1)

    let children: MarkdownListItem[] = []
    if (nestedLines.length > 0) {
      const nestedResult = parseListBlock(nestedLines, 0)
      children = nestedResult.items
    }

    items.push({
      content: rootContent,
      children,
    })
  }

  return { items, nextIndex: index }
}

function parseTable(lines: string[], startIndex: number): { block: ParsedBlock; nextIndex: number } | null {
  const headerLine = lines[startIndex]?.trim() ?? ''
  const headerMatch = headerLine.match(/^\|?((?:[^|]*\|)+[^|]*)\|?$/)
  if (!headerMatch) {
    return null
  }

  const separatorIndex = startIndex + 1
  const separatorLine = lines[separatorIndex]?.trim() ?? ''
  const separatorMatch = separatorLine.match(/^\|?((?:\s*:?-+:?\s*\|)+\s*:?-+:?\s*)\|?$/)
  if (!separatorMatch) {
    return null
  }

  const headerCells = headerLine
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((cell) => cell.trim())

  const alignments = separatorLine
    .replace(/^\|/, '')
    .replace(/\|$/, '')
    .split('|')
    .map((cell) => {
      const trimmed = cell.trim()
      const left = trimmed.startsWith(':')
      const right = trimmed.endsWith(':')
      if (left && right) return 'center'
      if (right) return 'right'
      if (left) return 'left'
      return null
    })

  const rows: MarkdownTableRow[] = [
    {
      isHeader: true,
      cells: headerCells.map((content, index) => ({
        content,
        align: alignments[index] ?? null,
      })),
    },
  ]

  let index = separatorIndex + 1
  while (index < lines.length) {
    const rowLine = lines[index]?.trim() ?? ''
    if (!rowLine) {
      break
    }

    const rowMatch = rowLine.match(/^\|?((?:[^|]*\|)+[^|]*)\|?$/)
    if (!rowMatch) {
      break
    }

    const cells = rowLine
      .replace(/^\|/, '')
      .replace(/\|$/, '')
      .split('|')
      .map((cell) => cell.trim())

    rows.push({
      isHeader: false,
      cells: cells.map((content, cellIndex) => ({
        content,
        align: alignments[cellIndex] ?? null,
      })),
    })
    index += 1
  }

  return {
    block: { type: 'table', rows },
    nextIndex: index,
  }
}

export function parseMarkdownBlocks(source: string): ParsedBlock[] {
  const lines = source.replace(/\r\n/g, '\n').split('\n')
  const blocks: ParsedBlock[] = []
  let index = 0

  while (index < lines.length) {
    const line = lines[index] ?? ''
    const trimmedLine = line.trim()

    if (!trimmedLine) {
      index += 1
      continue
    }

    const codeFenceMatch = trimmedLine.match(/^```([\w-]+)?\s*$/)
    if (codeFenceMatch) {
      const language = codeFenceMatch[1]?.trim() ?? ''
      const codeLines: string[] = []
      index += 1
      while (index < lines.length && !lines[index]?.trim().startsWith('```')) {
        codeLines.push(lines[index] ?? '')
        index += 1
      }
      if (index < lines.length) {
        index += 1
      }
      const codeContent = codeLines.join('\n')
      blocks.push(
        ['latex', 'math', 'tex'].includes(language.toLowerCase())
          ? { type: 'math', content: codeContent }
          : { type: 'code', language, content: codeContent },
      )
      continue
    }

    const mathBlock = parseDisplayMathBlock(lines, index)
    if (mathBlock) {
      blocks.push(mathBlock.block)
      index = mathBlock.nextIndex
      continue
    }

    const headingMatch = trimmedLine.match(/^(#{1,6})\s+(.+)$/)
    if (headingMatch) {
      blocks.push({
        type: 'heading',
        level: headingMatch[1].length,
        content: headingMatch[2],
      })
      index += 1
      continue
    }

    if (/^---\s*$|^\*\*\*\s*$|^___\s*$/.test(trimmedLine)) {
      blocks.push({ type: 'horizontal-rule' })
      index += 1
      continue
    }

    const tableResult = parseTable(lines, index)
    if (tableResult) {
      blocks.push(tableResult.block)
      index = tableResult.nextIndex
      continue
    }

    if (/^>\s?/.test(trimmedLine)) {
      const quoteLines: string[] = []
      while (index < lines.length && /^>\s?/.test((lines[index] ?? '').trim())) {
        quoteLines.push((lines[index] ?? '').trim().replace(/^>\s?/, ''))
        index += 1
      }
      blocks.push({
        type: 'blockquote',
        lines: quoteLines,
      })
      continue
    }

    if (/^[-*+]\s+/.test(trimmedLine) || /^\d+\.\s+/.test(trimmedLine)) {
      const isOrdered = /^\d+\.\s+/.test(trimmedLine)
      const { items, nextIndex } = parseListBlock(lines, index)
      blocks.push({
        type: isOrdered ? 'ordered-list' : 'unordered-list',
        items,
      })
      index = nextIndex
      continue
    }

    const paragraphLines: string[] = [line]
    index += 1
    while (index < lines.length) {
      const nextLine = lines[index] ?? ''
      const nextTrimmed = nextLine.trim()
      if (
        !nextTrimmed
        || /^(#{1,6})\s+/.test(nextTrimmed)
        || /^```/.test(nextTrimmed)
        || /^>\s?/.test(nextTrimmed)
        || /^[-*+]\s+/.test(nextTrimmed)
        || /^\d+\.\s+/.test(nextTrimmed)
        || /^---\s*$|^\*\*\*\s*$|^___\s*$/.test(nextTrimmed)
        || /^\|?[^|]+\|/.test(nextTrimmed)
      ) {
        break
      }
      paragraphLines.push(nextLine)
      index += 1
    }
    blocks.push({
      type: 'paragraph',
      lines: paragraphLines,
    })
  }

  return blocks
}
