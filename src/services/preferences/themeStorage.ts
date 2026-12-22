const THEME_STORAGE_KEY = 'notia:theme'

/** The app's themes, in the order the theme button goes through them. */
export const NOTIA_THEMES = ['dark', 'light', 'cyberpunk'] as const

export type NotiaTheme = (typeof NOTIA_THEMES)[number]

const THEME_NAMES: Record<NotiaTheme, string> = {
  dark: 'oscuro',
  light: 'claro',
  cyberpunk: 'Cyberpunk',
}

export function isValidTheme(value: unknown): value is NotiaTheme {
  return NOTIA_THEMES.some((theme) => theme === value)
}

/** The theme the theme button changes to. */
export function nextTheme(theme: NotiaTheme): NotiaTheme {
  return NOTIA_THEMES[(NOTIA_THEMES.indexOf(theme) + 1) % NOTIA_THEMES.length]
}

/** Whether the theme has a dark page: every theme but `light`. */
export function isDarkTheme(theme: string): boolean {
  return theme === 'dark' || theme === 'cyberpunk'
}

/** The class that gives `.notia-app-shell` the theme's palette. */
export function themeShellClass(theme: NotiaTheme): string {
  return `notia-theme-${theme}`
}

/** The label of the button that changes to the next theme. */
export function nextThemeLabel(theme: NotiaTheme): string {
  return `Cambiar a tema ${THEME_NAMES[nextTheme(theme)]}`
}

export function loadThemePreference(): NotiaTheme {
  const storedTheme = localStorage.getItem(THEME_STORAGE_KEY)
  if (isValidTheme(storedTheme)) {
    return storedTheme
  }
  return 'dark'
}

export function saveThemePreference(theme: NotiaTheme) {
  localStorage.setItem(THEME_STORAGE_KEY, theme)
}
