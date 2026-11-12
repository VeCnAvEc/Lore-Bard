import { useCallback, useEffect, useMemo, useState, type CSSProperties } from 'react'
import { api, formatDate, repoColor, type DeadReport, type Entry, type Graph, type Hit, type Module, type Project, type Repo } from './api'
import GraphView from './GraphView'
import Markdown from './Markdown'
import { Commits, EditModuleButton, EditorProvider, EntryActions, NewEntryButton, NewModuleButton } from './Editors'
import ProjectSwitcher from './ProjectSwitcher'
import { ToastProvider } from './Toasts'
import Stats from './Stats'
import DeadCode from './DeadCode'
import Digest from './Digest'
import Endpoints, { useEndpoints } from './Endpoints'
import Risks, { useRisks } from './Risks'
import SyncIndicator from './SyncIndicator'
import Bard from './Bard'
import { THEME_LABEL, useTheme } from './theme'

type Tab = 'graph' | 'timeline' | 'digest' | 'stats' | 'endpoints' | 'dead' | 'risks' | 'brief'
const TAB_LABELS: Record<Tab, string> = {
  graph: 'Граф',
  timeline: 'Лента',
  digest: 'Дайджест',
  stats: 'Статистика',
  endpoints: 'Эндпоинты',
  dead: 'Мёртвый код',
  risks: 'Риски',
  brief: 'Сага для агента',
}

const KINDS = ['fix', 'feature', 'refactor', 'decision', 'incident', 'note']

