import { useCallback, useEffect, useState } from 'react'

export type ThemeChoice = 'system' | 'light' | 'dark'

const KEY = 'lore:theme'

function read(): ThemeChoice {
  try {
    const v = localStorage.getItem(KEY)
    return v === 'light' || v === 'dark' ? v : 'system'
  } catch {
    return 'system'
  }
}

/** Applies the choice as `data-theme` on <html>; "system" removes it so prefers-color-scheme decides. */
function apply(choice: ThemeChoice) {
  const root = document.documentElement
  if (choice === 'system') root.removeAttribute('data-theme')
  else root.setAttribute('data-theme', choice)
}

// Apply before React renders to avoid a flash of the wrong theme.
apply(read())

export function useTheme() {
  const [choice, setChoice] = useState<ThemeChoice>(read)
  useEffect(() => apply(choice), [choice])
  const cycle = useCallback(() => {
    setChoice((c) => {
      const next: ThemeChoice = c === 'system' ? 'dark' : c === 'dark' ? 'light' : 'system'
      try {
        localStorage.setItem(KEY, next)
      } catch {
        /* per-viewer convenience only */
      }
      return next
    })
  }, [])
  return { choice, cycle }
}

export const THEME_LABEL: Record<ThemeChoice, string> = {
  system: '◐ Как в системе',
  dark: '☾ Тёмная',
  light: '☀ Светлая',
}
