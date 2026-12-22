import { memo, useMemo, useState, type ReactNode } from 'react'
import { Eye, EyeOff } from 'lucide-react'
import katex from 'katex'
import 'katex/dist/katex.min.css'
import type { MarkdownListItem } from './chatMarkdownBlocks'
import { useMarkdownBlocks } from './useMarkdownBlocks'
import { requestOpenWorkflow, workflowFromHref } from '../../../../modules/workflows/services/workflowNavigation'

interface ChatMarkdownMessageProps {
  source: string
}

interface InlineMathMatch {
  expression: string
  length: number
  displayMode: boolean
}

const URL_PROTOCOL_PATTERN = /^(https?|mailto|xmpp|tel):/i

function isSafeHref(href: string): boolean {
  return URL_PROTOCOL_PATTERN.test(href.trim())
}

function sanitizeUrl(href: string): string {
  const trimmed = href.trim()
  return isSafeHref(trimmed) ? trimmed : '#'
}

function renderLatexToHtml(expression: string, displayMode: boolean): string | null {
  try {
    return katex.renderToString(expression.trim(), {
      displayMode,
      throwOnError: false,
      strict: false,
      output: 'htmlAndMathml',
    })
  } catch {
    return null
  }
}

function ChatMath({ expression, displayMode }: { expression: string; displayMode: boolean }) {
  const [showSource, setShowSource] = useState(false)
  const html = useMemo(
    () => renderLatexToHtml(expression, displayMode),
    [displayMode, expression],
  )
  const className = `notia-chat-markdown-math-shell${displayMode ? ' notia-chat-markdown-math-shell--display' : ''}`
  const sourceLabel = showSource ? 'Ocultar fórmula LaTeX' : 'Mostrar fórmula LaTeX'
  const MathShell = displayMode ? 'div' : 'span'

  const content = showSource ? (
    displayMode ? (
      <pre className="notia-chat-markdown-math-source" aria-label="Fórmula LaTeX">
        <code>{expression}</code>
      </pre>
    ) : (
      <code className="notia-chat-markdown-math-source" aria-label="Fórmula LaTeX">
        {expression}
      </code>
    )
  ) : html ? (
    <span className="notia-chat-markdown-math-rendered" dangerouslySetInnerHTML={{ __html: html }} />
  ) : (
    <code className="notia-chat-markdown-math-fallback">{expression}</code>
  )

  return (
    <MathShell className={className} data-latex={expression}>
      <span className="notia-chat-markdown-math-content">{content}</span>
      <button
        type="button"
        className="notia-chat-markdown-math-toggle"
        aria-label={sourceLabel}
        aria-pressed={showSource}
        title={sourceLabel}
        onClick={() => setShowSource((current) => !current)}
      >
        {showSource ? <EyeOff size={16} aria-hidden="true" /> : <Eye size={16} aria-hidden="true" />}
      </button>
    </MathShell>
  )
}

function matchInlineMath(text: string): InlineMathMatch | null {
  if (text.startsWith('$$')) {
    const closingIndex = text.indexOf('$$', 2)
    if (closingIndex > 2) {
      return {
        expression: text.slice(2, closingIndex),
        length: closingIndex + 2,
        displayMode: true,
      }
    }
  }

  for (const [opening, closing, displayMode] of [
    ['\\(', '\\)', false],
    ['\\[', '\\]', true],
  ] as const) {
    if (!text.startsWith(opening)) continue
    const closingIndex = text.indexOf(closing, opening.length)
    if (closingIndex > opening.length) {
      return {
        expression: text.slice(opening.length, closingIndex),
        length: closingIndex + closing.length,
        displayMode,
      }
    }
  }

  // Pandoc's rule, so amounts are not formulas: the opening `$` is followed
  // by a non-space, the closing one follows a non-space and no digit comes
  // after it («($21.999) … ($1.530.000)» stays text; `$x^2$` is math).
  const inlineDollarMatch = text.match(/^\$(?![\s$])((?:\\.|[^$\n])*?[^\s\\$])\$(?!\d)/)
  if (inlineDollarMatch) {
    return {
      expression: inlineDollarMatch[1],
      length: inlineDollarMatch[0].length,
      displayMode: false,
    }
  }

  return null
}

