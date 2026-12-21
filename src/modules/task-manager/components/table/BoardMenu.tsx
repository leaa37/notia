import { FixedMenu } from '../card/FixedMenu'
import { Icon, type IconName } from '../card/icons'
import type { MenuAnchor } from '../card/taskViewTypes'

export interface BoardMenuState {
  board: string
  anchor: MenuAnchor
  trigger: HTMLElement
}

export interface BoardMenuEntry {
  id: string
  label: string
  icon: IconName
  run: () => void
  disabled?: boolean
  danger?: boolean
}

/** The ⋯ menu of a board in the table; its order is also changed here, without dragging. */
export function BoardMenu({ menu, entries, onClose }: { menu: BoardMenuState; entries: BoardMenuEntry[]; onClose: (restoreFocus: boolean) => void }) {
  return (
    <FixedMenu
      anchor={menu.anchor}
      align="end"
      width={232}
      estimatedHeight={40 + entries.length * 36}
      role="menu"
      ariaLabel={`Opciones de ${menu.board}`}
      trigger={menu.trigger}
      focusKey={menu.board}
      onClose={onClose}
    >
      {entries.map((entry) => (
        <button
          key={entry.id}
          type="button"
          role="menuitem"
          className={`tm-mi${entry.danger ? ' is-coral' : ''}`}
          disabled={entry.disabled}
          onClick={() => {
            onClose(true)
            entry.run()
          }}
        >
          <Icon name={entry.icon} size={15} className="tm-mi-icon" />
          <span className="tm-grow">{entry.label}</span>
        </button>
      ))}
    </FixedMenu>
  )
}
