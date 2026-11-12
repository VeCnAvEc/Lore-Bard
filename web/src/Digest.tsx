import { useEffect, useState, type CSSProperties } from 'react'
import { api, KIND_COLORS, repoColor, type Digest as DigestData, type DigestRisk, type Entry, type EntryRef, type Repo } from './api'
import Bard from './Bard'
import { day, entriesWord, weekSpan } from './insights'
import Markdown from './Markdown'
import { SEVERITY_LABEL } from './Risks'
import { useToast } from './Toasts'
import './insights.css'

const STATUS_LABEL: Record<string, string> = { open: 'открыт', fixed: 'исправлен', wontfix: 'не будем' }
const stripH1 = (body: string) => body.replace(/^\s*# .*\n+/, '')

/** The async clipboard needs a focused, secure page; the selection-based copy works where it does not. */
async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text)
  } catch {
    const area = document.createElement('textarea')
    area.value = text
    area.style.cssText = 'position:fixed;opacity:0'
    document.body.appendChild(area)
    area.select()
    const ok = document.execCommand('copy')
    area.remove()
    if (!ok) throw new Error('clipboard unavailable')
  }
}

/** One week of the log: what was done where, decisions and incidents in full, risks opened and closed. */
export default function Digest(props: { repos: Repo[]; version: number; onOpen: (id: string) => void; onShowRisks: () => void }) {
  const { repos, version, onOpen, onShowRisks } = props
  // `undefined`: the server picks the latest week that has entries.
  const [week, setWeek] = useState<string | undefined>(undefined)
  const [data, setData] = useState<DigestData | null>(null)
  const [error, setError] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)
  const [raw, setRaw] = useState(false)
  const toast = useToast()

  useEffect(() => {
    let live = true
    api
      .digest(week)
      .then((d) => {
        if (!live) return
        setData(d)
        setError(null)
      })
      .catch((e) => live && setError(String(e)))
    return () => {
      live = false
    }
  }, [week, version])

  if (error && !data) return <div className="fatal">Не удалось собрать дайджест: {error}</div>
  if (!data)
    return (
      <div className="empty">
        <Bard size={90} mood="think" />
        <h2>Собираю дайджест…</h2>
      </div>
    )

  // The chosen week may have no entries, so it is not always among the listed ones.
  const options = data.weeks.some((w) => w.week === data.week) ? data.weeks : [{ week: data.week, entries: 0 }, ...data.weeks].sort((a, b) => b.week.localeCompare(a.week))
  const at = options.findIndex((w) => w.week === data.week)
  const copy = async () => {
    try {
      await copyText(data.markdown)
      setCopied(true)
      setTimeout(() => setCopied(false), 1500)
    } catch {
      toast('Буфер обмена недоступен — откройте «Исходник» и скопируйте текст оттуда', 'error')
    }
  }
  const fresh = data.modules.filter((m) => m.first_time)
  const nothing = data.total === 0 && data.risks_opened.length === 0 && data.risks_closed.length === 0

  return (
    <div className="scroll-pane">
      <div className="pane-inner stats digest">
        <div className="toolbar">
          <h2>Дайджест недели</h2>
          <div className="row">
            <button className="btn ghost" disabled={at < 0 || at >= options.length - 1} onClick={() => setWeek(options[at + 1].week)} title="Предыдущая неделя с записями">
              ←
            </button>
            <select className="dg-week" value={data.week} onChange={(e) => setWeek(e.target.value)} title="Неделя (понедельник – воскресенье, UTC)">
              {options.map((w) => (
                <option key={w.week} value={w.week}>
                  {weekSpan(w.week, w.week)} · {entriesWord(w.entries)}
                </option>
              ))}
            </select>
            <button className="btn ghost" disabled={at <= 0} onClick={() => setWeek(options[at - 1].week)} title="Следующая неделя с записями">
              →
            </button>
            <button className="btn ghost" onClick={() => setRaw(!raw)}>
              {raw ? 'Отформатировано' : 'Исходник'}
            </button>
            <button className="btn" onClick={copy}>
              {copied ? 'Скопировано' : 'Скопировать как Markdown'}
            </button>
          </div>
        </div>

        <div className="st-tiles">
          <Tile value={data.total} label="записей" />
          <Tile value={data.modules.length} label="модулей затронуто" />
          <Tile value={data.decisions.length} label="решений" />
          <Tile value={data.incidents.length} label="инцидентов" />
          <Tile value={data.risks_opened.length} label="рисков открыто" />
          <Tile value={data.risks_closed.length} label="рисков закрыто" />
        </div>
        {data.kinds.length > 0 && (
          <div className="st-legend muted small">
            {data.kinds.map((k) => (
              <span key={k.name}>
                <i className="st-swatch" style={{ background: KIND_COLORS[k.name] ?? '#6b7080' }} /> {k.name}: {k.count}
              </span>
            ))}
          </div>
        )}

        {raw ? (
          <pre className="raw">{data.markdown}</pre>
        ) : nothing ? (
          <div className="empty-bard">
            <Bard size={88} mood="sleep" />
            <p className="muted">За эту неделю в логе ничего нет.</p>
          </div>
        ) : (
          <>
            <Full title="Решения" entries={data.decisions} repos={repos} onOpen={onOpen} />
            <Full title="Инциденты" entries={data.incidents} repos={repos} onOpen={onOpen} />

            {(data.risks_opened.length > 0 || data.risks_closed.length > 0) && (
              <section className="st-card">
                <h3>
                  Риски{' '}
                  <button className="btn ghost dg-more" onClick={onShowRisks}>
                    все риски →
                  </button>
                </h3>
                <RiskList title="Открыты на этой неделе" risks={data.risks_opened} repos={repos} onOpen={onOpen} />
                <RiskList title="Закрыты на этой неделе" risks={data.risks_closed} repos={repos} onOpen={onOpen} closed />
              </section>
            )}

            {fresh.length > 0 && (
              <section className="st-card">
                <h3>Модули, затронутые впервые</h3>
                <p className="muted small">До этой недели в логе о них не было ни одной записи.</p>
                <div className="dg-chips">
                  {fresh.map((m) => (
                    <button key={m.id} className="chip" style={{ '--c': repoColor(repos, m.repo) } as CSSProperties} onClick={() => onOpen(m.id)} title={m.title}>
                      {m.id}
                    </button>
                  ))}
                </div>
              </section>
            )}

            {data.modules.length > 0 && (
              <section className="st-card">
                <h3>По модулям</h3>
                {data.modules.map((m) => (
                  <div key={m.id} className="dg-module" style={{ '--c': repoColor(repos, m.repo) } as CSSProperties}>
                    <div className="dg-module-head">
                      <button className="link" onClick={() => onOpen(m.id)}>
                        {m.id}
                      </button>
                      {m.title && <span className="muted small">{m.title}</span>}
                      {m.first_time && <span className="dg-new">впервые</span>}
                      <span className="dg-kinds">
                        {Object.entries(m.kinds).map(([k, n]) => (
                          <span key={k} className={`kind kind-${k}`}>
                            {k} {n}
                          </span>
                        ))}
                      </span>
                    </div>
                    <Refs entries={m.entries} />
                  </div>
                ))}
              </section>
            )}

            {data.without_modules.length > 0 && (
              <section className="st-card">
                <h3>Без модулей</h3>
                <Refs entries={data.without_modules} />
              </section>
            )}
          </>
        )}
      </div>
    </div>
  )
}

