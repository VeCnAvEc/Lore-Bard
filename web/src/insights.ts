import type { CSSProperties } from 'react'

const DAY = 86400_000

function plural(n: number, one: string, few: string, many: string) {
  const m10 = n % 10
  const m100 = n % 100
  if (m10 === 1 && m100 !== 11) return one
  if (m10 >= 2 && m10 <= 4 && (m100 < 12 || m100 > 14)) return few
  return many
}

export const entriesWord = (n: number) => `${n} ${plural(n, 'запись', 'записи', 'записей')}`

/** "4 апр." (+ year when asked) for a UTC date or `YYYY-MM-DD`, optionally shifted by days. */
export function day(iso: string, plusDays = 0, year = false) {
  const t = Date.parse(iso.slice(0, 10) + 'T00:00:00Z') + plusDays * DAY
  return new Date(t).toLocaleDateString('ru-RU', { day: 'numeric', month: 'short', year: year ? 'numeric' : undefined, timeZone: 'UTC' })
}

/** "27 июл. – 2 авг. 2026" for the week range [fromWeek, toWeek + 6 days]. */
export function weekSpan(fromWeek: string, toWeek: string) {
  const sameYear = fromWeek.slice(0, 4) === new Date(Date.parse(toWeek + 'T00:00:00Z') + 6 * DAY).toISOString().slice(0, 4)
  return `${day(fromWeek, 0, !sameYear)} – ${day(toWeek, 6, true)}`
}

/** Keeps a hover tooltip inside its chart near the edges. */
export function tipStyle(i: number, n: number): CSSProperties {
  const f = (i + 0.5) / n
  return { left: `${f * 100}%`, transform: `translateX(${f < 0.2 ? '-10%' : f > 0.8 ? '-90%' : '-50%'})` }
}
