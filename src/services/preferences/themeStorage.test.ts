import { describe, expect, it } from 'vitest'
import { isDarkTheme, isValidTheme, nextTheme, nextThemeLabel, themeShellClass } from './themeStorage'

describe('themeStorage', () => {
  it('goes from dark to light to Cyberpunk and back to dark', () => {
    expect(nextTheme('dark')).toBe('light')
    expect(nextTheme('light')).toBe('cyberpunk')
    expect(nextTheme('cyberpunk')).toBe('dark')
    expect(nextThemeLabel('light')).toBe('Cambiar a tema Cyberpunk')
  })

  it('treats Cyberpunk as a dark theme with its own palette class', () => {
    expect(isDarkTheme('cyberpunk')).toBe(true)
    expect(isDarkTheme('light')).toBe(false)
    expect(themeShellClass('cyberpunk')).toBe('notia-theme-cyberpunk')
  })

  it('accepts only the app themes from storage', () => {
    expect(isValidTheme('cyberpunk')).toBe(true)
    expect(isValidTheme('neon')).toBe(false)
    expect(isValidTheme(null)).toBe(false)
  })
})