function renderInlineMarkdown(text: string): ReactNode[] {
  const nodes: ReactNode[] = []
  let index = 0
  let key = 0

  while (index < text.length) {
    const remaining = text.slice(index)

    const linkMatch = remaining.match(/^\[([^\]]+)\]\(([^\s)]+)\)/)
    const workflow = linkMatch ? workflowFromHref(linkMatch[2]) : null
    if (linkMatch && workflow) {
      // The link Rust puts in a reply about a workflow: opens its editor.
      nodes.push(
        <button key={`inline-${key}`} type="button" className="notia-chat-markdown-link notia-chat-markdown-link--button" onClick={() => requestOpenWorkflow(workflow)}>
          {linkMatch[1]}
        </button>,
      )
      index += linkMatch[0].length
      key += 1
      continue
    }
    if (linkMatch) {
      const rawHref = linkMatch[2]
      nodes.push(
        <a
          key={`inline-${key}`}
          href={sanitizeUrl(rawHref)}
          target={isSafeHref(rawHref) ? '_blank' : undefined}
          rel={isSafeHref(rawHref) ? 'noreferrer' : undefined}
          className="notia-chat-markdown-link"
        >
          {linkMatch[1]}
        </a>,
      )
      index += linkMatch[0].length
      key += 1
      continue
    }

    const autoLinkMatch = remaining.match(/^<(https?:\/\/[^\s>]+)>/)
    if (autoLinkMatch) {
      const rawHref = autoLinkMatch[1]
      nodes.push(
        <a
          key={`inline-${key}`}
          href={sanitizeUrl(rawHref)}
          target="_blank"
          rel="noreferrer"
          className="notia-chat-markdown-link"
        >
          {rawHref}
        </a>,
      )
      index += autoLinkMatch[0].length
      key += 1
      continue
    }

    const boldMatch = remaining.match(/^\*\*([^*]+)\*\*/)
    if (boldMatch) {
      nodes.push(<strong key={`inline-${key}`}>{renderInlineMarkdown(boldMatch[1])}</strong>)
      index += boldMatch[0].length
      key += 1
      continue
    }

    const italicMatch = remaining.match(/^\*([^*]+)\*/)
    if (italicMatch) {
      nodes.push(<em key={`inline-${key}`}>{renderInlineMarkdown(italicMatch[1])}</em>)
      index += italicMatch[0].length
      key += 1
      continue
    }

    const codeMatch = remaining.match(/^`([^`]+)`/)
    if (codeMatch) {
      nodes.push(<code key={`inline-${key}`}>{codeMatch[1]}</code>)
      index += codeMatch[0].length
      key += 1
      continue
    }

    const mathMatch = matchInlineMath(remaining)
    if (mathMatch) {
      nodes.push(
        <ChatMath
          key={`inline-${key}`}
          expression={mathMatch.expression}
          displayMode={mathMatch.displayMode}
        />,
      )
      index += mathMatch.length
      key += 1
      continue
    }

    const nextTokenIndexes = [
      remaining.indexOf('['),
      remaining.indexOf('**'),
      remaining.indexOf('*'),
      remaining.indexOf('`'),
      remaining.indexOf('<'),
      remaining.indexOf('$'),
      remaining.indexOf('\\('),
      remaining.indexOf('\\['),
    ].filter((candidate) => candidate >= 0)

    const nextIndex = nextTokenIndexes.length > 0 ? Math.min(...nextTokenIndexes) : -1
    const plainText = nextIndex >= 0 ? remaining.slice(0, nextIndex) : remaining
    if (plainText) {
      nodes.push(plainText)
      index += plainText.length
      continue
    }

    nodes.push(remaining[0])
    index += 1
  }

  return nodes
}

