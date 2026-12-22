import { Moon, Sun, Zap, type LucideProps } from 'lucide-react'
import { nextTheme, type NotiaTheme } from '../../services/preferences/themeStorage'

interface NextThemeIconProps extends LucideProps {
  theme: NotiaTheme
}

/** The icon of the theme button: the theme it changes to. */
export function NextThemeIcon({ theme, ...props }: NextThemeIconProps) {
  switch (nextTheme(theme)) {
    case 'light':
      return <Sun {...props} />
    case 'cyberpunk':
      return <Zap {...props} />
    default:
      return <Moon {...props} />
  }
}
