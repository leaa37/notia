import { memo } from 'react'
import type { NotiaLibrary } from '../../../types/notia'
import { WorkflowsView as WorkflowsModuleView } from '../../../modules/workflows/components/WorkflowsView'

function WorkflowsViewComponent({ library, onOpenFile }: { library: NotiaLibrary | null; onOpenFile: (path: string) => void }) {
  if (!library) return <main className="notia-main wf-view" role="status">Abrí una librería para usar Workflows.</main>
  return <WorkflowsModuleView key={library.id} library={library} onOpenFile={onOpenFile} />
}

export const WorkflowsView = memo(WorkflowsViewComponent)
WorkflowsView.displayName = 'WorkflowsView'
