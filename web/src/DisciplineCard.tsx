import { useEffect, useMemo, useState } from 'react'
import { api, type CommitCoverage, type Usage } from './api'
import { day, tipStyle, weekSpan } from './insights'

/** Below this many sessions or commits a share is marked as resting on little data. */
const MIN_SAMPLE = 20
const TREND_WEEKS = 26
/** A trend needs at least this many weeks that have anything to count. */
const MIN_TREND_WEEKS = 3

type Point = { week: string; n: number; of: number }
type Metric = { key: string; title: string; hint: string; n: number; of: number; unit: string; color: string; points: Point[]; error?: string | null; loading: boolean }

const share = (n: number, of: number) => (of ? Math.round((n / of) * 100) : null)

/**
 * Does the agent follow the routine: a brief before the first edit, lore used at all, commits that
 * reached the log. Shares always come with their sample.
 */
export default function DisciplineCard({ usage, usageError }: { usage: Usage | null; usageError: string | null }) {
  const [coverage, setCoverage] = useState<CommitCoverage | null>(null)
  const [coverageError, setCoverageError] = useState<string | null>(null)
  useEffect(() => {
    api.coverage().then(setCoverage).catch((e) => setCoverageError(String(e)))
  }, [])

  const metrics = useMemo<Metric[]>(() => {
    const d = usage?.discipline
    const weeks = d?.weeks ?? []
    return [
      {
        key: 'brief',
        title: 'Brief до первой правки',
        hint: 'Сессии, где агент вызвал lore tell / lore brief / lore_brief раньше, чем впервые изменил файл. База — сессии с правками файлов.',
        n: d?.briefed_first ?? 0,
        of: d?.edited ?? 0,
        unit: 'сессий с правками',
        color: '#3ecf8e',
        points: weeks.map((w) => ({ week: w.week, n: w.briefed_first, of: w.edited })),
        error: usageError,
        loading: !usage,
      },
      {
        key: 'lore',
        title: 'Хоть один вызов lore',
        hint: 'Сессии, где был любой вызов lore: MCP-инструмент, CLI через shell или skill. База — все сессии проекта.',
        n: d?.with_lore ?? 0,
        of: d?.sessions ?? 0,
        unit: 'сессий',
        color: '#7c8cff',
        points: weeks.map((w) => ({ week: w.week, n: w.with_lore, of: w.sessions })),
        error: usageError,
        loading: !usage,
      },
      {
        key: 'commits',
        title: 'Коммиты с записью в логе',
        hint: 'Коммиты привязанных реп (без merge), на которые ссылается хоть одна запись лога. Считаются с даты первой записи.',
        n: coverage?.logged ?? 0,
        of: coverage?.total ?? 0,
        unit: 'коммитов',
        color: '#f5a524',
        points: (coverage?.weeks ?? []).map((w) => ({ week: w.week, n: w.logged, of: w.total })),
        error: coverageError,
        loading: !coverage,
      },
    ]
  }, [usage, usageError, coverage, coverageError])

  const skipped = coverage?.repos.filter((r) => r.skipped) ?? []

  return (
    <section className="st-card">
      <h3>Дисциплина агента</h3>
      <p className="muted small">
        Доля всегда показана вместе с выборкой. Меньше {MIN_SAMPLE} — данных мало, процент ориентировочный. График — та же доля по неделям за
        последние {TREND_WEEKS} недель; высота столбца — доля, яркость — сколько за ней сессий или коммитов.
      </p>
      <div className="dc-rows">
        {metrics.map((m) => (
          <MetricRow key={m.key} m={m} />
        ))}
      </div>
      {coverage && coverage.total > 0 && (
        <p className="muted small">
          Коммиты считаются с {coverage.since && day(coverage.since, 0, true)}:{' '}
          {coverage.repos
            .filter((r) => !r.skipped)
            .map((r) => `${r.name} — ${r.logged} из ${r.total}`)
            .join(' · ')}
          . Один и тот же коммит в двух чекаутах одного репозитория считается один раз.
        </p>
      )}
      {skipped.length > 0 && <p className="warn small">Не посчитаны: {skipped.map((r) => `${r.name} (${r.skipped})`).join(', ')}.</p>}
      <ul className="muted small">
        {usage?.discipline.caveats.map((c) => <li key={c}>{c}</li>)}
        <li>Запись, сделанная задним числом (например, через lore ingest), тоже считается записью о коммите.</li>
      </ul>
    </section>
  )
}

function MetricRow({ m }: { m: Metric }) {
  const pct = share(m.n, m.of)
  return (
    <div className="dc-row" title={m.hint}>
      <div className="dc-head">
        <div className="dc-title">{m.title}</div>
        {m.error ? (
          <div className="muted small">не удалось посчитать: {m.error}</div>
        ) : m.loading ? (
          <div className="muted small">считаю…</div>
        ) : pct === null ? (
          <div className="muted small">нет данных: 0 {m.unit}</div>
        ) : (
          <div>
            <span className="dc-value" style={{ color: m.color }}>
              {pct}%
            </span>{' '}
            <span className="muted small">
              {m.n} из {m.of} {m.unit}
            </span>
            {m.of < MIN_SAMPLE && <span className="dc-few"> мало данных</span>}
          </div>
        )}
      </div>
      {!m.error && !m.loading && <Trend points={m.points.slice(-TREND_WEEKS)} color={m.color} unit={m.unit} />}
    </div>
  )
}

/** One bar per week: height is the share, opacity grows with the sample behind it. */
function Trend({ points, color, unit }: { points: Point[]; color: string; unit: string }) {
  const [hover, setHover] = useState<number | null>(null)
  const counted = points.filter((p) => p.of > 0).length
  if (counted < MIN_TREND_WEEKS) return <div className="dc-trend muted small">для тренда мало недель с данными: {counted}</div>
  const n = points.length
  const most = Math.max(...points.map((p) => p.of))
  const tip = hover !== null ? points[hover] : null
  return (
    <div className="dc-trend" onMouseLeave={() => setHover(null)}>
      <svg viewBox={`0 0 ${n * 10} 40`} preserveAspectRatio="none" role="img" aria-label="Доля по неделям">
        <line x1={0} x2={n * 10} y1={20} y2={20} className="st-grid-line" />
        {points.map((p, i) => {
          const h = p.of ? Math.max(1.5, (p.n / p.of) * 40) : 0
          return (
            <g key={p.week} onMouseEnter={() => setHover(i)}>
              <rect x={i * 10} width={10} y={0} height={40} className="st-hit" />
              {p.of > 0 ? (
                <rect x={i * 10 + 1.5} width={7} y={40 - h} height={h} fill={color} opacity={0.35 + 0.65 * (p.of / most)} />
              ) : (
                <rect x={i * 10 + 4} width={2} y={39} height={1} className="dc-empty" />
              )}
            </g>
          )
        })}
      </svg>
      {tip && (
        <div className="st-tip" style={tipStyle(hover!, n)}>
          <b>{weekSpan(tip.week, tip.week)}</b>
          <div>{tip.of ? `${share(tip.n, tip.of)}% · ${tip.n} из ${tip.of} ${unit}` : `нет ${unit}`}</div>
        </div>
      )}
      <div className="st-axis muted small">
        <span>{day(points[0].week)}</span>
        <span>{day(points[n - 1].week, 0, true)}</span>
      </div>
    </div>
  )
}