function Tile({ value, label }: { value: number; label: string }) {
  return (
    <div className="st-tile">
      <div className="st-tile-value">{value}</div>
      <div className="st-tile-label">{label}</div>
    </div>
  )
}

function Refs({ entries }: { entries: EntryRef[] }) {
  return (
    <ul className="dead-list">
      {entries.map((e) => (
        <li key={e.id}>
          <span className={`kind kind-${e.kind}`}>{e.kind}</span>
          <span>{e.title}</span>
          <span className="muted small">{day(e.date)}</span>
        </li>
      ))}
    </ul>
  )
}

/** Decisions and incidents are what a week is remembered by: shown with their whole text. */
function Full({ title, entries, repos, onOpen }: { title: string; entries: Entry[]; repos: Repo[]; onOpen: (id: string) => void }) {
  if (entries.length === 0) return null
  return (
    <section className="st-card">
      <h3>
        {title} <span className="muted small">· {entries.length}</span>
      </h3>
      {entries.map((e) => (
        <article key={e.id} className="dg-entry">
          <header>
            <span className={`kind kind-${e.kind}`}>{e.kind}</span>
            <b>{e.title}</b>
            <span className="muted small">{day(e.date)}</span>
          </header>
          <div className="dg-chips">
            {e.modules?.map((m) => (
              <button key={m} className="chip" style={{ '--c': repoColor(repos, m.split('/')[0]) } as CSSProperties} onClick={() => onOpen(m)}>
                {m}
              </button>
            ))}
            {e.author && <span className="muted small">{e.author}</span>}
          </div>
          <Markdown>{stripH1(e.body)}</Markdown>
        </article>
      ))}
    </section>
  )
}

function RiskList(props: { title: string; risks: DigestRisk[]; repos: Repo[]; onOpen: (id: string) => void; closed?: boolean }) {
  const { title, risks, repos, onOpen, closed } = props
  if (risks.length === 0) return null
  return (
    <>
      <div className="st-tile-label dg-sub">
        {title} · {risks.length}
      </div>
      <ul className="dead-list">
        {risks.map((r) => (
          <li key={r.id}>
            <span className={`risk-sev sev-${r.severity}`}>{SEVERITY_LABEL[r.severity]}</span>
            <span>{r.title}</span>
            {closed && <span className="muted small">{STATUS_LABEL[r.status] ?? r.status}</span>}
            <span className="muted small" title={r.approximate ? 'Статус изменён, но ещё не закоммичен: дата — время изменения файла' : undefined}>
              {day(r.date)}
              {r.approximate && ' ≈'}
            </span>
            {r.modules.map((m) => (
              <button key={m} className="chip" style={{ '--c': repoColor(repos, m.split('/')[0]) } as CSSProperties} onClick={() => onOpen(m)}>
                {m}
              </button>
            ))}
          </li>
        ))}
      </ul>
    </>
  )
}
