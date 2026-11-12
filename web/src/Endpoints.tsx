import { useCallback, useEffect, useMemo, useState, type CSSProperties } from 'react'
import { api, editorLink, repoColor, type Endpoint, type EndpointsReport, type ParamField, type ParamSet, type Repo } from './api'
import Bard from './Bard'
import './insights.css'

const METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE']
const EXTERNAL_LABEL: Record<string, string> = {
  webhook: 'вебхук провайдера',
  public: 'публичный',
  infra: 'инфраструктура',
  dev: 'только не в проде',
  ops: 'ручная операция',
}
/** Groups open by default only while the list is short enough to scan. */
const OPEN_UP_TO = 60

/**
 * The routes of the linked backends, fetched on the first visit of the tab and kept per project:
 * the scan reads every checkout, so switching tabs doesn't redo it.
 */
export function useEndpoints(projectName: string | undefined, tabOpen: boolean) {
  const [report, setReport] = useState<EndpointsReport | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reload = useCallback(() => {
    setLoading(true)
    api
      .endpoints()
      .then((r) => {
        setReport(r)
        setError(null)
      })
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false))
  }, [])
  useEffect(() => {
    setReport(null)
    setError(null)
  }, [projectName])
  useEffect(() => {
    if (tabOpen && projectName && !report && !loading && !error) reload()
  }, [tabOpen, projectName, report, loading, error, reload])
  return { report, loading, error, reload }
}

const unknownShape = (s: ParamSet) => s.status === 'unknown' || s.status === 'partial'
const keyOf = (e: Endpoint) => `${e.repo}:${e.file}:${e.line}:${e.method}:${e.path}`

type Group = { key: string; module: string | null; repo: string; items: Endpoint[] }

