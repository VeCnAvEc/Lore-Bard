import { useCallback, useEffect, useMemo, useState, type CSSProperties } from 'react'
import { api, editorLink, repoColor, type Repo, type Risk, type RiskLocation, type RiskSeverity, type RiskStatus } from './api'
import Bard from './Bard'
import Markdown from './Markdown'
import { errorText, useToast } from './Toasts'
import './insights.css'

const SEVERITIES: RiskSeverity[] = ['critical', 'high', 'medium', 'low']
export const SEVERITY_LABEL: Record<RiskSeverity, string> = {
  critical: 'критический',
  high: 'высокий',
  medium: 'средний',
  low: 'низкий',
}
const STATUS_LABEL: Record<RiskStatus, string> = { open: 'открыт', fixed: 'исправлен', wontfix: 'не будем' }
const STATUSES = Object.keys(STATUS_LABEL) as RiskStatus[]

type Group = { module: string | null; risks: Risk[] }

/** All risks of the project, refetched whenever the app reloads its data. */
export function useRisks(version: number) {
  const [risks, setRisks] = useState<Risk[] | null>(null)
  const [error, setError] = useState<string | null>(null)
  const reload = useCallback(() => {
    return api
      .risks()
      .then((r) => {
        setRisks(r)
        setError(null)
      })
      .catch((e) => setError(errorText(e)))
  }, [])
  useEffect(() => {
    reload()
  }, [version, reload])
  return { risks, error, reload }
}

export const locationHref = (l: RiskLocation) => (l.abs ? editorLink(l.abs, l.line ?? 1) : undefined)

/** Verified problems by module, with their status editable in place. */
export default function Risks(props: {
  risks: Risk[] | null
  error: string | null
  repos: Repo[]
  onChanged: () => void
  onOpen: (id: string) => void
}) {
  const { risks, error, repos, onChanged, onOpen } = props
  const [query, setQuery] = useState('')
  const [status, setStatus] = useState<RiskStatus | 'all'>('open')
  const [severity, setSeverity] = useState<RiskSeverity | null>(null)

  const counts = useMemo(() => {
    const c: Record<RiskSeverity, number> = { critical: 0, high: 0, medium: 0, low: 0 }
    for (const r of risks ?? []) if (r.status === 'open') c[r.severity]++
    return c
  }, [risks])

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase()
    const by = new Map<string, Group>()
    for (const r of risks ?? []) {
      if (status !== 'all' && r.status !== status) continue
      if (severity && r.severity !== severity) continue
      if (q && ![r.id, r.title, r.body, ...r.modules, ...r.files].some((s) => s.toLowerCase().includes(q))) continue
      for (const m of r.modules.length ? r.modules : [null]) {
        const g = by.get(m ?? '') ?? by.set(m ?? '', { module: m, risks: [] }).get(m ?? '')!
        g.risks.push(r)
      }
    }
    const worst = (g: Group) => Math.min(...g.risks.map((r) => SEVERITIES.indexOf(r.severity)))
    return [...by.values()].sort(
      (a, b) => worst(a) - worst(b) || b.risks.length - a.risks.length || (a.module ?? '~').localeCompare(b.module ?? '~'),
    )
  }, [risks, query, status, severity])

  if (error && !risks) return <div className="fatal">Не удалось загрузить риски: {error}</div>
  if (!risks)
    return (
      <div className="empty">
        <Bard size={90} mood="think" />
        <h2>Читаю риски…</h2>
      </div>
    )

  return (
    <div className="scroll-pane">
      <div className="pane-inner stats dead">
        <div className="toolbar">
          <h2>Риски</h2>
        </div>

        <div className="st-tiles">
          {SEVERITIES.map((s) => (
            <button
              key={s}
              className={`st-tile risk-tile sev-${s} ${severity === s ? 'active' : ''}`}
              title="Показать только эту серьёзность"
              onClick={() => setSeverity(severity === s ? null : s)}
            >
              <div className="st-tile-value">{counts[s]}</div>
              <div className="st-tile-label">{SEVERITY_LABEL[s]}</div>
            </button>
          ))}
        </div>

        <p className="muted small">
          Проверенные по коду проблемы — файлы в <code>risks/</code>. Открытые риски модуля агент видит в начале{' '}
          <code>lore tell</code> и <code>lore brief</code>, до того как начнёт править код. Плитки считают открытые риски.
        </p>

        <div className="dead-filters">
          <input placeholder="Фильтр по названию, тексту, файлу, модулю…" value={query} onChange={(e) => setQuery(e.target.value)} />
          <div className="seg">
            {(['open', 'fixed', 'wontfix', 'all'] as const).map((s) => (
              <button key={s} className={status === s ? 'active' : ''} onClick={() => setStatus(s)}>
                {s === 'all' ? 'Все' : STATUS_LABEL[s]}
              </button>
            ))}
          </div>
        </div>

        {groups.length === 0 && (
          <p className="muted">
            {risks.length === 0 ? (
              <>
                Рисков пока нет. Агенты записывают их через <code>lore risk add</code>.
              </>
            ) : (
              'Ничего не найдено по фильтру.'
            )}
          </p>
        )}
        {groups.map((g) => (
          <section key={g.module ?? ''} className="st-card dead-group" style={{ '--c': repoColor(repos, g.module?.split('/')[0]) } as CSSProperties}>
            <h3>
              {g.module ? (
                <button className="link" onClick={() => onOpen(g.module!)}>
                  {g.module}
                </button>
              ) : (
                <div className="st-tile-label">вне модулей</div>
              )}
              <span className="muted small"> · рисков: {g.risks.length}</span>
            </h3>
            {g.risks.map((r) => (
              <RiskRow key={r.id} risk={r} onChanged={onChanged} />
            ))}
          </section>
        ))}
      </div>
    </div>
  )
}

function RiskRow({ risk, onChanged }: { risk: Risk; onChanged: () => void }) {
  const [open, setOpen] = useState(false)
  const [saving, setSaving] = useState(false)
  const toast = useToast()
  const change = async (status: RiskStatus) => {
    setSaving(true)
    try {
      await api.setRiskStatus(risk.id, status)
      toast(`«${risk.title}»: ${STATUS_LABEL[status]}. Запишите в git через lore sync.`)
      onChanged()
    } catch (e) {
      toast(errorText(e), 'error')
    } finally {
      setSaving(false)
    }
  }
  return (
    <article className={`risk-row ${risk.status === 'open' ? '' : 'closed'}`}>
      <header>
        <span className={`risk-sev sev-${risk.severity}`}>{SEVERITY_LABEL[risk.severity]}</span>
        <button className="risk-title" onClick={() => setOpen(!open)} aria-expanded={open}>
          {risk.title}
        </button>
        <span className="muted small">{risk.found}</span>
        <select value={risk.status} disabled={saving} onChange={(e) => change(e.target.value as RiskStatus)} title="Статус риска">
          {STATUSES.map((s) => (
            <option key={s} value={s}>
              {STATUS_LABEL[s]}
            </option>
          ))}
        </select>
      </header>
      {risk.locations.length > 0 && (
        <ul className="dead-list">
          {risk.locations.map((l) => {
            const href = locationHref(l)
            return (
              <li key={l.spec}>
                {href ? (
                  <a href={href} title="Открыть в VS Code">
                    {l.spec}
                  </a>
                ) : (
                  <code title="Чекаут репы на этом компьютере неизвестен">{l.spec}</code>
                )}
              </li>
            )
          })}
        </ul>
      )}
      {open && <Markdown>{risk.body}</Markdown>}
    </article>
  )
}