function renderListItems(items: MarkdownListItem[], ordered: boolean): ReactNode {
  const ListTag = ordered ? 'ol' : 'ul'
  return (
    <ListTag>
      {items.map((item, itemIndex) => (
        <li key={`item-${itemIndex}`}>
          {renderInlineMarkdown(item.content)}
          {item.children.length > 0 ? renderListItems(item.children, ordered) : null}
        </li>
      ))}
    </ListTag>
  )
}

/*
 * Memoized: while an answer streams the thread renders on every chunk, and
 * the earlier messages must not be parsed again each time.
 */
export const ChatMarkdownMessage = memo(function ChatMarkdownMessage({ source }: ChatMarkdownMessageProps) {
  const blocks = useMarkdownBlocks(source)
  // A long text being parsed in the worker for the first time.
  if (!blocks) {
    return <div className="notia-chat-markdown"><p className="notia-chat-markdown-pending">{source}</p></div>
  }

  return (
    <div className="notia-chat-markdown">
      {blocks.map((block, index) => {
        if (block.type === 'heading') {
          const content = renderInlineMarkdown(block.content ?? '')
          const level = Math.min(6, Math.max(1, block.level ?? 2))
          if (level === 1) {
            return <h1 key={`block-${index}`}>{content}</h1>
          }
          if (level === 2) {
            return <h2 key={`block-${index}`}>{content}</h2>
          }
          if (level === 3) {
            return <h3 key={`block-${index}`}>{content}</h3>
          }
          if (level === 4) {
            return <h4 key={`block-${index}`}>{content}</h4>
          }
          if (level === 5) {
            return <h5 key={`block-${index}`}>{content}</h5>
          }
          return <h6 key={`block-${index}`}>{content}</h6>
        }

        if (block.type === 'unordered-list') {
          return (
            <div key={`block-${index}`} className="notia-chat-markdown-list">
              {renderListItems(block.items ?? [], false)}
            </div>
          )
        }

        if (block.type === 'ordered-list') {
          return (
            <div key={`block-${index}`} className="notia-chat-markdown-list">
              {renderListItems(block.items ?? [], true)}
            </div>
          )
        }

        if (block.type === 'code') {
          const language = block.language?.trim()
          return (
            <pre key={`block-${index}`} className="notia-chat-markdown-code">
              {language ? (
                <div className="notia-chat-markdown-code-language">{language}</div>
              ) : null}
              <code>{block.content ?? ''}</code>
            </pre>
          )
        }

        if (block.type === 'math') {
          return (
            <ChatMath
              key={`block-${index}`}
              expression={block.content ?? ''}
              displayMode
            />
          )
        }

        if (block.type === 'blockquote') {
          return (
            <blockquote key={`block-${index}`}>
              {(block.lines ?? []).map((line, lineIndex) => (
                <p key={`quote-${lineIndex}`}>{renderInlineMarkdown(line)}</p>
              ))}
            </blockquote>
          )
        }

        if (block.type === 'table' && block.rows && block.rows.length > 0) {
          return (
            <table key={`block-${index}`} className="notia-chat-markdown-table">
              <thead>
                <tr>
                  {block.rows[0].cells.map((cell, cellIndex) => (
                    <th
                      key={`header-${cellIndex}`}
                      style={cell.align ? { textAlign: cell.align } : undefined}
                    >
                      {renderInlineMarkdown(cell.content)}
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {block.rows.slice(1).map((row, rowIndex) => (
                  <tr key={`row-${rowIndex}`}>
                    {row.cells.map((cell, cellIndex) => (
                      <td
                        key={`cell-${rowIndex}-${cellIndex}`}
                        style={cell.align ? { textAlign: cell.align } : undefined}
                      >
                        {renderInlineMarkdown(cell.content)}
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          )
        }

        if (block.type === 'horizontal-rule') {
          return <hr key={`block-${index}`} className="notia-chat-markdown-rule" />
        }

        return (
          <p key={`block-${index}`}>
            {renderInlineMarkdown((block.lines ?? []).join('\n'))}
          </p>
        )
      })}
    </div>
  )
})