/** Every server route lore finds, with what the handler reads from the request and who calls it. */
export default function Endpoints(props: {
  report: EndpointsReport | null
  loading: boolean
  error: string | null
  repos: Repo[]
  onReload: () => void
  onOpen: (id: string) => void
}) {
  const { report, loading, error, repos, onReload, onOpen } = props
  const [query, setQuery] = useState('')
  const [repo, setRepo] = useState('')
  const [module, setModule] = useState('')
  const [method, setMethod] = useState('')
  const [only, setOnly] = useState<'all' | 'called' | 'uncalled' | 'unknown'>('all')

  const all = useMemo(() => report?.endpoints ?? [], [report])
  const serverRepos = useMemo(() => [...new Set(all.map((e) => e.repo))], [all])
  const modules = useMemo(
    () => [...new Set(all.filter((e) => !repo || e.repo === repo).map((e) => e.module ?? ''))].sort((a, b) => Number(!a) - Number(!b) || a.localeCompare(b)),
    [all, repo],
  )

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase()
    const text = (e: Endpoint) =>
      [e.path, e.handler, e.file, e.module, e.params.query.dto, e.params.body.dto, ...[...e.params.path, ...e.params.query.fields, ...e.params.body.fields].map((f) => f.name)]
        .filter(Boolean)
        .join(' ')
        .toLowerCase()
    return all.filter(
      (e) =>
        (!repo || e.repo === repo) &&
        (module === '' || (e.module ?? '-') === module) &&
        (!method || e.method === method || (method === 'other' && !METHODS.includes(e.method))) &&
        (only === 'all' ||
          (only === 'called' && e.callers.length > 0) ||
          (only === 'uncalled' && e.callers.length === 0) ||
          (only === 'unknown' && (unknownShape(e.params.query) || unknownShape(e.params.body)))) &&
        (!q || text(e).includes(q)),
    )
  }, [all, query, repo, module, method, only])

  const groups = useMemo(() => {
    const by = new Map<string, Group>()
    for (const e of shown) {
      const key = `${e.repo}\u0000${e.module ?? ''}`
      const g = by.get(key) ?? by.set(key, { key, module: e.module, repo: e.repo, items: [] }).get(key)!
      g.items.push(e)
    }
    // Routes no module owns go after the repo's modules.
    return [...by.values()].sort((a, b) => a.repo.localeCompare(b.repo) || Number(!a.module) - Number(!b.module) || (a.module ?? '').localeCompare(b.module ?? ''))
  }, [shown])

  if (error) return <div className="fatal">Не удалось прочитать роуты: {error}</div>
  if (!report)
    return (
      <div className="empty">
        <Bard size={90} mood="think" />
        <h2>Читаю роуты бэкендов…</h2>
        <p className="muted">Ищу контроллеры, их параметры и вызовы из клиентских реп.</p>
      </div>
    )

  const called = all.filter((e) => e.callers.length > 0).length
  const unknown = all.filter((e) => unknownShape(e.params.query) || unknownShape(e.params.body)).length
  const skipped = report.repos.filter((r) => r.skipped)

  return (
    <div className="scroll-pane">
      <div className="pane-inner stats dead endpoints">
        <div className="toolbar">
          <h2>Эндпоинты</h2>
          <button onClick={onReload} disabled={loading}>
            {loading ? 'Читаю…' : '↻ Пересчитать'}
          </button>
        </div>

        <div className="st-tiles">
          <Tile value={all.length} label="эндпоинтов" active={only === 'all'} onClick={() => setOnly('all')} />
          <Tile value={called} label="вызываются клиентами" active={only === 'called'} onClick={() => setOnly(only === 'called' ? 'all' : 'called')} />
          <Tile value={all.length - called} label="без найденного клиента" active={only === 'uncalled'} onClick={() => setOnly(only === 'uncalled' ? 'all' : 'uncalled')} />
          <Tile
            value={unknown}
            label="с нераскрытым body / query"
            active={only === 'unknown'}
            onClick={() => setOnly(only === 'unknown' ? 'all' : 'unknown')}
            hint="Обработчик принимает body или query, но его поля не удалось прочитать из кода — причина указана у эндпоинта"
          />
        </div>

        <p className="muted small">
          Роуты читаются из NestJS-контроллеров привязанных реп. <b>Path</b>-параметры берутся из самого пути, <b>query</b> и <b>body</b> — из
          декораторов обработчика; DTO раскрывается до полей, если его форма записана в коде (класс, интерфейс или zod-схема).
          Чего прочитать нельзя, помечено «неизвестно» с причиной — поля не угадываются. Клиенты — вызовы из привязанных реп, совпавшие
          с роутом по методу и пути. Плитки работают как фильтр.
        </p>
        {(skipped.length > 0 || report.callers_note) && (
          <p className="warn small">
            {skipped.map((r) => `${r.name}: пропущена — ${r.skipped}. `)}
            {report.callers_note && 'Список клиентов может быть неполным: не все репы привязаны на этом компьютере.'}
          </p>
        )}

        <div className="dead-filters">
          <input placeholder="Фильтр по пути, обработчику, файлу, полю, DTO…" value={query} onChange={(e) => setQuery(e.target.value)} />
          <select
            value={repo}
            onChange={(e) => {
              setRepo(e.target.value)
              setModule('')
            }}
            title="Репозиторий"
          >
            <option value="">все репы</option>
            {serverRepos.map((r) => (
              <option key={r} value={r}>
                {r}
              </option>
            ))}
          </select>
          <select value={module} onChange={(e) => setModule(e.target.value)} title="Модуль">
            <option value="">все модули</option>
            {modules.map((m) => (
              <option key={m} value={m || '-'}>
                {m || 'вне модулей'}
              </option>
            ))}
          </select>
          <div className="seg">
            {['', ...METHODS].map((m) => (
              <button key={m} className={method === m ? 'active' : ''} onClick={() => setMethod(m)}>
                {m || 'Все'}
              </button>
            ))}
          </div>
        </div>

        <p className="muted small">
          Показано {shown.length} из {all.length}
        </p>
        {all.length === 0 && <p className="muted">В привязанных репах не найдено ни одного NestJS-контроллера.</p>}
        {all.length > 0 && shown.length === 0 && <p className="muted">Ничего не найдено по фильтру.</p>}
        {groups.map((g) => (
          <GroupCard key={g.key} group={g} repos={repos} onOpen={onOpen} startOpen={shown.length <= OPEN_UP_TO} />
        ))}
      </div>
    </div>
  )
}

function Tile(props: { value: number; label: string; active: boolean; onClick: () => void; hint?: string }) {
  return (
    <button className={`st-tile ep-tile ${props.active ? 'active' : ''}`} onClick={props.onClick} title={props.hint}>
      <div className="st-tile-value">{props.value}</div>
      <div className="st-tile-label">{props.label}</div>
    </button>
  )
}

function GroupCard({ group: g, repos, onOpen, startOpen }: { group: Group; repos: Repo[]; onOpen: (id: string) => void; startOpen: boolean }) {
  const [open, setOpen] = useState(startOpen)
  useEffect(() => setOpen(startOpen), [startOpen])
  return (
    <section className="st-card dead-group" style={{ '--c': repoColor(repos, g.repo) } as CSSProperties}>
      <h3>
        <button className="ep-fold" onClick={() => setOpen(!open)} aria-expanded={open} title={open ? 'Свернуть' : 'Развернуть'}>
          {open ? '▾' : '▸'}
        </button>
        {g.module ? (
          <button className="link" onClick={() => onOpen(g.module!)} title="Открыть модуль">
            {g.module}
          </button>
        ) : (
          <button className="link" onClick={() => setOpen(!open)}>
            {g.repo} · вне модулей
          </button>
        )}
        <span className="muted small"> · эндпоинтов: {g.items.length}</span>
      </h3>
      {open && (
        <div className="ep-list">
          {g.items.map((e) => (
            <Row key={keyOf(e)} e={e} repos={repos} onOpen={onOpen} />
          ))}
        </div>
      )}
    </section>
  )
}

