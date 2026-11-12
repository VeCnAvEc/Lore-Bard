import { useEffect, useState } from 'react'
import { api, type Usage, type UsageCohort, type UsageGroup } from './api'

const tokens = (n: number) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}k` : n.toFixed(0))
const count = (n: number) => n.toFixed(1)

const ROWS: [string, (g: UsageGroup) => string][] = [
  ['токены, медиана', (g) => tokens(g.median_tokens)],
  ['взвешенный ввод, медиана', (g) => tokens(g.median_weighted_input)],
  ['вызовов инструментов', (g) => count(g.mean_tool_calls)],
  ['Grep / Glob / Read', (g) => `${count(g.mean_grep)} / ${count(g.mean_glob)} / ${count(g.mean_read)}`],
]

/** The transcripts are read once for both cards that use them. */
export function useUsage() {
  const [data, setData] = useState<Usage | null>(null)
  const [error, setError] = useState<string | null>(null)
  useEffect(() => {
    api.usage().then(setData).catch((e) => setError(String(e)))
  }, [])
  return { data, error }
}

/** Sessions with and without lore. The percentage appears only with enough sessions in both groups. */
export default function UsageCard({ data, error }: { data: Usage | null; error: string | null }) {
  return (
    <section className="st-card">
      <h3>Окупается ли lore</h3>
      {error && <p className="muted">Не удалось прочитать транскрипты: {error}</p>}
      {!error && !data && <p className="muted">Читаю транскрипты Claude Code…</p>}
      {data && (
        <>
          <Cohort title="Сессии целиком" c={data.sessions} />
          <Cohort title="Отдельные агенты" c={data.threads} />
          <p className="muted small">
            Расход самого lore: вызовов {data.overhead.lore_calls}, ≈{tokens(data.overhead.result_tokens_est)} токенов в результатах
          </p>
          <ul className="muted small">
            {data.caveats.map((c) => (
              <li key={c}>{c}</li>
            ))}
          </ul>
        </>
      )}
    </section>
  )
}

function Cohort({ title, c }: { title: string; c: UsageCohort }) {
  const p = c.comparison
  return (
    <>
      <table className="usage-table">
        <thead>
          <tr>
            <th>{title}</th>
            <th>с lore (n={c.with_lore.sessions})</th>
            <th>без lore (n={c.without_lore.sessions})</th>
          </tr>
        </thead>
        <tbody>
          {ROWS.map(([label, value]) => (
            <tr key={label}>
              <td>{label}</td>
              <td>{value(c.with_lore)}</td>
              <td>{value(c.without_lore)}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="muted small">
        {p
          ? `С lore к без lore: токены ${p.median_tokens_pct.toFixed(0)}%, взвешенный ввод ${p.median_weighted_input_pct.toFixed(0)}%`
          : c.refused}
      </p>
    </>
  )
}
