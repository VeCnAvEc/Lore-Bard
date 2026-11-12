import { useEffect, useMemo, useState, type CSSProperties } from 'react'
import { api, KIND_COLORS, repoColor, type Count, type Repo, type Stats as StatsData } from './api'
import { day, entriesWord, tipStyle, weekSpan } from './insights'
import DisciplineCard from './DisciplineCard'
import UsageCard, { useUsage } from './UsageCard'
import './insights.css'

const RECENT_WEEKS = 26
const COLLAPSED = 10
const OTHER_KIND = '#6b7080'
const USES_COLOR = '#38bdf8'
const USED_BY_COLOR = '#f5a524'

const kindColor = (k: string) => KIND_COLORS[k] ?? OTHER_KIND
const pct = (n: number, total: number) => (total ? Math.round((n / total) * 100) : 0)

export default function Stats({ repos, version, onOpen }: { repos: Repo[]; version: number; onOpen: (id: string) => void }) {
  const [data, setData] = useState<StatsData | null>(null)
  const [error, setError] = useState<string | null>(null)
  const usage = useUsage()

  useEffect(() => {
    api
      .stats()
      .then((s) => {
        setData(s)
        setError(null)
      })
      .catch((e) => setError(String(e)))
  }, [version])

  if (error) return <div className="fatal">Не удалось загрузить статистику: {error}</div>
  if (!data) return <div className="fatal">Загрузка…</div>
  if (data.entries === 0)
    return (
      <div className="empty">
        <h2>Записей пока нет</h2>
        <p>Статистика появится, когда агенты начнут вести лог (`lore log`).</p>
      </div>
    )

  return (
    <div className="scroll-pane">
      <div className="pane-inner stats">
        <div className="toolbar">
          <h2>Статистика</h2>
          <span className="muted small">
            {data.first && data.last && `${day(data.first, 0, true)} – ${day(data.last, 0, true)}`}
          </span>
        </div>

        <div className="st-tiles">
          <Tile label="Записей" value={data.entries} />
          <Tile label="Модулей" value={data.modules} />
          <Tile label="Недель" value={data.weeks.length} />
          <Tile label="Без модулей" value={data.without_modules} hint={`${pct(data.without_modules, data.entries)}% записей не привязаны к модулям`} />
        </div>

        <section className="st-card">
          <h3>Самые болезненные модули</h3>
          <p className="muted small">Ранжированы по числу fix + incident, при равенстве — по общему числу записей.</p>
          <Painful data={data} repos={repos} onOpen={onOpen} />
        </section>

        <section className="st-card">
          <Activity data={data} />
        </section>

        <div className="st-grid">
          <section className="st-card">
            <h3>Типы записей</h3>
            <Bars items={data.kinds.filter((k) => k.count > 0)} total={data.entries} color={(c) => kindColor(c.name)} />
          </section>
          <section className="st-card">
            <h3>По авторам</h3>
            <Bars items={data.authors} total={data.entries} empty="не указан" />
          </section>
          <section className="st-card">
            <h3>По агентам</h3>
            <Bars items={data.agents} total={data.entries} empty="не указан" />
          </section>
        </div>

        <section className="st-card">
          <h3>Самые связанные модули</h3>
          <p className="muted small">
            <i className="st-swatch" style={{ background: USES_COLOR }} /> использует (исходящие) ·{' '}
            <i className="st-swatch" style={{ background: USED_BY_COLOR }} /> используется в (входящие)
          </p>
          <Connected data={data} repos={repos} onOpen={onOpen} />
        </section>

        <DisciplineCard usage={usage.data} usageError={usage.error} />

        <UsageCard data={usage.data} error={usage.error} />
      </div>
    </div>
  )
}

function Tile({ label, value, hint }: { label: string; value: number; hint?: string }) {
  return (
    <div className="st-tile" title={hint}>
      <div className="st-tile-value">{value}</div>
      <div className="st-tile-label">{label}</div>
    </div>
  )
}