function stripH1(body: string) {
  return body.replace(/^\s*# .*\n+/, '')
}

function useCopy() {
  const [copied, setCopied] = useState(false)
  const copy = useCallback(async (text: string) => {
    await navigator.clipboard.writeText(text)
    setCopied(true)
    setTimeout(() => setCopied(false), 1500)
  }, [])
  return { copied, copy }
}

/**
 * The unused-code report, fetched on first need (the dead-code tab, or the graph overlay switched on)
 * and kept per project; the analysis reads the whole repo, so focus/refresh don't redo it.
 */
function useDeadCode(projectName: string | undefined, tabOpen: boolean) {
  const [on, setOn] = useState(false)
  const [report, setReport] = useState<DeadReport | null>(null)
  const [loading, setLoading] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const reload = useCallback(() => {
    setLoading(true)
    api
      .dead()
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
  const needed = on || tabOpen
  useEffect(() => {
    if (needed && projectName && !report && !loading && !error) reload()
  }, [needed, projectName, report, loading, error, reload])
  const toggle = useCallback(() => setOn((v) => !v), [])
  return { on, toggle, report, loading, error, reload }
}

export default function App() {
  const [project, setProject] = useState<Project | null>(null)
  const [graph, setGraph] = useState<Graph>({ nodes: [], edges: [] })
  const [error, setError] = useState<string | null>(null)
  const [tab, setTab] = useState<Tab>('graph')
  const theme = useTheme()
  const [selected, setSelected] = useState<string | null>(null)
  const [hidden, setHidden] = useState<Set<string>>(new Set())
  const [version, setVersion] = useState(0)
  const dead = useDeadCode(project?.name, tab === 'dead')
  const risks = useRisks(version)
  const endpoints = useEndpoints(project?.name, tab === 'endpoints')

  const reload = useCallback(async () => {
    try {
      const [p, g] = await Promise.all([api.project(), api.graph()])
      setProject(p)
      setGraph(g)
      setError(null)
      setVersion((v) => v + 1)
    } catch (e) {
      setError(String(e))
    }
  }, [])

  useEffect(() => {
    reload()
    window.addEventListener('focus', reload)
    return () => window.removeEventListener('focus', reload)
  }, [reload])

  useEffect(() => {
    if (project) document.title = `${project.name} · Lore Bard`
  }, [project])

  const toggleRepo = (name: string) =>
    setHidden((h) => {
      const next = new Set(h)
      next.has(name) ? next.delete(name) : next.add(name)
      return next
    })

  const open = (id: string) => {
    setSelected(id)
  }

  const switchProject = () => {
    setSelected(null)
    setHidden(new Set())
    reload()
  }

  const onSaved = (openModule?: string) => {
    reload()
    if (openModule) setSelected(openModule)
  }

  if (error && !project)
    return (
      <div className="fatal">
        <Bard size={96} mood="think" />
        <h2>Бард не может достучаться до API</h2>
        <p className="muted">Запущен ли `lore serve`? {error}</p>
      </div>
    )
  if (!project)
    return (
      <div className="fatal">
        <Bard size={96} mood="sing" />
        <p className="muted">Бард настраивает лютню…</p>
      </div>
    )

  return (
    <ToastProvider>
    <EditorProvider graph={graph} repos={project.repos} onSaved={onSaved}>
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <span className="logo" title="Lore Bard — хранитель саги проекта">
            <Bard size={36} mood={tab === 'brief' ? 'sing' : 'idle'} />
          </span>
          <div>
            <div className="project-name">{project.name}</div>
            {project.description && <div className="project-desc">{project.description}</div>}
          </div>
          <ProjectSwitcher current={project.name} onSwitch={switchProject} />
        </div>
        <nav className="tabs">
          {(Object.keys(TAB_LABELS) as Tab[]).map((t) => (
            <button key={t} className={tab === t ? 'active' : ''} onClick={() => setTab(t)}>
              {TAB_LABELS[t]}
            </button>
          ))}
        </nav>
        <SearchBox onOpen={(h) => (h.kind === 'module' ? open(h.id) : setTab(h.kind === 'risk' ? 'risks' : 'timeline'))} />
        <SyncIndicator onPulled={reload} />
        <button className="icon-btn theme-btn" title={`Тема: ${THEME_LABEL[theme.choice]} (нажмите, чтобы сменить)`} onClick={theme.cycle}>
          {THEME_LABEL[theme.choice].split(' ')[0]}
        </button>
        <button className="icon-btn" title="Обновить данные" onClick={reload}>
          ↻
        </button>
      </header>

      <div className="layout">
        <Sidebar project={project} graph={graph} hidden={hidden} selected={selected} onToggle={toggleRepo} onOpen={open} />
        <main className="content">
          {tab === 'graph' && (
            <GraphView
              graph={graph}
              repos={project.repos}
              hidden={hidden}
              selected={selected}
              onSelect={setSelected}
              storageKey={`lore:${project.name}`}
              dead={dead.on ? dead.report : null}
              deadLoading={dead.on && dead.loading}
              onToggleDead={dead.toggle}
              onShowDead={() => setTab('dead')}
              risks={risks.risks}
              onShowRisks={() => setTab('risks')}
            />
          )}
          {tab === 'timeline' && <Timeline repos={project.repos} version={version} onOpen={open} />}
          {tab === 'digest' && <Digest repos={project.repos} version={version} onOpen={open} onShowRisks={() => setTab('risks')} />}
          {tab === 'stats' && <Stats repos={project.repos} version={version} onOpen={open} />}
          {tab === 'endpoints' && (
            <Endpoints report={endpoints.report} loading={endpoints.loading} error={endpoints.error} repos={project.repos} onReload={endpoints.reload} onOpen={open} />
          )}
          {tab === 'dead' && (
            <DeadCode report={dead.report} loading={dead.loading} error={dead.error} repos={project.repos} onReload={dead.reload} onOpen={open} />
          )}
          {tab === 'risks' && <Risks risks={risks.risks} error={risks.error} repos={project.repos} onChanged={risks.reload} onOpen={open} />}
          {tab === 'brief' &&<Brief selected={selected} version={version} />}
        </main>
        {selected && (
          <ModulePanel
            key={selected}
            id={selected}
            graph={graph}
            repos={project.repos}
            version={version}
            onOpen={open}
            onClose={() => setSelected(null)}
          />
        )}
      </div>
    </div>
    </EditorProvider>
    </ToastProvider>
  )
}

function Sidebar(props: {
  project: Project
  graph: Graph
  hidden: Set<string>
  selected: string | null
  onToggle: (repo: string) => void
  onOpen: (id: string) => void
}) {
  const { project, graph, hidden, selected, onToggle, onOpen } = props
  const [filter, setFilter] = useState('')
  const groups = useMemo(() => {
    const names = [...project.repos.map((r) => r.name)]
    if (graph.nodes.some((n) => !n.repo)) names.push('shared')
    return names.map((name) => ({
      name,
      modules: graph.nodes.filter((n) => (n.repo ?? 'shared') === name && n.id.includes(filter.toLowerCase())),
    }))
  }, [project, graph, filter])

  return (
    <aside className="sidebar">
      <div className="section-label">Репозитории</div>
      {project.repos.length === 0 && <p className="muted small">Реп пока нет — `lore repo add`.</p>}
      {project.repos.map((r) => (
        <label key={r.name} className="repo-row" title={r.local_path ?? 'not cloned on this machine'}>
          <input type="checkbox" checked={!hidden.has(r.name)} onChange={() => onToggle(r.name)} />
          <span className="dot" style={{ background: repoColor(project.repos, r.name) }} />
          <span className="repo-name">{r.name}</span>
          <span className="muted small">{r.stack?.join(' · ')}</span>
          {!r.local_path && <span className="warn small" title="not cloned on this machine">○</span>}
        </label>
      ))}

      <div className="section-label">
        Модули <span className="muted">{graph.nodes.filter((n) => !n.missing).length}</span>
      </div>
      <input className="filter" placeholder="Фильтр модулей…" value={filter} onChange={(e) => setFilter(e.target.value)} />
      <NewModuleButton />
      <div className="module-list">
        {groups.map(
          (g) =>
            g.modules.length > 0 && (
              <div key={g.name} className="module-group">
                <div className="module-group-name" style={{ color: repoColor(project.repos, g.name) }}>
                  {g.name}
                </div>
                {g.modules.map((n) => (
                  <button
                    key={n.id}
                    className={`module-item ${n.id === selected ? 'active' : ''} ${n.missing ? 'missing' : ''}`}
                    onClick={() => onOpen(n.id)}
                    title={n.summary || n.id}
                  >
                    <span>{n.id.slice(n.id.indexOf('/') + 1) || n.id}</span>
                    {n.entries > 0 && <span className="count">{n.entries}</span>}
                  </button>
                ))}
              </div>
            ),
        )}
      </div>
    </aside>
  )
}

function SearchBox({ onOpen }: { onOpen: (hit: Hit) => void }) {
  const [query, setQuery] = useState('')
  const [hits, setHits] = useState<Hit[]>([])
  const [focused, setFocused] = useState(false)

  useEffect(() => {
    if (!query.trim()) return setHits([])
    const t = setTimeout(() => api.search(query).then(setHits).catch(() => setHits([])), 180)
    return () => clearTimeout(t)
  }, [query])

  return (
    <div className="search">
      <input
        placeholder="Поиск по докам и изменениям…"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
        onFocus={() => setFocused(true)}
        onBlur={() => setTimeout(() => setFocused(false), 150)}
      />
      {focused && query && (
        <div className="search-results">
          {hits.length === 0 && <div className="muted small pad empty-hint"><Bard size={28} mood="think" /> Бард такого не припомнит</div>}
          {hits.map((h) => (
            <button key={`${h.kind}:${h.id}`} onMouseDown={() => onOpen(h)}>
              <span className={`kind kind-${h.kind}`}>{h.kind}</span>
              <span className="hit-title">{h.title}</span>
              <span className="hit-snippet">{h.snippet}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

function EntryCard({ entry, repos, onOpen, defaultOpen = false }: { entry: Entry; repos: Repo[]; onOpen: (id: string) => void; defaultOpen?: boolean }) {
  const [expanded, setExpanded] = useState(defaultOpen)
  return (
    <article className={`entry ${expanded ? 'expanded' : ''}`}>
      <header onClick={() => setExpanded(!expanded)}>
        <span className={`kind kind-${entry.kind}`}>{entry.kind}</span>
        <span className="entry-title">{entry.title}</span>
        <span className="muted small">{formatDate(entry.date)}</span>
      </header>
      <div className="entry-meta">
        {entry.modules?.map((m) => (
          <button
            key={m}
            className="chip"
            style={{ '--c': repoColor(repos, m.split('/')[0]) } as CSSProperties}
            onClick={() => onOpen(m)}
          >
            {m}
          </button>
        ))}
        {entry.agent && <span className="muted small">агент: {entry.agent}</span>}
        {entry.author && <span className="muted small">· {entry.author}</span>}
        <Commits entry={entry} />
        <EntryActions entry={entry} />
      </div>
      {expanded && <Markdown>{stripH1(entry.body)}</Markdown>}
    </article>
  )
}

function Timeline({ repos, version, onOpen }: { repos: Repo[]; version: number; onOpen: (id: string) => void }) {
  const [entries, setEntries] = useState<Entry[]>([])
  const [kinds, setKinds] = useState<Set<string>>(new Set())

  useEffect(() => {
    api.entries().then(setEntries)
  }, [version])

  const shown = entries.filter((e) => kinds.size === 0 || kinds.has(e.kind))
  const toggle = (k: string) =>
    setKinds((s) => {
      const next = new Set(s)
      next.has(k) ? next.delete(k) : next.add(k)
      return next
    })

  return (
    <div className="scroll-pane">
      <div className="pane-inner">
        <div className="toolbar">
          <h2>Лента изменений</h2>
          <NewEntryButton />
          <div className="kind-filters">
            {KINDS.map((k) => (
              <button key={k} className={`kind kind-${k} ${kinds.has(k) ? 'on' : kinds.size ? 'off' : ''}`} onClick={() => toggle(k)}>
                {k}
              </button>
            ))}
          </div>
        </div>
        {shown.length === 0 && <div className="empty-bard"><Bard size={88} mood="sleep" /><p className="muted">Сага пока пуста. Агенты добавляют записи через <code>lore log</code> или MCP-инструмент <code>lore_log_change</code>.</p></div>}
        {shown.map((e) => (
          <EntryCard key={e.id} entry={e} repos={repos} onOpen={onOpen} />
        ))}
      </div>
    </div>
  )
}

function Brief({ selected, version }: { selected: string | null; version: number }) {
  const [markdown, setMarkdown] = useState('')
  const [raw, setRaw] = useState(false)
  const { copied, copy } = useCopy()

  useEffect(() => {
    api.brief(selected ? [selected] : []).then((r) => setMarkdown(r.markdown))
  }, [selected, version])

  return (
    <div className="scroll-pane">
      <div className="pane-inner">
        <div className="toolbar">
          <h2 className="brief-title"><Bard size={40} mood="sing" /> Сага для агента{selected && <span className="muted"> · фокус {selected}</span>}</h2>
          <div className="row">
            <button className="btn ghost" onClick={() => setRaw(!raw)}>
              {raw ? 'Отформатировано' : 'Исходник'}
            </button>
            <button className="btn" onClick={() => copy(markdown)}>
              {copied ? 'Скопировано' : 'Скопировать для агента'}
            </button>
          </div>
        </div>
        <p className="muted small">
          Вставьте это любому агенту, чтобы ввести его в курс дела, — или пусть он сам вызовет <code>lore tell --for "задача"</code>. Выберите модуль, чтобы сфокусировать сагу на нём.
        </p>
        {raw ? <pre className="raw">{markdown}</pre> : <Markdown>{markdown}</Markdown>}
      </div>
    </div>
  )
}

function ModulePanel(props: {
  id: string
  graph: Graph
  repos: Repo[]
  version: number
  onOpen: (id: string) => void
  onClose: () => void
}) {
  const { id, graph, repos, version, onOpen, onClose } = props
  const [data, setData] = useState<{ module: Module; entries: Entry[] } | null>(null)
  const [missing, setMissing] = useState(false)
  const { copied, copy } = useCopy()

  useEffect(() => {
    api
      .module(id)
      .then((d) => {
        setData(d)
        setMissing(false)
      })
      .catch(() => setMissing(true))
  }, [id, version])

  const usedBy = graph.edges.filter((e) => e.target === id).map((e) => e.source)
  const dependsOn = graph.edges.filter((e) => e.source === id).map((e) => e.target)
  const color = repoColor(repos, id.split('/')[0])

  const copyBrief = async () => copy((await api.brief([id])).markdown)
  const size = usePanelSize()

  return (
    <>
    {!size.full && (
      <div
        className="panel-resizer"
        role="separator"
        aria-orientation="vertical"
        title="Потяните, чтобы изменить ширину. Двойной клик — ширина по умолчанию"
        onPointerDown={size.startDrag}
        onDoubleClick={size.reset}
      />
    )}
    <aside
      className={`panel ${size.full ? 'full' : ''}`}
      style={{ '--c': color, ...(size.width && !size.full ? { width: size.width } : {}) } as CSSProperties}
    >
      <div className="panel-head">
        <div>
          <div className="panel-id">{id}</div>
          <h2>{data?.module.title ?? id.split('/').pop()}</h2>
        </div>
        <div className="panel-actions">
          <button className="icon-btn" onClick={size.toggleFull} title={size.full ? 'Свернуть в боковую панель (Esc)' : 'Развернуть на весь экран'}>
            {size.full ? '⤡' : '⤢'}
          </button>
          <button className="icon-btn" onClick={onClose} title="Закрыть">
            ✕
          </button>
        </div>
      </div>

      {missing && (
        <div className="panel-body">
          <p className="muted">На этот модуль ссылаются как на зависимость, но описания у него пока нет.</p>
          <pre>lore module set {id} --summary "..."</pre>
          <EditModuleButton id={id} create />
        </div>
      )}

      {data && (
        <div className="panel-body">
          {data.module.summary && <p className="summary">{data.module.summary}</p>}
          <div className="facts">
            {data.module.paths && data.module.paths.length > 0 && (
              <div>
                <span className="label">Код</span>
                {data.module.paths.map((p) => (
                  <code key={p}>{p}</code>
                ))}
              </div>
            )}
            {dependsOn.length > 0 && (
              <div>
                <span className="label">Использует</span>
                {dependsOn.map((d) => (
                  <button key={d} className="chip" style={{ '--c': repoColor(repos, d.split('/')[0]) } as CSSProperties} onClick={() => onOpen(d)}>
                    {d}
                  </button>
                ))}
              </div>
            )}
            {usedBy.length > 0 && (
              <div>
                <span className="label">Используется в</span>
                {usedBy.map((d) => (
                  <button key={d} className="chip" style={{ '--c': repoColor(repos, d.split('/')[0]) } as CSSProperties} onClick={() => onOpen(d)}>
                    {d}
                  </button>
                ))}
              </div>
            )}
            {data.module.tags && data.module.tags.length > 0 && (
              <div>
                <span className="label">Теги</span>
                {data.module.tags.map((t) => (
                  <span key={t} className="tag">
                    {t}
                  </span>
                ))}
              </div>
            )}
          </div>
          <div className="row">
            <button className="btn" onClick={copyBrief}>
              {copied ? 'Скопировано' : 'Скопировать сагу для агента'}
            </button>
            <EditModuleButton id={id} />
            <NewEntryButton modules={[id]} className="btn ghost" />
            <span className="muted small">{data.module.file}</span>
          </div>

          <Markdown>{stripH1(data.module.body)}</Markdown>

          <h3 className="history-title">
            История <span className="muted">{data.entries.length}</span>
          </h3>
          {data.entries.length === 0 && <p className="muted small">Изменений по этому модулю пока не записано.</p>}
          {data.entries.map((e) => (
            <EntryCard key={e.id} entry={e} repos={repos} onOpen={onOpen} />
          ))}
        </div>
      )}
    </aside>
    </>
  )
}

const PANEL_WIDTH_KEY = 'lore:panel:width'
const PANEL_FULL_KEY = 'lore:panel:full'
const PANEL_MIN = 320
/** Room always left for the page behind the panel; wider than that is what full screen is for. */
const PANEL_REST = 280

function stored(storage: () => Storage, key: string): string | null {
  try {
    return storage().getItem(key)
  } catch {
    return null
  }
}

function store(storage: () => Storage, key: string, value: string | null) {
  try {
    if (value === null) storage().removeItem(key)
    else storage().setItem(key, value)
  } catch {
    /* storage is optional */
  }
}

/**
 * Width and full-screen state of the module panel. The panel remounts for every
 * module, so both live in browser storage: the width for good, full screen for the tab.
 */
function usePanelSize() {
  const [width, setWidth] = useState<number | null>(() => Number(stored(() => localStorage, PANEL_WIDTH_KEY)) || null)
  const [full, setFull] = useState(() => stored(() => sessionStorage, PANEL_FULL_KEY) === '1')

  const toggleFull = useCallback(
    () =>
      setFull((v) => {
        store(() => sessionStorage, PANEL_FULL_KEY, v ? null : '1')
        return !v
      }),
    [],
  )

  // Esc leaves full screen before anything else reacts to it (the graph clears the selection on Esc).
  useEffect(() => {
    if (!full) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape') return
      e.stopImmediatePropagation()
      toggleFull()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [full, toggleFull])

  const startDrag = useCallback((e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault()
    const handle = e.currentTarget
    const right = handle.parentElement!.getBoundingClientRect().right
    let last: number | null = null
    const move = (ev: PointerEvent) => {
      last = Math.round(Math.max(PANEL_MIN, Math.min(right - ev.clientX, window.innerWidth - PANEL_REST)))
      setWidth(last)
    }
    const stop = () => {
      handle.removeEventListener('pointermove', move)
      document.body.classList.remove('resizing')
      if (last !== null) store(() => localStorage, PANEL_WIDTH_KEY, String(last))
    }
    handle.setPointerCapture(e.pointerId)
    handle.addEventListener('pointermove', move)
    handle.addEventListener('pointerup', stop, { once: true })
    handle.addEventListener('pointercancel', stop, { once: true })
    document.body.classList.add('resizing')
  }, [])

  const reset = useCallback(() => {
    setWidth(null)
    store(() => localStorage, PANEL_WIDTH_KEY, null)
  }, [])

  return { width, full, toggleFull, startDrag, reset }
}
