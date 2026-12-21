/** Import from the Obsidian plugin «Tareas Manager», as Rust plans it. */

/** A folder the person picked: Rust keeps where it is. */
export interface TaskImportFolder {
  token: string
  name: string
}

export interface TaskImportPreview {
  /** «24 tareas y 8 subtareas nuevas», or why there is nothing to bring. */
  summary: string
  canImport: boolean
  boards: Array<{ name: string; color: string; isNew: boolean; tasks: number }>
  workflows: Array<{ name: string; isNew: boolean }>
  /** Notes left out, the first ones. */
  skipped: Array<{ name: string; reason: string }>
  skippedTotal: number
  warnings: string[]
}
