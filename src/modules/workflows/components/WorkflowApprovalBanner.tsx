import { useCallback, useEffect, useState } from 'react'
import type { NotiaLibrary } from '../../../types/notia'
import { answerWorkflowApproval, listWorkflowApprovals, subscribeToWorkflowRuns, workflowsErrorMessage } from '../services/workflowsService'
import type { ApprovalAnswer, RunProgress } from '../types/workflowsTypes'
import { WorkflowApprovalCard } from './WorkflowApprovalCard'
import '../styles/workflows.css'

/**
 * Las confirmaciones que piden los workflows corridos desde la app (el chat
 * o el panel), estén donde estén en la ventana: un aviso fijo abajo.
 */
export function WorkflowApprovalBanner({ library }: { library: NotiaLibrary | null }) {
  const [pending, setPending] = useState<RunProgress[]>([])
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    if (!library) {
      setPending([])
      return undefined
    }
    let alive = true
    let stop: (() => void) | null = null
    void listWorkflowApprovals(library).then((list) => { if (alive) setPending(list.filter((item) => item.approval?.inApp)) }).catch(() => undefined)
    void subscribeToWorkflowRuns(library, (progress) => {
      setPending((current) => {
        const others = current.filter((item) => item.run.id !== progress.run.id)
        return progress.approval?.inApp ? [...others, progress] : others
      })
    }).then((unsubscribe) => {
      if (alive) stop = unsubscribe
      else unsubscribe()
    })
    return () => {
      alive = false
      stop?.()
    }
  }, [library])

  const answer = useCallback(async (progress: RunProgress, value: ApprovalAnswer) => {
    if (!library || !progress.approval) return
    setBusy(true)
    setError(null)
    try {
      await answerWorkflowApproval(library, progress.run.id, progress.approval.id, value)
    } catch (reason) {
      setError(workflowsErrorMessage(reason))
    } finally {
      setBusy(false)
    }
  }, [library])

  const first = pending[0]
  if (!first?.approval) return null
  return (
    <div className="wf-approval-banner">
      <WorkflowApprovalCard workflow={first.run.workflow} approval={first.approval} busy={busy} onAnswer={(value) => { void answer(first, value) }} />
      {error ? <p className="wf-error" role="alert">{error}</p> : null}
      {pending.length > 1 ? <p className="wf-muted">Hay {pending.length - 1} confirmación(es) más esperando.</p> : null}
    </div>
  )
}