function Painful({ data, repos, onOpen }: { data: StatsData; repos: Repo[]; onOpen: (id: string) => void }) {
  const [all, setAll] = useState(false)
  if (data.painful.length === 0) return <p className="muted">Ни одного fix или incident — повезло.</p>
  const max = Math.max(...data.painful.map((m) => m.total))
  return (
    <div className="st-rows">
      {(all ? data.painful : data.painful.slice(0, COLLAPSED)).map((m, i) => (
        <button
          key={m.id}
          className="st-row"
          style={{ '--c': repoColor(repos, m.repo) } as CSSProperties}
          onClick={() => onOpen(m.id)}
          title={`${m.id}: ${m.fixes} fix · ${m.incidents} incident · ${entriesWord(m.total)} всего`}
        >
          <span className="st-rank">{i + 1}</span>
          <span className="st-name">
            <span className="st-title">{m.title}</span>
            <span className="st-id">{m.id}</span>
          </span>
          <span className="st-bar">
            <i style={{ width: `${(m.fixes / max) * 100}%`, background: KIND_COLORS.fix }} />
            <i style={{ width: `${(m.incidents / max) * 100}%`, background: KIND_COLORS.incident }} />
            <i className="rest" style={{ width: `${((m.total - m.fixes - m.incidents) / max) * 100}%` }} />
          </span>
          <span className="st-num">
            <b>{m.fixes + m.incidents}</b>
            <span className="muted"> / {m.total}</span>
          </span>
        </button>
      ))}
      <MoreButton total={data.painful.length} all={all} onToggle={() => setAll(!all)} />
      <div className="st-legend muted small">
        <span>
          <i className="st-swatch" style={{ background: KIND_COLORS.fix }} /> fix
        </span>
        <span>
          <i className="st-swatch" style={{ background: KIND_COLORS.incident }} /> incident
        </span>
        <span>
          <i className="st-swatch rest" /> прочие записи
        </span>
        <span>число: fix + incident / всего</span>
      </div>
    </div>
  )
}

function Activity({ data }: { data: StatsData }) {
  const [all, setAll] = useState(false)
  const [hover, setHover] = useState<number | null>(null)
  const weeks = all ? data.weeks : data.weeks.slice(-RECENT_WEEKS)
  const kinds = useMemo(() => data.kinds.filter((k) => k.count > 0).map((k) => k.name), [data.kinds])
  const max = Math.max(1, ...weeks.map((w) => w.total))
  const n = weeks.length
  const total = weeks.reduce((s, w) => s + w.total, 0)
  const tip = hover !== null ? weeks[hover] : null

  return (
    <>
      <div className="st-head">
        <h3>Активность по неделям</h3>
        <div className="st-toggle" role="group" aria-label="Период">
          <button className={!all ? 'on' : ''} onClick={() => setAll(false)}>
            {RECENT_WEEKS} недель
          </button>
          <button className={all ? 'on' : ''} onClick={() => setAll(true)}>
            Весь период
          </button>
        </div>
      </div>
      <p className="muted small">
        {entriesWord(total)} за {n} нед. · максимум {max} в неделю
      </p>
      <div className="st-chart" onMouseLeave={() => setHover(null)}>
        <div className="st-ymax muted small">{max}</div>
        <svg viewBox={`0 0 ${n * 10} 100`} preserveAspectRatio="none" role="img" aria-label="Записи по неделям, по типам">
          {[0.25, 0.5, 0.75].map((f) => (
            <line key={f} x1={0} x2={n * 10} y1={100 - f * 100} y2={100 - f * 100} className="st-grid-line" />
          ))}
          {weeks.map((w, i) => {
            let y = 100
            return (
              <g key={w.week} className={hover === i ? 'hover' : ''} onMouseEnter={() => setHover(i)}>
                <rect x={i * 10} width={10} y={0} height={100} className="st-hit" />
                {kinds.map((k) => {
                  const c = w.kinds[k] ?? 0
                  if (!c) return null
                  const h = (c / max) * 100
                  y -= h
                  return <rect key={k} x={i * 10 + 1.5} width={7} y={y} height={h} fill={kindColor(k)} />
                })}
              </g>
            )
          })}
        </svg>
        {tip && (
          <div className="st-tip" style={tipStyle(hover!, n)}>
            <b>
              {weekSpan(tip.week, tip.week)}
            </b>
            <div>{entriesWord(tip.total)}</div>
            {kinds
              .filter((k) => tip.kinds[k])
              .map((k) => (
                <div key={k}>
                  <i className="st-swatch" style={{ background: kindColor(k) }} /> {k}: {tip.kinds[k]}
                </div>
              ))}
          </div>
        )}
      </div>
      {n > 0 && (
        <div className="st-axis muted small">
          <span>{day(weeks[0].week)}</span>
          {n > 2 && <span>{day(weeks[Math.floor(n / 2)].week)}</span>}
          <span>{day(weeks[n - 1].week, 0, true)}</span>
        </div>
      )}
      <div className="st-legend muted small">
        {kinds.map((k) => (
          <span key={k}>
            <i className="st-swatch" style={{ background: kindColor(k) }} /> {k}
          </span>
        ))}
      </div>
    </>
  )
}