function summary(e: Endpoint): string {
  const p = e.params
  const one = (label: string, s: ParamSet) => (s.status === 'none' ? null : `${label}: ${s.dto ?? s.fields.length}${unknownShape(s) ? ' ?' : ''}`)
  return [p.path.length ? `path: ${p.path.length}` : null, one('query', p.query), one('body', p.body), p.upload ? 'файл' : null].filter(Boolean).join(' · ')
}

function Row({ e, repos, onOpen }: { e: Endpoint; repos: Repo[]; onOpen: (id: string) => void }) {
  const [open, setOpen] = useState(false)
  const p = e.params
  return (
    <article className={`ep-row ${open ? 'open' : ''}`}>
      <header>
        <span className={`ep-method m-${e.method.toLowerCase()}`}>{e.method}</span>
        <button className="ep-path" onClick={() => setOpen(!open)} aria-expanded={open} title="Параметры и клиенты">
          {e.path}
        </button>
        <span className="muted small ep-sum">{summary(e)}</span>
        {e.external && (
          <span className="muted small" title="Может вызываться снаружи привязанных реп">
            {EXTERNAL_LABEL[e.external] ?? e.external}
          </span>
        )}
        <span className={`ep-callers ${e.callers.length ? '' : 'none'}`} title="Найдено клиентских вызовов">
          ← {e.callers.length}
        </span>
        <a href={editorLink(e.abs, e.line)} className="muted small ep-src" title={`${e.handler} — открыть в VS Code`}>
          {e.handler} · {e.file.split('/').pop()}:{e.line}
        </a>
      </header>
      {open && (
        <div className="ep-body">
          <div className="ep-grid">
            <span className="label">Обработчик</span>
            <span>
              <code>{e.handler}</code>{' '}
              <a href={editorLink(e.abs, e.line)} title="Открыть в VS Code">
                {e.repo}/{e.file}:{e.line}
              </a>
            </span>
            <span className="label">Path</span>
            <span>{p.path.length ? <Fields fields={p.path} /> : <span className="muted">нет</span>}</span>
            <span className="label">Query</span>
            <Shape set={p.query} />
            <span className="label">Body</span>
            <Shape set={p.body} upload={p.upload} />
            {p.headers.length > 0 && (
              <>
                <span className="label">Заголовки</span>
                <span>
                  <Fields fields={p.headers} />
                </span>
              </>
            )}
          </div>
          {p.raw_request && (
            <p className="muted small">
              Обработчик берёт сырой запрос (<code>@Req()</code>) — обычно ради пользователя из сессии, но он может читать и то, чего в списке нет.
            </p>
          )}
          <div className="ep-callers-list">
            <span className="label">Клиенты · {e.callers.length}</span>
            {e.callers.length === 0 && <span className="muted small">В привязанных репах вызовов не найдено.</span>}
            <ul className="dead-list">
              {e.callers.map((c) => (
                <li key={`${c.abs}:${c.line}`}>
                  {c.module ? (
                    <button className="chip" style={{ '--c': repoColor(repos, c.repo) } as CSSProperties} onClick={() => onOpen(c.module!)}>
                      {c.module}
                    </button>
                  ) : (
                    <span className="chip" style={{ '--c': repoColor(repos, c.repo) } as CSSProperties}>
                      {c.repo}
                    </span>
                  )}
                  <a href={editorLink(c.abs, c.line)} title="Открыть вызов в VS Code">
                    {c.file}:{c.line}
                  </a>
                  <code className="muted small">{c.call}</code>
                </li>
              ))}
            </ul>
          </div>
        </div>
      )}
    </article>
  )
}

function Fields({ fields }: { fields: ParamField[] }) {
  return (
    <span className="ep-fields">
      {fields.map((f) => (
        <span
          key={f.name}
          className={`ep-field ${f.optional ? 'opt' : ''}`}
          title={f.optional === null ? 'Обязательность по коду не видна' : f.optional ? 'Необязательное' : 'Обязательное'}
        >
          <b>
            {f.name}
            {f.optional === true && '?'}
          </b>
          {f.ty && <span className="muted">: {f.ty}</span>}
          {f.optional === null && <sup className="muted">?</sup>}
        </span>
      ))}
    </span>
  )
}

function Shape({ set, upload }: { set: ParamSet; upload?: boolean }) {
  if (set.status === 'none') return <span className="muted">{upload ? 'файл (multipart)' : 'не объявлен'}</span>
  return (
    <span>
      {set.dto && <code className="ep-dto">{set.dto}</code>}
      {upload && <span className="muted small"> + файл (multipart) </span>}
      {set.fields.length > 0 && <Fields fields={set.fields} />}
      {set.status === 'known' && set.fields.length === 0 && <span className="muted">пустой объект</span>}
      {unknownShape(set) && (
        <span className="ep-unknown" title="Поля не угаданы: показано только то, что записано в коде">
          {set.status === 'partial' ? 'остальное неизвестно' : 'форма неизвестна'}
          {set.note && <span className="muted">: {set.note}</span>}
        </span>
      )}
    </span>
  )
}
