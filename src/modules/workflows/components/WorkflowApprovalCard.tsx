import { useState } from 'react'
import { Check, CheckCheck, X } from 'lucide-react'
import { NotiaButton } from '../../../components/common/NotiaButton'
import type { ApprovalAnswer, ApprovalView } from '../types/workflowsTypes'

interface WorkflowApprovalCardProps {
  workflow: string
  approval: ApprovalView
  busy: boolean
  onAnswer: (answer: ApprovalAnswer) => void
}

/** Lo que un nodo IA con herramientas que escriben pide confirmar en medio de una corrida. */
export function WorkflowApprovalCard({ workflow, approval, busy, onAnswer }: WorkflowApprovalCardProps) {
  const [text, setText] = useState('')
  const question = approval.kind === 'clarification'
  return (
    <section className="wf-approval" role="alertdialog" aria-labelledby={`wf-approval-${approval.id}`}>
      <p className="wf-approval__origin">Workflow «{workflow}» · nodo {approval.node}</p>
      <h3 id={`wf-approval-${approval.id}`}>{approval.title}</h3>
      {approval.detail ? <pre className="wf-approval__detail">{approval.detail}</pre> : null}
      {question && approval.options.length > 0 ? (
        <div className="wf-chips">
          {approval.options.map((option, index) => (
            <button key={option} type="button" className="wf-chip" disabled={busy} onClick={() => onAnswer({ choice: 'answer', optionIndex: index })}>{option}</button>
          ))}
        </div>
      ) : null}
      <label className="wf-field">
        <span>{question ? 'Respuesta' : 'Proponer otra cosa (opcional)'}</span>
        <input value={text} onChange={(event) => setText(event.target.value)} />
      </label>
      <div className="wf-approval__actions">
        {question ? (
          <NotiaButton type="button" variant="primary" size="sm" disabled={busy || !text.trim()} onClick={() => onAnswer({ choice: 'answer', text })}>Responder</NotiaButton>
        ) : (
          <>
            {text.trim() ? (
              <NotiaButton type="button" variant="secondary" size="sm" disabled={busy} onClick={() => onAnswer({ choice: 'propose', text })}>Proponer</NotiaButton>
            ) : null}
            <NotiaButton type="button" variant="primary" size="sm" disabled={busy} onClick={() => onAnswer({ choice: 'confirm' })}><Check size={14} /> Confirmar</NotiaButton>
            <NotiaButton type="button" variant="secondary" size="sm" disabled={busy} onClick={() => onAnswer({ choice: 'confirm-all' })}><CheckCheck size={14} /> Confirmar todos</NotiaButton>
            <NotiaButton type="button" variant="danger" size="sm" disabled={busy} onClick={() => onAnswer({ choice: 'cancel' })}><X size={14} /> Cancelar</NotiaButton>
          </>
        )}
      </div>
    </section>
  )
}
