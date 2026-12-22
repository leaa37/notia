import { useState, type ReactNode } from 'react'
import { ArrowLeft, CheckCircle2, CircleDot, CircleX, Hourglass, MessageSquare, Pause, PauseCircle, Play, Square, Trash2, Zap } from 'lucide-react'
import { ChatMarkdownMessage } from '../../../components/notia/views/chat/ChatMarkdownMessage'
import type { AiTaskAnswer, AiTaskDetail, AiTaskStepView, AiTaskWaitView } from '../types/aiTasksTypes'
import { AiTaskApprovalCard } from './AiTaskApprovalCard'
import { AiTaskWorkflowGraph } from './AiTaskWorkflowGraph'

interface AiTaskDetailPanelProps {
  task: AiTaskDetail
  /** El thinking en vivo de la fase en curso; maneja su propio estado. */
  thinking?: ReactNode
  busy: boolean
  /** La parte del flujo de la que habla el chat lateral; `null` para toda la tarea. */
  focusedNode: string | null
  onFocusNode: (node: string | null) => void
  onOpenChat: () => void
  onBack: () => void
  onAnswer: (approvalId: string, answer: AiTaskAnswer) => void
  onCancel: () => void
  onPause: () => void
  onStepPause: (stepId: string, pause: boolean) => void
  onResume: () => void
  onDelete: () => void
}

function StepIcon({ step }: { step: AiTaskStepView }) {
  if (step.status === 'done') return <CheckCircle2 size={16} aria-hidden="true" />
  if (step.status === 'failed') return <CircleX size={16} aria-hidden="true" />
  if (step.status === 'waiting') return <Hourglass size={16} aria-hidden="true" />
  return <CircleDot size={16} aria-hidden="true" />
}

interface StepItemProps {
  step: AiTaskStepView
  focused: boolean
  busy: boolean
  onFocus: () => void
  onPause: (pause: boolean) => void
}

function StepItem({ step, focused, busy, onFocus, onPause }: StepItemProps) {
  const [open, setOpen] = useState(step.status === 'running' || step.status === 'waiting' || step.status === 'failed')
  return (
    <li className="ait-step" data-status={step.status} data-focused={focused}>
      <button
        type="button"
        className="ait-step__head"
        aria-expanded={open}
        onClick={() => {
          setOpen((current) => !current)
          onFocus()
        }}
      >
        <StepIcon step={step} />
        <span className="ait-step__number">{step.number}</span>
        <span className="ait-step__title">{step.title}</span>
        {step.pauseBefore ? <span className="ait-badge ait-badge--pause"><PauseCircle size={12} aria-hidden="true" /> Pausa acá</span> : null}
        <span className="ait-chip" data-status={step.status}>{step.statusLabel}</span>
      </button>
      {open ? (
        <div className="ait-step__body">
          <p className="ait-step__meta">{step.roundLabel}{step.agentLabel ? ` · Agente ${step.agentLabel}` : ''}{step.timeLabel ? ` · ${step.timeLabel}` : ''}</p>
          {step.canPauseBefore || step.pauseBefore ? (
            <button type="button" className="ait-button ait-step__pause" disabled={busy} aria-pressed={step.pauseBefore} onClick={() => onPause(!step.pauseBefore)}>
              <PauseCircle size={14} aria-hidden="true" /> {step.pauseBefore ? 'Quitar la pausa' : 'Pausar antes de este paso'}
            </button>
          ) : null}
          {step.detail ? <p className="ait-step__detail">{step.detail}</p> : null}
          {step.guidance.length > 0 ? <GuidanceList label="Tus indicaciones para este paso" items={step.guidance} /> : null}
          {step.notes.length > 0 ? (
            <ol className="ait-step__notes" aria-label="Avance del paso">
              {step.notes.map((note, index) => <li key={index}><ChatMarkdownMessage source={note} /></li>)}
            </ol>
          ) : null}
          {step.report ? <div className="ait-step__report"><ChatMarkdownMessage source={step.report} /></div> : null}
        </div>
      ) : null}
    </li>
  )
}

function GuidanceList({ label, items }: { label: string; items: string[] }) {
  return (
    <div className="ait-guidance">
      <p className="ait-guidance__label">{label}</p>
      <ul>
        {items.map((item, index) => <li key={index}>{item}</li>)}
      </ul>
    </div>
  )
}

/** De qué habla el chat lateral: la tarea o la parte del flujo que tocaste. */
function ChatFocusBar({ task, focusedNode, onFocusNode, onOpenChat }: Pick<AiTaskDetailPanelProps, 'task' | 'focusedNode' | 'onFocusNode' | 'onOpenChat'>) {
  return (
    <section className="ait-focus" aria-label="Chat de la tarea">
      <label className="ait-focus__field">
        <span>El chat lateral habla de</span>
        <select value={focusedNode ?? ''} onChange={(event) => onFocusNode(event.target.value || null)}>
          <option value="">Toda la tarea</option>
          {task.nodes.map((node) => <option key={node.id} value={node.id}>{node.label}</option>)}
        </select>
      </label>
      <button type="button" className="ait-button ait-button--primary" onClick={onOpenChat}>
        <MessageSquare size={14} aria-hidden="true" /> Hablar con el asistente
      </button>
      <p className="ait-focus__hint">Tocá un paso o un nodo del flujo para elegirlo. El chat no se guarda.</p>
    </section>
  )
}

