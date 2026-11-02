import { useMemo, useState, type CSSProperties } from 'react'
import { editorLink, repoColor, type DeadEndpoint, type DeadExport, type DeadFile, type DeadReport, type Repo } from './api'
import Bard from './Bard'
import './insights.css'

const KIND_LABEL: Record<string, string> = {
  function: 'функция',
  class: 'класс',
  const: 'константа',
  type: 'тип',
  interface: 'интерфейс',
  enum: 'enum',
  namespace: 'namespace',
  default: 'default',
  other: 'экспорт',
}

const EXTERNAL_LABEL: Record<string, string> = {
  webhook: 'вебхук провайдера',
  public: 'публичный',
  infra: 'инфраструктура',
  dev: 'только не в проде',
  ops: 'ручная операция',
}

type Group = { module: string | null; files: DeadFile[]; exports: DeadExport[]; endpoints: DeadEndpoint[] }

/** Unused files, exports and endpoints, grouped by module; each item opens in the local VS Code. */
export default function DeadCode(props: {
  report: DeadReport | null
  loading: boolean
  error: string | null
  repos: Repo[]
  onReload: () => void
  onOpen: (id: string) => void
}) {
  const { report, loading, error, repos, onReload, onOpen } = props
  const [query, setQuery] = useState('')
  const [show, setShow] = useState<'all' | 'files' | 'exports' | 'endpoints'>('all')

  const groups = useMemo(() => {
    if (!report) return []
    const q = query.trim().toLowerCase()
    const hit = (...s: (string | null)[]) => !q || s.some((x) => x?.toLowerCase().includes(q))
    const by = new Map<string, Group>()
    const slot = (m: string | null) => by.get(m ?? '') ?? by.set(m ?? '', { module: m, files: [], exports: [], endpoints: [] }).get(m ?? '')!
    const on = (kind: typeof show) => show === 'all' || show === kind
    if (on('files')) for (const f of report.files) if (hit(f.path, f.module)) slot(f.module).files.push(f)
    if (on('exports')) for (const e of report.exports) if (hit(e.path, e.name, e.module)) slot(e.module).exports.push(e)
    if (on('endpoints'))
      for (const e of report.endpoints) if (hit(e.path, e.method, e.handler, e.module)) slot(e.module).endpoints.push(e)
    const size = (g: Group) => g.files.length * 3 + g.exports.length + g.endpoints.length * 2
    return [...by.values()].sort((a, b) => size(b) - size(a) || (a.module ?? '~').localeCompare(b.module ?? '~'))
  }, [report, query, show])

  if (error) return <div className="fatal">Не удалось проанализировать код: {error}</div>
  if (!report)
    return (
      <div className="empty">
        <Bard size={90} mood="think" />
        <h2>Ищу неиспользуемый код…</h2>
        <p className="muted">Строю граф импортов по всем файлам привязанных реп.</p>
      </div>
    )

  const lines = report.files.reduce((s, f) => s + f.lines, 0)
  const analysed = report.repos.filter((r) => !r.skipped)
  const q = query.trim().toLowerCase()
  const deps = report.deps.filter((d) => !q || [d.name, d.path, d.repo].some((s) => s.toLowerCase().includes(q)))
  const openEndpoints = report.endpoints.filter((e) => !e.external).length

  return (
    <div className="scroll-pane">
      <div className="pane-inner stats dead">
        <div className="toolbar">
          <h2>Мёртвый код</h2>
          <button onClick={onReload} disabled={loading}>
            {loading ? 'Анализ…' : '↻ Пересчитать'}
          </button>
        </div>

        <div className="st-tiles">
          <div className="st-tile">
            <div className="st-tile-value">{report.files.length}</div>
            <div className="st-tile-label">недостижимых файлов</div>
          </div>
          <div className="st-tile">
            <div className="st-tile-value">{lines}</div>
            <div className="st-tile-label">строк в них</div>
          </div>
          <div className="st-tile">
            <div className="st-tile-value">{report.exports.length}</div>
            <div className="st-tile-label">неиспользуемых экспортов</div>
          </div>
          <div className="st-tile" title={`Ещё ${report.endpoints.length - openEndpoints} могут вызываться снаружи: вебхуки, публичные страницы, health-чеки`}>
            <div className="st-tile-value">{openEndpoints}</div>
            <div className="st-tile-label">эндпоинтов без клиента</div>
          </div>
          <div className="st-tile">
            <div className="st-tile-value">{report.deps.length}</div>
            <div className="st-tile-label">лишних npm-зависимостей</div>
          </div>
          <div className="st-tile">
            <div className="st-tile-value">{analysed.reduce((s, r) => s + r.files, 0)}</div>
            <div className="st-tile-label">файлов проверено</div>
          </div>
        </div>

        <p className="muted small">
          <b>Недостижимый файл</b> — до него нельзя дойти по импортам ни от одной точки входа (main, роуты, миграции,
          конфиги, файлы из glob-шаблонов). <b>Неиспользуемый экспорт</b> — его никто не импортирует и он не используется
          внутри своего файла. <b>Эндпоинт без клиента</b> — роут бэкенда, который не вызывает ни одна привязанная репа;
          вебхуки провайдеров и публичные роуты помечены отдельно: доказать, что они не нужны, отсюда нельзя. Тесты не
          считаются использованием. Анализ статический: код, вызываемый через рефлексию, DI по строке или снаружи (другим
          сервисом), тоже попадёт сюда — проверьте перед удалением.
        </p>
        <div className="dead-repos">
          {report.repos.map((r) => (
            <span key={r.name} className="chip" style={{ '--c': repoColor(repos, r.name) } as CSSProperties}>
              {r.name}: {r.skipped ? `пропущена — ${r.skipped}` : `${r.files} файлов, точек входа: ${r.entries}`}
            </span>
          ))}
        </div>

        <div className="dead-filters">
          <input placeholder="Фильтр по пути, имени, модулю…" value={query} onChange={(e) => setQuery(e.target.value)} />
          <div className="seg">
            {(['all', 'files', 'exports', 'endpoints'] as const).map((s) => (
              <button key={s} className={show === s ? 'active' : ''} onClick={() => setShow(s)}>
                {s === 'all' ? 'Всё' : s === 'files' ? 'Файлы' : s === 'exports' ? 'Экспорты' : 'Эндпоинты'}
              </button>
            ))}
          </div>
        </div>

        {deps.length > 0 && (
          <section className="st-card dead-group">
            <h3>
              <div className="st-tile-label">npm-зависимости без использования</div>
              <span className="muted small"> · {deps.length}</span>
            </h3>
            <ul className="dead-list">
              {deps.map((d) => (
                <li key={`${d.abs}:${d.name}`}>
                  <span className="dead-tag">{d.dev ? 'dev' : 'prod'}</span>
                  <code>{d.name}</code>
                  <a href={editorLink(d.abs)} className="muted small" title="Открыть в VS Code">
                    {d.repo}/{d.path}
                  </a>
                  {d.only_dead && <span className="muted small">только в недостижимых файлах</span>}
                </li>
              ))}
            </ul>
          </section>
        )}

        {report.notes.length > 0 && (
          <ul className="muted small">
            {report.notes.map((n) => (
              <li key={n}>{n}</li>
            ))}
          </ul>
        )}

        {groups.length === 0 && <p className="muted">Ничего не найдено{query ? ' по фильтру' : ' — весь код используется'}.</p>}
        {groups.map((g) => (
          <section key={g.module ?? ''} className="st-card dead-group" style={{ '--c': repoColor(repos, (g.module ?? g.files[0]?.repo ?? g.exports[0]?.repo ?? g.endpoints[0]?.repo)?.split('/')[0]) } as CSSProperties}>
            <h3>
              {g.module ? (
                <button className="link" onClick={() => onOpen(g.module!)}>
                  {g.module}
                </button>
              ) : (
                <div className="st-tile-label">вне модулей</div>
              )}
              <span className="muted small">
                {g.files.length > 0 && ` · файлов: ${g.files.length}`}
                {g.exports.length > 0 && ` · экспортов: ${g.exports.length}`}
                {g.endpoints.length > 0 && ` · эндпоинтов: ${g.endpoints.length}`}
              </span>
            </h3>
            <ul className="dead-list">
              {g.files.map((f) => (
                <li key={f.abs}>
                  <span className="dead-tag file">файл</span>
                  <a href={editorLink(f.abs)} title="Открыть в VS Code">
                    {f.path}
                  </a>
                  <span className="muted small">{f.lines ? `${f.lines} стр.` : 'пустой'}</span>
                </li>
              ))}
              {g.exports.map((e) => (
                <li key={`${e.abs}:${e.line}:${e.name}`}>
                  <span className="dead-tag">{KIND_LABEL[e.kind] ?? e.kind}</span>
                  <code>{e.name}</code>
                  <a href={editorLink(e.abs, e.line)} className="muted small" title="Открыть в VS Code">
                    {e.path}:{e.line}
                  </a>
                </li>
              ))}
              {g.endpoints.map((e) => (
                <li key={`${e.abs}:${e.line}:${e.method}:${e.path}`}>
                  <span className="dead-tag">{e.method}</span>
                  <code>{e.path}</code>
                  <a href={editorLink(e.abs, e.line)} className="muted small" title={`${e.handler} — открыть в VS Code`}>
                    {e.file}:{e.line}
                  </a>
                  {e.external && (
                    <span className="muted small" title="Может вызываться снаружи — неиспользуемым не считается">
                      {EXTERNAL_LABEL[e.external] ?? e.external}
                    </span>
                  )}
                </li>
              ))}
            </ul>
          </section>
        ))}
      </div>
    </div>
  )
}