function Bars({ items, total, color, empty }: { items: Count[]; total: number; color?: (c: Count) => string; empty?: string }) {
  const max = Math.max(1, ...items.map((c) => c.count))
  return (
    <div className="st-bars">
      {items.map((c) => (
        <div key={c.name} className="st-hbar" title={`${c.name || empty}: ${entriesWord(c.count)} · ${pct(c.count, total)}%`}>
          <span className={`st-hbar-name ${c.name ? '' : 'muted'}`}>{c.name || empty}</span>
          <span className="st-bar">
            <i style={{ width: `${(c.count / max) * 100}%`, background: color?.(c) ?? 'var(--accent)' }} />
          </span>
          <span className="st-num">
            {c.count} <span className="muted">· {pct(c.count, total)}%</span>
          </span>
        </div>
      ))}
    </div>
  )
}

function Connected({ data, repos, onOpen }: { data: StatsData; repos: Repo[]; onOpen: (id: string) => void }) {
  const [all, setAll] = useState(false)
  if (data.connected.length === 0) return <p className="muted">Зависимостей между модулями пока нет.</p>
  const max = Math.max(...data.connected.map((d) => d.uses + d.used_by))
  return (
    <div className="st-rows">
      {(all ? data.connected : data.connected.slice(0, COLLAPSED)).map((d, i) => (
        <button
          key={d.id}
          className="st-row"
          style={{ '--c': repoColor(repos, d.repo) } as CSSProperties}
          onClick={() => onOpen(d.id)}
          title={`${d.id}: использует ${d.uses}, используется в ${d.used_by}`}
        >
          <span className="st-rank">{i + 1}</span>
          <span className="st-name">
            <span className="st-title">{d.title}</span>
            <span className="st-id">{d.id}</span>
          </span>
          <span className="st-bar">
            <i style={{ width: `${(d.uses / max) * 100}%`, background: USES_COLOR }} />
            <i style={{ width: `${(d.used_by / max) * 100}%`, background: USED_BY_COLOR }} />
          </span>
          <span className="st-num">
            <i className="st-swatch" style={{ background: USES_COLOR }} />→{d.uses} <i className="st-swatch" style={{ background: USED_BY_COLOR }} />←{d.used_by}
          </span>
        </button>
      ))}
      <MoreButton total={data.connected.length} all={all} onToggle={() => setAll(!all)} />
    </div>
  )
}

function MoreButton({ total, all, onToggle }: { total: number; all: boolean; onToggle: () => void }) {
  if (total <= COLLAPSED) return null
  return (
    <button className="btn ghost st-more" onClick={onToggle}>
      {all ? 'Свернуть' : `Показать все (${total})`}
    </button>
  )
}