function WaitCard({ wait }: { wait: AiTaskWaitView }) {
  return (
    <section className="ait-section ait-wait" aria-labelledby="ait-wait-title" role="status">
      <h3 id="ait-wait-title"><Hourglass size={14} aria-hidden="true" /> Esperando</h3>
      <p className="ait-wait__reason">{wait.reason}</p>
      <p className="ait-wait__meta">
        <span>{wait.kindLabel}</span>
        <span>{wait.sinceLabel}</span>
        {wait.nextLabel ? <span>{wait.nextLabel}</span> : null}
        <span>{wait.deadlineLabel}</span>
      </p>
      {wait.error ? <p className="ait-wait__error">{wait.error}</p> : null}
    </section>
  )
}

export function AiTaskDetailPanel({
  task,
  thinking = null,
  busy,
  focusedNode,
  onFocusNode,
  onOpenChat,
  onBack,
  onAnswer,
  onCancel,
  onPause,
  onStepPause,
  onResume,
  onDelete,
}: AiTaskDetailPanelProps) {
  const [confirmingDelete, setConfirmingDelete] = useState(false)
  const pending = task.pending

  return (
    <article className="ait-detail" aria-labelledby="ait-detail-title">
      <header className="ait-detail__header">
        <button type="button" className="ait-icon-button ait-detail__back" aria-label="Volver a la lista" onClick={onBack}>
          <ArrowLeft size={18} aria-hidden="true" />
        </button>
        <div className="ait-detail__heading">
          <h2 id="ait-detail-title">{task.title}</h2>
          <p className="ait-detail__meta">
            <span className="ait-chip" data-status={task.status}>{task.statusLabel}</span>
            <span>{task.phaseLabel}</span>
            <span>· {task.originLabel} · {task.createdLabel}</span>
            {task.approveAll ? <span className="ait-badge"><Zap size={12} aria-hidden="true" /> Aprobar todo</span> : null}
          </p>
        </div>
        <div className="ait-detail__actions">
          {task.canResume ? (
            <button type="button" className="ait-button ait-button--primary" disabled={busy} onClick={onResume}>
              <Play size={14} aria-hidden="true" /> {task.resumeLabel}
            </button>
          ) : null}
          {task.canPause ? (
            <button type="button" className="ait-button" disabled={busy} onClick={onPause}>
              <Pause size={14} aria-hidden="true" /> Pausar
            </button>
          ) : null}
          {task.canCancel ? (
            <button type="button" className="ait-button" disabled={busy} onClick={onCancel}>
              <Square size={14} aria-hidden="true" /> Cancelar
            </button>
          ) : null}
          {confirmingDelete ? (
            <>
              <button type="button" className="ait-button ait-button--danger" disabled={busy} onClick={onDelete}>Sí, borrar</button>
              <button type="button" className="ait-button" disabled={busy} onClick={() => setConfirmingDelete(false)}>No</button>
            </>
          ) : (
            <button type="button" className="ait-icon-button" aria-label="Borrar la tarea" title="Borrar la tarea" disabled={busy} onClick={() => setConfirmingDelete(true)}>
              <Trash2 size={16} aria-hidden="true" />
            </button>
          )}
        </div>
      </header>

      <ChatFocusBar task={task} focusedNode={focusedNode} onFocusNode={onFocusNode} onOpenChat={onOpenChat} />

      {pending ? <AiTaskApprovalCard key={pending.id} approval={pending} busy={busy} onAnswer={(answer) => onAnswer(pending.id, answer)} /> : null}

      {task.error ? <p className="ait-error" role="alert">{task.error}</p> : null}

      {task.wait ? <WaitCard wait={task.wait} /> : null}

      {thinking}

      {task.result ? (
        <section className="ait-section ait-result" aria-labelledby="ait-result-title">
          <h3 id="ait-result-title">Resultado</h3>
          <ChatMarkdownMessage source={task.result} />
        </section>
      ) : null}

      <section className="ait-section" aria-labelledby="ait-flow-title">
        <h3 id="ait-flow-title">Flujo</h3>
        <AiTaskWorkflowGraph code={task.workflow} focusedNode={focusedNode} onSelectNode={onFocusNode} />
      </section>

      <section className="ait-section" aria-labelledby="ait-goal-title">
        <h3 id="ait-goal-title">Objetivo</h3>
        <p className="ait-goal">{task.goal}</p>
        {task.guidance.length > 0 ? <GuidanceList label="Tus indicaciones para toda la tarea" items={task.guidance} /> : null}
      </section>

      <section className="ait-section" aria-labelledby="ait-steps-title">
        <h3 id="ait-steps-title">Paso a paso <span className="ait-count">{task.doneSteps} / {task.totalSteps}</span></h3>
        {task.steps.length === 0 ? <p className="ait-empty-line">El Planificador todavía está armando el plan.</p> : (
          <ol className="ait-steps">
            {task.steps.map((step) => (
              <StepItem
                key={step.id}
                step={step}
                focused={focusedNode === step.id}
                busy={busy}
                onFocus={() => onFocusNode(step.id)}
                onPause={(pause) => onStepPause(step.id, pause)}
              />
            ))}
          </ol>
        )}
      </section>

      {task.reviews.length > 0 ? (
        <section className="ait-section" aria-labelledby="ait-reviews-title">
          <h3 id="ait-reviews-title">Revisiones</h3>
          <ol className="ait-reviews">
            {task.reviews.map((review) => (
              <li key={review.number} className="ait-review" data-approved={review.approved}>
                <p className="ait-review__head">
                  <span className="ait-chip" data-status={review.approved ? 'done' : 'failed'}>{review.verdictLabel}</span>
                  <span>Revisión {review.number} · {review.timeLabel}</span>
                </p>
                {review.feedback ? <ChatMarkdownMessage source={review.feedback} /> : null}
              </li>
            ))}
          </ol>
        </section>
      ) : null}

      <p className="ait-expires">{task.expiresLabel}</p>
    </article>
  )
}
