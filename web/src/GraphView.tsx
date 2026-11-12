import dagre from '@dagrejs/dagre'
import {
  applyNodeChanges,
  Background,
  Controls,
  Handle,
  MarkerType,
  MiniMap,
  Panel,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  useStore,
  type Edge,
  type Node,
  type NodeChange,
  type NodeProps,
} from '@xyflow/react'
import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from 'react'
import Bard from './Bard'
import { api, deadByModule, editorLink, openRisksByModule, repoColor, type ApiLink, type ApiReport, type DeadCount, type DeadReport, type Graph, type GraphEdge, type GraphNode, type Repo, type Risk, type RiskSeverity, type SharedLayout } from './api'
import { entriesWord } from './insights'
import { locationHref, SEVERITY_LABEL } from './Risks'
import TimelineSlider, { type Range } from './TimelineSlider'
import { errorText, useToast } from './Toasts'

const NODE_W = 196
const NODE_H = 60
const GROUP_PAD = 18
const GROUP_HEADER = 26
const REPO_GAP = 120
/** Above this many modules the overview draws a skeleton of the links. */
const SKELETON_FROM = 40
const SKELETON_LINKS = 2
const HOT_DAYS = 7
/** Below this zoom hovering a node does nothing (nodes are too small to aim at). */
const HOVER_MIN_ZOOM = 0.6
const NO_DEAD: DeadCount = { files: 0, exports: 0, endpoints: 0 }
const deadTotal = (d: DeadCount) => d.files + d.exports + d.endpoints
const HOVER_LEAVE_MS = 400
const HOVER_SWITCH_MS = 150

const OUT_COLOR = '#38bdf8' // focus → dependency ("uses")
const IN_COLOR = '#f5a524' // dependent → focus ("used by")
const IDLE_COLOR = '#7d8396'

/** Infrastructure modules almost everything depends on; their edges hide the real structure. */
const BASE_RE =
  /\/(common|config|database|lib|queues|app|api-client|ui|utils|shared|core|logger|redis|enums|types|constants|helpers|cache|metrics|mailer|prisma|app-shell|layout)$/
// Base = matched by name, or imported by a large share of its repo.
const HUB_SHARE = 0.4
const baseCache = new WeakMap<Graph, Set<string>>()
function isBase(graph: Graph, id: string): boolean {
  let base = baseCache.get(graph)
  if (!base) {
    const inDegree = new Map<string, number>()
    for (const e of graph.edges) inDegree.set(e.target, (inDegree.get(e.target) ?? 0) + 1)
    const inRepo = new Map<string | null | undefined, number>()
    for (const n of graph.nodes) inRepo.set(n.repo, (inRepo.get(n.repo) ?? 0) + 1)
    const isHub = (n: GraphNode) => (inDegree.get(n.id) ?? 0) >= Math.max(8, (inRepo.get(n.repo) ?? 0) * HUB_SHARE)
    base = new Set(graph.nodes.filter((n) => BASE_RE.test(n.id) || isHub(n)).map((n) => n.id))
    baseCache.set(graph, base)
  }
  return base.has(id)
}

type Dir = 'LR' | 'TB'
type XY = { x: number; y: number }
/** Module positions by id: one step of the drag history. */
type Layout = Record<string, XY>
const HISTORY_LIMIT = 50
/** Where the positions on the canvas come from: this browser, the context repo, or dagre. */
type LayoutSource = 'own' | 'shared' | 'auto'
const SOURCE_LABEL: Record<LayoutSource, string> = { own: 'своя', shared: 'общая', auto: 'авто' }
type SharedLayouts = SharedLayout['layouts']
/** A shared layout that knows fewer than this share of the visible modules is too old to use. */
const SHARED_MIN_COVER = 0.5
const STRAY_COLUMNS = 6
const STRAY_GAP = 30

type ModuleData = {
  stale: number
  id: string
  title: string
  entries: number
  missing: boolean
  hot: boolean
  base: boolean
  color: string
  group: string
  dir: Dir
  /** Entries in the timeline range; undefined when no range is selected. */
  inRange?: number
  /** Unused files / exports found in the module; undefined while the dead-code view is off. */
  dead?: DeadCount
  /** Open risks of the module and the worst severity among them; undefined when it has none. */
  riskCount?: number
  riskTop?: RiskSeverity
}

type RepoData = { label: string; color: string; count: number }

// ---- persisted per-viewer preferences ----------------------------------------

function load<T>(key: string, fallback: T): T {
  try {
    const raw = localStorage.getItem(key)
    return raw ? (JSON.parse(raw) as T) : fallback
  } catch {
    return fallback
  }
}

function save(key: string, value: unknown) {
  try {
    localStorage.setItem(key, JSON.stringify(value))
  } catch {
    /* storage unavailable: preferences just won't persist */
  }
}

// ---- nodes ---------------------------------------------------------------------

function ModuleNode({ data }: NodeProps) {
  const d = data as ModuleData
  const [target, source] = d.dir === 'LR' ? [Position.Left, Position.Right] : [Position.Top, Position.Bottom]
  return (
    <div className={`gnode ${d.missing ? 'missing' : ''} ${d.base ? 'base' : ''}`} style={{ '--c': d.color } as CSSProperties}>
      <Handle type="target" position={target} />
      <span className="gnode-rel" />
      <div className="gnode-title">
        {d.hot && <span className="hot-dot" title={`Изменялся за последние ${HOT_DAYS} дней`} />}
        {d.title}
      </div>
      <div className="gnode-id">{d.missing ? `${d.id} · нет описания` : d.id}</div>
      {d.stale > 0 && (
        <span className="gnode-stale" title={`Код модуля менялся после обновления описания: ${d.stale} коммит(ов). Обновите doc (lore stale).`}>
          устарел
        </span>
      )}
      {d.dead && deadTotal(d.dead) > 0 && (
        <span className="gnode-dead" title={`Не используется: файлов — ${d.dead.files}, экспортов — ${d.dead.exports}, эндпоинтов — ${d.dead.endpoints}`}>
          ☠ {deadTotal(d.dead)}
        </span>
      )}
      {d.riskCount && (
        <span className={`gnode-risk sev-${d.riskTop}`} title={`Открытых рисков: ${d.riskCount}, худший — ${SEVERITY_LABEL[d.riskTop!]}`}>
          ⚠ {d.riskCount}
        </span>
      )}
      {d.inRange !== undefined
        ? d.inRange > 0 && (
            <span className="gnode-badge" title={`${entriesWord(d.inRange)} за выбранный период (всего ${d.entries})`}>
              {d.inRange}
            </span>
          )
        : d.entries > 0 && (
            <span className="gnode-badge" title={`${entriesWord(d.entries)} в логе`}>
              {d.entries}
            </span>
          )}
      <Handle type="source" position={source} />
    </div>
  )
}

function RepoNode({ data }: NodeProps) {
  const d = data as RepoData
  return (
    <div className="grepo" style={{ '--c': d.color } as CSSProperties}>
      <span className="grepo-handle" title="Перетащите, чтобы сдвинуть всю группу">
        {d.label} <em>{d.count}</em>
      </span>
    </div>
  )
}

const nodeTypes = { module: ModuleNode, repo: RepoNode }
const miniFill = (n: Node) => (n.type === 'repo' ? 'transparent' : (n.data as ModuleData).color)
const miniStroke = (n: Node) => (n.type === 'repo' ? (n.data as RepoData).color : 'transparent')

// ---- layout ----------------------------------------------------------------------

function dagreLayout(nodes: GraphNode[], links: GraphEdge[], dir: Dir): Record<string, XY> {
  const g = new dagre.graphlib.Graph()
  g.setGraph({ rankdir: dir, nodesep: 30, ranksep: 120, marginx: 40, marginy: 40 })
  g.setDefaultEdgeLabel(() => ({}))
  for (const n of nodes) g.setNode(n.id, { width: NODE_W, height: NODE_H })
  for (const e of links) g.setEdge(e.source, e.target)
  dagre.layout(g)
  const out: Record<string, XY> = {}
  for (const n of nodes) {
    const p = g.node(n.id)
    out[n.id] = { x: p.x - NODE_W / 2, y: p.y - NODE_H / 2 }
  }
  return out
}

/**
 * The overview of a big graph: each module keeps only its most specific links, those to the modules
 * few others use. All of them still show for the focused module and with "show base links".
 */
function skeleton(links: GraphEdge[]): GraphEdge[] {
  const inDegree = new Map<string, number>()
  for (const e of links) inDegree.set(e.target, (inDegree.get(e.target) ?? 0) + 1)
  const bySource = new Map<string, GraphEdge[]>()
  for (const e of links) bySource.set(e.source, [...(bySource.get(e.source) ?? []), e])
  const rarest = (a: GraphEdge, b: GraphEdge) => inDegree.get(a.target)! - inDegree.get(b.target)! || a.target.localeCompare(b.target)
  return [...bySource.values()].flatMap((out) => [...out].sort(rarest).slice(0, SKELETON_LINKS))
}

/**
 * One layout per repo, stacked across the flow. Links between repos stay out of it: with a few
 * repos they tie everything into one huge rank and the whole graph shrinks to dots.
 */
function repoLayout(nodes: GraphNode[], links: GraphEdge[], dir: Dir): Record<string, XY> {
  const repos = new Map<string, GraphNode[]>()
  for (const n of nodes) repos.set(n.repo ?? 'shared', [...(repos.get(n.repo ?? 'shared') ?? []), n])
  const out: Record<string, XY> = {}
  let offset = 0
  for (const members of repos.values()) {
    const ids = new Set(members.map((n) => n.id))
    const part = dagreLayout(members, links.filter((e) => ids.has(e.source) && ids.has(e.target)), dir)
    const across = (p: XY) => (dir === 'LR' ? p.y : p.x)
    const spots = Object.values(part)
    const start = Math.min(...spots.map(across))
    let end = start
    for (const [id, p] of Object.entries(part)) {
      const shift = offset - start
      out[id] = dir === 'LR' ? { x: p.x, y: p.y + shift } : { x: p.x + shift, y: p.y }
      end = Math.max(end, across(p) + (dir === 'LR' ? NODE_H : NODE_W))
    }
    offset += end - start + REPO_GAP
  }
  return out
}

/**
 * Positions from the layout kept in the context repo. Modules added after it was saved line up in
 * rows under it, so nothing lands on top of a placed module; `null` when it knows too few of them.
 */
function fromShared(saved: Record<string, [number, number]>, visible: GraphNode[]): Layout | null {
  const known = visible.filter((n) => saved[n.id])
  if (known.length === 0 || known.length < visible.length * SHARED_MIN_COVER) return null
  const out: Layout = {}
  for (const n of known) out[n.id] = { x: saved[n.id][0], y: saved[n.id][1] }
  const left = Math.min(...known.map((n) => out[n.id].x))
  const below = Math.max(...known.map((n) => out[n.id].y)) + NODE_H + REPO_GAP
  visible
    .filter((n) => !saved[n.id])
    .forEach((n, i) => {
      out[n.id] = { x: left + (i % STRAY_COLUMNS) * (NODE_W + STRAY_GAP), y: below + Math.floor(i / STRAY_COLUMNS) * (NODE_H + STRAY_GAP) }
    })
  return out
}

/** The layout of the context repo, read once per project before the graph is first laid out. */
function useSharedLayout(storageKey: string) {
  const [state, setState] = useState<{ key: string; layouts: SharedLayouts } | null>(null)
  useEffect(() => {
    let live = true
    api
      .layout()
      .then((l) => live && setState({ key: storageKey, layouts: l.layouts ?? {} }))
      // Without it the graph still works: own positions or the automatic layout.
      .catch(() => live && setState({ key: storageKey, layouts: {} }))
    return () => {
      live = false
    }
  }, [storageKey])
  const set = useCallback((layouts: SharedLayouts) => setState({ key: storageKey, layouts }), [storageKey])
  return { layouts: state?.key === storageKey ? state.layouts : null, set }
}

function moduleData(n: GraphNode, repos: Repo[], dir: Dir, now: number, base: boolean): ModuleData {
  return {
    id: n.id,
    title: n.title,
    entries: n.entries,
    missing: n.missing,
    hot: !!n.last_change && now - new Date(n.last_change).getTime() < HOT_DAYS * 86400_000,
    stale: n.stale ? (n.stale_commits ?? 1) : 0,
    base,
    color: repoColor(repos, n.repo),
    group: `repo:${n.repo ?? 'shared'}`,
    dir,
  }
}

/** Recomputes every repo frame from the current positions of its modules. */
function withGroups(nodes: Node[], repos: Repo[], grouped: boolean): Node[] {
  const modules = nodes.filter((n) => n.type === 'module')
  if (!grouped) return modules
  const bounds = new Map<string, { x0: number; y0: number; x1: number; y1: number; count: number }>()
  for (const m of modules) {
    const g = (m.data as ModuleData).group
    const b = bounds.get(g) ?? { x0: Infinity, y0: Infinity, x1: -Infinity, y1: -Infinity, count: 0 }
    b.x0 = Math.min(b.x0, m.position.x)
    b.y0 = Math.min(b.y0, m.position.y)
    b.x1 = Math.max(b.x1, m.position.x + NODE_W)
    b.y1 = Math.max(b.y1, m.position.y + NODE_H)
    b.count++
    bounds.set(g, b)
  }
  const groups: Node[] = [...bounds].map(([id, b]) => {
    const width = b.x1 - b.x0 + GROUP_PAD * 2
    const height = b.y1 - b.y0 + GROUP_PAD * 2 + GROUP_HEADER
    const name = id.slice(5)
    return {
      id,
      type: 'repo',
      position: { x: b.x0 - GROUP_PAD, y: b.y0 - GROUP_PAD - GROUP_HEADER },
      width,
      height,
      style: { width, height },
      data: { label: name, color: repoColor(repos, name), count: b.count } satisfies RepoData,
      dragHandle: '.grepo-handle',
      selectable: false,
      zIndex: -1,
    }
  })
  return [...groups, ...modules]
}

// ---- zoom -------------------------------------------------------------------------

const MIN_ZOOM = 0.08
const MAX_ZOOM = 2.5
/** log2 zoom change per pixel of wheel delta; React Flow uses 0.002 off macOS, which makes pinch crawl. */
const PINCH_SPEED = 0.012
/** Cap per event so a mouse wheel notch (deltaY ≈ 100) zooms ~1.4×, not 4×. */
const MAX_STEP = 0.5

/**
 * Touchpad pinch (and Ctrl + wheel) arrive as `wheel` events with ctrlKey. We handle them ourselves,
 * zooming around the cursor, and leave plain two-finger scroll to React Flow's panning.
 */
function usePinchZoom(rf: ReturnType<typeof useReactFlow>) {
  const ref = useRef<HTMLDivElement>(null)
  useEffect(() => {
    const el = ref.current
    if (!el) return
    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey) return
      if ((e.target as HTMLElement).closest('.nowheel')) return
      e.preventDefault()
      e.stopPropagation()
      const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 400 : 1
      const step = Math.max(-MAX_STEP, Math.min(MAX_STEP, -e.deltaY * unit * PINCH_SPEED))
      const { x, y, zoom } = rf.getViewport()
      const next = Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, zoom * Math.pow(2, step)))
      if (next === zoom) return
      const rect = el.getBoundingClientRect()
      const px = e.clientX - rect.left
      const py = e.clientY - rect.top
      rf.setViewport({ x: px - ((px - x) * next) / zoom, y: py - ((py - y) * next) / zoom, zoom: next })
    }
    el.addEventListener('wheel', onWheel, { capture: true, passive: false })
    return () => el.removeEventListener('wheel', onWheel, { capture: true })
  }, [rf])
  return ref
}

// ---- component ---------------------------------------------------------------------

type Props = {
  graph: Graph
  repos: Repo[]
  hidden: Set<string>
  selected: string | null
  onSelect: (id: string | null) => void
  storageKey: string
  /** Unused-code report while that view is on, otherwise null. */
  dead: DeadReport | null
  onShowDead: () => void
  deadLoading: boolean
  onToggleDead: () => void
  /** All risks of the project, while loaded. */
  risks: Risk[] | null
  onShowRisks: () => void
}

export default function GraphView(props: Props) {
  const shared = useSharedLayout(props.storageKey)
  if (props.graph.nodes.length === 0) {
    return (
      <div className="empty">
        <Bard size={110} mood="sleep" />
        <h2>Модулей пока нет</h2>
        <p>Подключите репозиторий и найдите в нём модули:</p>
        <pre>lore repo add back --path ../my-back{'\n'}lore scan</pre>
      </div>
    )
  }
  // Laying out before the shared layout is known would show the automatic one first and then jump.
  if (!shared.layouts) return <div className="flow-wrap" />
  return (
    <ReactFlowProvider>
      <ApiLayer {...props} shared={shared.layouts} onSharedSaved={shared.set} />
    </ReactFlowProvider>
  )
}

/** The graph with the HTTP links found in the code that `depends_on` doesn't hold yet. */
function withApiEdges(graph: Graph, report: ApiReport): Graph {
  const ids = new Set(graph.nodes.map((n) => n.id))
  const have = new Set(graph.edges.map((e) => `${e.source}>${e.target}`))
  const extra: GraphEdge[] = []
  for (const { client_module: source, server_module: target } of report.links) {
    if (!source || !target || !ids.has(source) || !ids.has(target)) continue
    const key = `${source}>${target}`
    if (have.has(key)) continue
    have.add(key)
    extra.push({ source, target })
  }
  return extra.length ? { ...graph, edges: [...graph.edges, ...extra] } : graph
}

/**
 * The HTTP overlay. The scan reads the linked checkouts, so it runs once when switched on and never
 * on hover; edges it adds go through the same cached edge objects as any other. Links already
 * written with `lore api --write` are ordinary `depends_on` edges and are drawn without it.
 */
function ApiLayer(props: Props & SharedProps) {
  const { graph, storageKey } = props
  const key = `${storageKey}:api`
  const [on, setOn] = useState<boolean>(() => load(key, false))
  const [report, setReport] = useState<ApiReport | null>(null)
  const [loading, setLoading] = useState(false)
  useEffect(() => setReport(null), [storageKey])
  useEffect(() => {
    if (!on || report) return
    let live = true
    setLoading(true)
    api
      .apiLinks()
      .then((r) => live && setReport(r))
      .catch(() => live && setOn(false))
      .finally(() => live && setLoading(false))
    return () => {
      live = false
    }
  }, [on, report, storageKey])
  const shown = useMemo(() => (on && report ? withApiEdges(graph, report) : graph), [on, report, graph])
  const toggle = useCallback(() => {
    setOn((v) => {
      save(key, !v)
      return !v
    })
  }, [key])
  return <Flow {...props} graph={shown} apiLinks={on ? (report?.links ?? null) : null} apiLoading={on && loading} onToggleApi={toggle} apiOn={on} />
}

/** The layout stored in the context repo, by direction, and what to do once this browser saved one. */
type SharedProps = { shared: SharedLayouts; onSharedSaved: (layouts: SharedLayouts) => void }
type FlowProps = Props & SharedProps & { apiLinks: ApiLink[] | null; apiLoading: boolean; apiOn: boolean; onToggleApi: () => void }

function Flow({ graph, repos, hidden, selected, onSelect, storageKey, dead, deadLoading, onToggleDead, onShowDead, risks, onShowRisks, apiLinks, apiLoading, apiOn, onToggleApi, shared, onSharedSaved }: FlowProps) {
  const rf = useReactFlow()
  const toast = useToast()
  const wrapRef = usePinchZoom(rf)
  const [dir, setDir] = useState<Dir>(() => load(`${storageKey}:dir`, 'LR'))
  const [hideBase, setHideBase] = useState<boolean>(() => load(`${storageKey}:hideBase`, true))
  const [neighbourhood, setNeighbourhood] = useState(false)
  const [legendOpen, setLegendOpen] = useState<boolean>(() => load(`${storageKey}:legend`, false))
  const toggleLegend = () => {
    setLegendOpen(!legendOpen)
    save(`${storageKey}:legend`, !legendOpen)
  }
  const [nodes, setNodes] = useState<Node[]>([])
  const [hover, setHover] = useState<string | null>(null)
  // Entering the first node applies at once; leaving waits long enough to carry the pointer over to
  // the relations card, and switching to another node needs a short rest on it, so brushing past
  // nodes on the way to the card doesn't replace it.
  const leaveTimer = useRef<number | undefined>(undefined)
  const enterTimer = useRef<number | undefined>(undefined)
  const hoverRef = useRef<string | null>(null)
  hoverRef.current = hover
  // Zoomed far out the nodes are tiny and the pointer brushes over many of them: hover does
  // nothing there (clicks still select), otherwise the whole graph keeps flickering.
  const zoomedOut = useStore((s) => s.transform[2] < HOVER_MIN_ZOOM)
  const holdHover = useCallback(() => {
    window.clearTimeout(leaveTimer.current)
    window.clearTimeout(enterTimer.current)
  }, [])
  const hoverTo = useCallback(
    (id: string | null) => {
      holdHover()
      if (id && !zoomedOut) {
        if (hoverRef.current === null) setHover(id)
        else enterTimer.current = window.setTimeout(() => setHover(id), HOVER_SWITCH_MS)
      } else leaveTimer.current = window.setTimeout(() => setHover(null), HOVER_LEAVE_MS)
    },
    [zoomedOut, holdHover],
  )
  useEffect(() => {
    if (zoomedOut) setHover(null)
  }, [zoomedOut])
  useEffect(() => holdHover, [holdHover])
  const [range, setRange] = useState<Range | null>(null)
  const weeks = useMemo(() => graph.weeks ?? [], [graph.weeks])

  // Entries per module inside the selected week range.
  const rangeCounts = useMemo(() => {
    if (!range) return null
    const inside = new Set(weeks.slice(range[0], range[1] + 1).map((w) => w.week))
    const out = new Map<string, number>()
    for (const n of graph.nodes) {
      let c = 0
      for (const [w, k] of Object.entries(n.weekly ?? {})) if (inside.has(w)) c += k
      out.set(n.id, c)
    }
    return out
  }, [range, weeks, graph.nodes])

  const focusMode = neighbourhood && !!selected && graph.nodes.some((n) => n.id === selected)
  const posKey = `${storageKey}:pos:${dir}`

  // What is on the canvas: all visible repos, or only the selected module and its neighbours.
  const { visible, layoutLinks } = useMemo(() => {
    if (focusMode) {
      const ids = new Set([selected!])
      for (const e of graph.edges) {
        if (e.source === selected) ids.add(e.target)
        if (e.target === selected) ids.add(e.source)
      }
      const links = graph.edges.filter((e) => (e.source === selected || e.target === selected) && ids.has(e.source) && ids.has(e.target))
      return { visible: graph.nodes.filter((n) => ids.has(n.id)), layoutLinks: links }
    }
    const nodes = graph.nodes.filter((n) => !hidden.has(n.repo ?? 'shared'))
    const ids = new Set(nodes.map((n) => n.id))
    const repoOf = new Map(nodes.map((n) => [n.id, n.repo]))
    const links = graph.edges.filter(
      (e) =>
        ids.has(e.source) &&
        ids.has(e.target) &&
        !(hideBase && isBase(graph, e.target)) &&
        (apiOn || repoOf.get(e.source) === repoOf.get(e.target)),
    )
    if (!hideBase || nodes.length < SKELETON_FROM) return { visible: nodes, layoutLinks: links }
    const cross = links.filter((e) => repoOf.get(e.source) !== repoOf.get(e.target))
    return { visible: nodes, layoutLinks: [...skeleton(links.filter((e) => repoOf.get(e.source) === repoOf.get(e.target))), ...cross] }
  }, [graph, hidden, hideBase, focusMode, selected, apiOn])

  const visibleIds = useMemo(() => new Set(visible.map((n) => n.id)), [visible])
  const structure = useMemo(
    () => `${focusMode ? 'nb:' + selected : 'all'}#` + visible.map((n) => n.id).join('|') + '#' + layoutLinks.map((e) => `${e.source}>${e.target}`).join('|'),
    [visible, layoutLinks, focusMode, selected],
  )

  const fit = useCallback(() => rf.fitView({ padding: 0.15, duration: 500 }), [rf])

  // Read through a ref: saving the layout to the repo must not rebuild the canvas it was saved from.
  const sharedRef = useRef(shared)
  sharedRef.current = shared
  const hasShared = Object.keys(shared[dir] ?? {}).length > 0
  const [source, setSource] = useState<LayoutSource>('auto')

  /**
   * `own`: this browser's positions, else the shared layout, else automatic. `shared` skips the
   * browser's own, `auto` skips both.
   */
  const rebuild = useCallback(
    (from: LayoutSource) => {
      const auto = focusMode ? dagreLayout(visible, layoutLinks, dir) : repoLayout(visible, layoutLinks, dir)
      const askedAuto = from === 'auto'
      let saved: Layout = {}
      if (!focusMode) {
        // Positions are saved for all modules at once, so a module without one means the set changed.
        const stored: Layout = from === 'own' ? load(posKey, {}) : {}
        const repo = from === 'auto' ? undefined : sharedRef.current[dir]
        const placed = repo ? fromShared(repo, visible) : null
        if (visible.length > 0 && visible.every((n) => stored[n.id])) saved = stored
        else if (placed) saved = placed
        else from = 'auto'
        if (saved !== stored && from !== 'auto') from = 'shared'
        setSource(from)
        // With a shared layout around, "automatic" has to be kept as this browser's own choice,
        // or the next visit would bring the shared one back.
        if (askedAuto && Object.keys(sharedRef.current[dir] ?? {}).length > 0) save(posKey, Object.fromEntries(visible.map((n) => [n.id, auto[n.id]])))
      }
      const now = Date.now()
      const modules: Node[] = visible.map((n) => ({
        id: n.id,
        type: 'module',
        position: saved[n.id] ?? auto[n.id],
        width: NODE_W,
        height: NODE_H,
        data: moduleData(n, repos, dir, now, isBase(graph, n.id)),
      }))
      setNodes(withGroups(modules, repos, !focusMode))
      requestAnimationFrame(() => requestAnimationFrame(fit))
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [structure, dir, posKey, repos, fit],
  )

  // ---- undo / redo of dragged positions (Ctrl+Z, Ctrl+Shift+Z) ----
  const nodesRef = useRef<Node[]>([])
  nodesRef.current = nodes
  const history = useRef<{ undo: Layout[]; redo: Layout[] }>({ undo: [], redo: [] })
  const [steps, setSteps] = useState({ undo: 0, redo: 0 })
  const syncSteps = () => setSteps({ undo: history.current.undo.length, redo: history.current.redo.length })
  const snapshot = (): Layout => Object.fromEntries(nodesRef.current.filter((n) => n.type === 'module').map((n) => [n.id, n.position]))
  const remember = useCallback((before: Layout) => {
    const h = history.current
    h.undo = [...h.undo.slice(-(HISTORY_LIMIT - 1)), before]
    h.redo = []
    syncSteps()
  }, [])

  // A different set of modules or direction is a different layout: its history starts empty.
  useEffect(() => {
    history.current = { undo: [], redo: [] }
    syncSteps()
    rebuild('own')
  }, [rebuild])

  // Data-only refresh (entry counts, titles): patch in place, keep positions.
  useEffect(() => {
    const now = Date.now()
    const byId = new Map(graph.nodes.map((n) => [n.id, n]))
    setNodes((nds) => nds.map((n) => (byId.has(n.id) ? { ...n, data: moduleData(byId.get(n.id)!, repos, dir, now, isBase(graph, n.id)) } : n)))
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [graph])

  const onNodesChange = useCallback(
    (changes: NodeChange[]) =>
      setNodes((prev) => {
        let next = applyNodeChanges(changes, prev)
        // Dragging a repo frame drags all of its modules with it.
        for (const ch of changes) {
          if (ch.type !== 'position' || !ch.position || !ch.id.startsWith('repo:')) continue
          const old = prev.find((n) => n.id === ch.id)
          if (!old) continue
          const dx = ch.position.x - old.position.x
          const dy = ch.position.y - old.position.y
          next = next.map((n) =>
            n.type === 'module' && (n.data as ModuleData).group === ch.id
              ? { ...n, position: { x: n.position.x + dx, y: n.position.y + dy } }
              : n,
          )
        }
        return withGroups(next, repos, !focusMode)
      }),
    [repos, focusMode],
  )

  const persist = useCallback(() => {
    if (focusMode) return
    setNodes((nds) => {
      const pos: Record<string, XY> = load(posKey, {})
      for (const n of nds) if (n.type === 'module') pos[n.id] = n.position
      save(posKey, pos)
      return nds
    })
  }, [posKey, focusMode])

  const dragFrom = useRef<{ layout: Layout; at: XY } | null>(null)
  const onNodeDragStart = useCallback((_: unknown, n: Node) => {
    dragFrom.current = { layout: snapshot(), at: n.position }
  }, [])
  const onNodeDragStop = useCallback(
    (_: unknown, n: Node) => {
      const from = dragFrom.current
      dragFrom.current = null
      // A click without movement is not a step worth undoing.
      const moved = from && (from.at.x !== n.position.x || from.at.y !== n.position.y)
      if (moved) remember(from.layout)
      persist()
      if (moved && !focusMode) setSource('own')
    },
    [persist, remember, focusMode],
  )

  const travel = useCallback(
    (back: boolean) => {
      const h = history.current
      const [from, to] = back ? [h.undo, h.redo] : [h.redo, h.undo]
      const target = from.pop()
      if (!target) return
      to.push(snapshot())
      syncSteps()
      setNodes((nds) => withGroups(nds.map((n) => (n.type === 'module' && target[n.id] ? { ...n, position: target[n.id] } : n)), repos, !focusMode))
      if (!focusMode) {
        save(posKey, target)
        setSource('own')
      }
    },
    [repos, focusMode, posKey],
  )

  // Fly to the selected module (sidebar, search, click). Not in neighbourhood mode — it refits instead.
  const lastSelected = useRef<string | null>(null)
  useEffect(() => {
    if (!selected) {
      lastSelected.current = null
      setNeighbourhood(false)
      return
    }
    if (focusMode || selected === lastSelected.current) return
    const n = nodes.find((x) => x.id === selected)
    if (!n) return
    lastSelected.current = selected
    rf.setCenter(n.position.x + NODE_W / 2, n.position.y + NODE_H / 2, { zoom: Math.max(rf.getZoom(), 0.95), duration: 650 })
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selected, nodes.length, focusMode])

  // Keyboard: Esc clears the selection, F fits, N toggles the neighbourhood view.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const t = e.target as HTMLElement
      if (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable) return
      const k = e.key.toLowerCase()
      // By physical key, so it works in any keyboard layout.
      if (e.ctrlKey || e.metaKey) {
        const redo = e.code === 'KeyY' || (e.code === 'KeyZ' && e.shiftKey)
        if (!redo && e.code !== 'KeyZ') return
        e.preventDefault()
        travel(!redo)
        return
      }
      if (k === 'escape') onSelect(null)
      if (k === 'f' || k === 'а') fit()
      if ((k === 'n' || k === 'т') && selected) setNeighbourhood((v) => !v)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [onSelect, fit, selected, travel])

  // ---- relations of the focused module (hover wins over selection) ----
  const focus = hover ?? selected
  const rel = useMemo(() => {
    const uses = new Set<string>()
    const usedBy = new Set<string>()
    if (focus)
      for (const e of graph.edges) {
        if (e.source === focus) uses.add(e.target)
        if (e.target === focus) usedBy.add(e.source)
      }
    return { uses, usedBy }
  }, [focus, graph.edges])

  const deadCounts = useMemo(() => (dead ? deadByModule(dead) : null), [dead])
  const moduleRisks = useMemo(() => openRisksByModule(risks ?? []), [risks])

  // Dimming the rest of the graph is one class on the wrapper (.has-focus), so hovering touches only
  // the focused module and its neighbours instead of re-rendering every node and edge.
  const shownNodes = useMemo(
    () =>
      nodes.map((n) => {
        if (n.type !== 'module') return n
        const cls = !focus
          ? ''
          : n.id === focus
            ? 'is-focus'
            : rel.uses.has(n.id) && rel.usedBy.has(n.id)
              ? 'is-both'
              : rel.uses.has(n.id)
                ? 'is-dep'
                : rel.usedBy.has(n.id)
                  ? 'is-user'
                  : ''
        const inRange = rangeCounts?.get(n.id)
        const time = rangeCounts ? (inRange ? 't-in' : 't-out') : ''
        const deadCount = deadCounts ? (deadCounts.get(n.id) ?? NO_DEAD) : undefined
        const deadCls = deadCount ? (deadTotal(deadCount) > 0 ? 'd-yes' : 'd-no') : ''
        const full = [cls, time, deadCls, n.id === selected && 'is-selected'].filter(Boolean).join(' ')
        const data = n.data as ModuleData
        // Compared by value: a refetch of the risks must not touch nodes whose badge stays the same.
        const open = moduleRisks.get(n.id)
        const riskCount = open?.length
        const riskTop = open?.[0].severity
        if (full === (n.className ?? '') && data.inRange === inRange && data.dead === deadCount && data.riskCount === riskCount && data.riskTop === riskTop) return n
        return { ...n, className: full, data: { ...data, inRange, dead: deadCount, riskCount, riskTop } }
      }),
    [nodes, selected, focus, rel, rangeCounts, deadCounts, moduleRisks],
  )

  // Edge objects are cached by id and state: React Flow re-renders only edges whose object changed,
  // so a hover redraws just the focused module's links.
  const edgeCache = useRef(new Map<string, Edge>())
  const repoOf = useMemo(() => new Map(graph.nodes.map((n) => [n.id, n.repo])), [graph.nodes])
  const edges: Edge[] = useMemo(() => {
    // Base-module edges are hidden from the layout, but always drawn for the focused module.
    const drawn = new Map(layoutLinks.map((e) => [`${e.source}->${e.target}`, e]))
    if (focus)
      for (const e of graph.edges)
        if ((e.source === focus || e.target === focus) && visibleIds.has(e.source) && visibleIds.has(e.target))
          drawn.set(`${e.source}->${e.target}`, e)
    const cache = edgeCache.current
    const next = new Map<string, Edge>()
    const out: Edge[] = []
    for (const [id, e] of drawn) {
      const state = e.source === focus ? 'out' : e.target === focus ? 'in' : repoOf.get(e.source) !== repoOf.get(e.target) ? 'cross' : 'idle'
      const key = `${id}#${state}`
      let edge = cache.get(key)
      if (!edge) {
        const active = state === 'out' || state === 'in'
        const color = state === 'out' ? OUT_COLOR : state === 'in' ? IN_COLOR : IDLE_COLOR
        edge = {
          id,
          source: e.source,
          target: e.target,
          className: active ? 'is-active' : state === 'cross' ? 'is-cross' : '',
          // Never lift edges above nodes and give them no hit area: an edge crossing the hovered node
          // would otherwise steal the pointer, fire mouseleave and make the highlight flicker on/off.
          interactionWidth: 0,
          focusable: false,
          markerEnd: { type: MarkerType.ArrowClosed, color, width: 14, height: 14 },
          style: { stroke: color, strokeWidth: active ? 2.4 : 1.2, strokeDasharray: state === 'cross' ? '6 4' : undefined },
        }
      }
      next.set(key, edge)
      out.push(edge)
    }
    // Keep the idle variants around so un-hovering reuses them instead of rebuilding.
    for (const [k, v] of cache) if (!next.has(k) && next.size < drawn.size * 2) next.set(k, v)
    edgeCache.current = next
    return out
  }, [layoutLinks, graph.edges, repoOf, focus, visibleIds])

  const hiddenBaseCount = useMemo(
    () => (hideBase && !focusMode ? graph.edges.filter((e) => visibleIds.has(e.source) && visibleIds.has(e.target)).length - layoutLinks.length : 0),
    [hideBase, focusMode, graph.edges, visibleIds, layoutLinks],
  )

  const toggleDir = () => {
    const next: Dir = dir === 'LR' ? 'TB' : 'LR'
    setDir(next)
    save(`${storageKey}:dir`, next)
  }
  const toggleBase = () => {
    setHideBase(!hideBase)
    save(`${storageKey}:hideBase`, !hideBase)
  }
  /** Drops this browser's positions and goes back to the shared layout or to the automatic one. */
  const resetLayout = (to: 'shared' | 'auto') => {
    remember(snapshot())
    save(posKey, {})
    rebuild(to)
  }

  const [savingShared, setSavingShared] = useState(false)
  const saveShared = async () => {
    const positions: Layout = snapshot()
    // Modules of a repo hidden right now keep the place they had in the shared layout.
    const known = new Set(graph.nodes.map((n) => n.id))
    for (const [id, [x, y]] of Object.entries(sharedRef.current[dir] ?? {})) if (!positions[id] && known.has(id)) positions[id] = { x, y }
    setSavingShared(true)
    try {
      onSharedSaved((await api.saveLayout(dir, positions)).layouts)
      toast('Раскладка записана в graph-layout.json контекст-репозитория. Отправьте её в git через lore sync.')
    } catch (e) {
      toast(errorText(e), 'error')
    } finally {
      setSavingShared(false)
    }
  }

  const focusNode = focus ? graph.nodes.find((n) => n.id === focus) : undefined

  const onNodeClick = useCallback((_: unknown, n: Node) => n.type === 'module' && onSelect(n.id), [onSelect])
  const onNodeDoubleClick = useCallback(
    (_: unknown, n: Node) => {
      if (n.type !== 'module') return
      onSelect(n.id)
      setNeighbourhood(true)
    },
    [onSelect],
  )
  const onNodeMouseEnter = useCallback((_: unknown, n: Node) => n.type === 'module' && hoverTo(n.id), [hoverTo])
  const onNodeMouseLeave = useCallback(() => hoverTo(null), [hoverTo])
  const onPaneClick = useCallback(() => onSelect(null), [onSelect])

  return (
    <div ref={wrapRef} className={`flow-wrap ${focus ? 'has-focus' : ''}`}>
    <ReactFlow
      nodes={shownNodes}
      edges={edges}
      nodeTypes={nodeTypes}
      onNodesChange={onNodesChange}
      onNodeDragStart={onNodeDragStart}
      onNodeDragStop={onNodeDragStop}
      onNodeClick={onNodeClick}
      onNodeDoubleClick={onNodeDoubleClick}
      onNodeMouseEnter={onNodeMouseEnter}
      onNodeMouseLeave={onNodeMouseLeave}
      onPaneClick={onPaneClick}
      onlyRenderVisibleElements
      // Touchpad: two-finger swipe pans, pinch zooms. Mouse: Ctrl + wheel zooms.
      panOnScroll
      panOnScrollSpeed={0.8}
      zoomOnScroll={false}
      zoomOnPinch
      zoomOnDoubleClick={false}
      panOnDrag
      selectionOnDrag={false}
      nodesConnectable={false}
      minZoom={MIN_ZOOM}
      maxZoom={MAX_ZOOM}
      fitView
      fitViewOptions={{ padding: 0.15 }}
      proOptions={{ hideAttribution: true }}
    >
      <Background gap={24} size={1} />
      <Controls showInteractive={false} onFitView={fit} />
      <MiniMap
        pannable
        zoomable
        nodeColor={miniFill}
        nodeStrokeColor={miniStroke}
        maskColor="var(--minimap-mask)"
      />

      <Panel position="top-right" className="graph-toolbar">
        {selected && (
          <button className={focusMode ? 'on' : ''} onClick={() => setNeighbourhood(!focusMode)} title="Показать только выбранный модуль и его связи (N, или двойной клик по узлу)">
            ◎ {focusMode ? 'Весь проект' : 'Только связи модуля'}
          </button>
        )}
        {!focusMode && (
          <button className={hideBase ? '' : 'on'} onClick={toggleBase} title="Связи к common / config / database / lib / queues / api-client — от них зависят почти все">
            {hideBase ? `⋯ Показать базовые связи (${hiddenBaseCount})` : '⋯ Скрыть базовые связи'}
          </button>
        )}
        <button
          className={dead ? 'on' : ''}
          onClick={onToggleDead}
          title="Подсветить модули с неиспользуемыми файлами и экспортами (по графу импортов)"
        >
          {deadLoading ? '☠ Ищу…' : dead ? '☠ Скрыть мёртвый код' : '☠ Мёртвый код'}
        </button>
        <button
          className={apiOn ? 'on' : ''}
          onClick={onToggleApi}
          title="Показать HTTP-вызовы между репами, найденные в коде. Чтобы связи были видны без чекаутов, запишите их: lore api --write"
        >
          {apiLoading ? '⇄ Ищу…' : apiOn ? '⇄ Скрыть HTTP-связи' : '⇄ HTTP-связи'}
        </button>
        <button onClick={toggleDir} title="Направление раскладки">
          {dir === 'LR' ? '→ Слева направо' : '↓ Сверху вниз'}
        </button>
        {!focusMode && hasShared && (
          <button
            className={source === 'shared' ? 'on' : ''}
            onClick={() => resetLayout('shared')}
            title="Сбросить свои перетаскивания и вернуться к раскладке из контекст-репозитория (graph-layout.json)"
          >
            ↺ Общая раскладка
          </button>
        )}
        {!focusMode && (
          <button className={hasShared && source === 'auto' ? 'on' : ''} onClick={() => resetLayout('auto')} title="Сбросить перетащенные позиции и разложить автоматически">
            ↺ Авто-раскладка
          </button>
        )}
        {!focusMode && (
          <button
            onClick={saveShared}
            disabled={savingShared}
            title={`Записать текущие позиции модулей (направление ${dir === 'LR' ? 'слева направо' : 'сверху вниз'}) в graph-layout.json контекст-репозитория. Их увидит каждый, у кого в браузере нет своих позиций. Сейчас показана раскладка: ${SOURCE_LABEL[source]}.`}
          >
            {savingShared ? '⇪ Сохраняю…' : '⇪ Сохранить раскладку в репозиторий'}
          </button>
        )}
        <button onClick={() => travel(true)} disabled={!steps.undo} title="Отменить перемещение (Ctrl+Z)" aria-label="Отменить перемещение">
          ↶
        </button>
        <button onClick={() => travel(false)} disabled={!steps.redo} title="Вернуть перемещение (Ctrl+Shift+Z)" aria-label="Вернуть перемещение">
          ↷
        </button>
        <button onClick={fit} title="Показать всё (F)">
          ⤢
        </button>
      </Panel>

      {focusNode && <RelationsCard node={focusNode} uses={rel.uses} usedBy={rel.usedBy} graph={graph} repos={repos} onSelect={onSelect} dead={dead} onShowDead={onShowDead} apiLinks={apiLinks} risks={moduleRisks.get(focusNode.id)} onShowRisks={onShowRisks} onPointerHold={holdHover} onPointerRelease={() => hoverTo(null)} />}

      <Panel position="bottom-left" className={`graph-legend ${legendOpen ? 'open' : ''}`}>
        {legendOpen && (
          <div className="legend-body">
            <div>
              <i className="lg-line" style={{ background: OUT_COLOR }} /> использует
            </div>
            <div>
              <i className="lg-line" style={{ background: IN_COLOR }} /> используется в
            </div>
            <div>
              <i className="lg-line dashed" /> связь между репами, в том числе по HTTP
            </div>
            <div className="muted">A → B: модуль A зависит от B</div>
            <div className="muted">Два пальца — двигать · щипок / Ctrl+колесо — зум</div>
            <div className="muted">Двойной клик / N — только связи · F — всё · Esc — снять выбор</div>
            <div className="muted">При сильном отдалении наведение не подсвечивает — кликните по модулю или приблизьте</div>
            <div className="muted">Раскладка: {SOURCE_LABEL[source]} — свои перетаскивания живут в браузере, общая лежит в репозитории</div>
          </div>
        )}
        <button className="legend-toggle" onClick={toggleLegend}>
          {legendOpen ? '✕ Скрыть легенду' : '? Легенда'}
        </button>
      </Panel>
    </ReactFlow>
    <TimelineSlider weeks={weeks} range={range} onChange={setRange} className={legendOpen ? 'shifted' : ''} />
    </div>
  )
}

function RelationsCard(props: {
  node: GraphNode
  uses: Set<string>
  usedBy: Set<string>
  graph: Graph
  repos: Repo[]
  onSelect: (id: string) => void
  dead: DeadReport | null
  onShowDead: () => void
  apiLinks: ApiLink[] | null
  risks: Risk[] | undefined
  onShowRisks: () => void
  onPointerHold: () => void
  onPointerRelease: () => void
}) {
  const { node, uses, usedBy, graph, repos, onSelect, dead, onShowDead, apiLinks, risks, onShowRisks, onPointerHold, onPointerRelease } = props
  const title = (id: string) => graph.nodes.find((n) => n.id === id)?.title ?? id
  const list = (ids: Set<string>, color: string, empty: string) => {
    const sorted = [...ids].sort((a, b) => Number(isBase(graph, a)) - Number(isBase(graph, b)) || a.localeCompare(b))
    if (sorted.length === 0) return <div className="muted small">{empty}</div>
    return (
      <div className="rel-list">
        {sorted.map((id) => (
          <button key={id} className="rel-item" style={{ '--c': repoColor(repos, id.split('/')[0]), '--r': color } as CSSProperties} onClick={() => onSelect(id)}>
            <span className="dot" />
            <span className="rel-title">{title(id)}</span>
            <span className="rel-id">{id}</span>
          </button>
        ))}
      </div>
    )
  }
  return (
    // `nowheel`: two-finger scroll inside the card scrolls the lists instead of panning the graph.
    <Panel position="top-left" className="rel-card nowheel"
      style={{ '--c': repoColor(repos, node.repo) } as CSSProperties}
      // The pointer resting on the card keeps the hovered module's card open.
      onMouseEnter={onPointerHold}
      onMouseLeave={onPointerRelease}
    >
      <div className="rel-head">
        <div className="rel-name">{node.title}</div>
        <div className="rel-id">{node.id}</div>
        {node.summary && <div className="rel-summary">{node.summary}</div>}
      </div>
      <div className="rel-section" style={{ '--r': OUT_COLOR } as CSSProperties}>
        <div className="rel-label">→ Использует · {uses.size}</div>
        {list(uses, OUT_COLOR, 'Ни от чего не зависит')}
      </div>
      <div className="rel-section" style={{ '--r': IN_COLOR } as CSSProperties}>
        <div className="rel-label">← Используется в · {usedBy.size}</div>
        {list(usedBy, IN_COLOR, 'Никто не использует')}
      </div>
      {risks && <RiskSection risks={risks} onShowAll={onShowRisks} />}
      {apiLinks && <ApiSection id={node.id} links={apiLinks} />}
      {dead && <DeadSection id={node.id} dead={dead} onShowAll={onShowDead} />}
    </Panel>
  )
}

const RISK_PREVIEW = 6

/** The focused module's open risks, in the relations card; each opens where it is in the code. */
function RiskSection({ risks, onShowAll }: { risks: Risk[]; onShowAll: () => void }) {
  return (
    <div className="rel-section rel-dead rel-risks">
      <div className="rel-label">⚠ Открытые риски · {risks.length}</div>
      <div className="rel-list">
        {risks.slice(0, RISK_PREVIEW).map((r) => {
          const loc = r.locations[0]
          const href = loc && locationHref(loc)
          const hint = `${SEVERITY_LABEL[r.severity]}${loc ? ` · ${loc.path.split('/').pop()}${loc.line ? `:${loc.line}` : ''}` : ''}`
          const inner = (
            <>
              <span className="rel-title">{r.title}</span>
              <span className="rel-id">{hint}</span>
            </>
          )
          return href ? (
            <a key={r.id} className="rel-item" href={href} title="Открыть в VS Code">
              {inner}
            </a>
          ) : (
            <button key={r.id} className="rel-item" onClick={onShowAll} title="Открыть вкладку «Риски»">
              {inner}
            </button>
          )
        })}
        {risks.length > RISK_PREVIEW && (
          <button className="rel-more" onClick={onShowAll}>
            ещё {risks.length - RISK_PREVIEW} → вкладка «Риски»
          </button>
        )}
      </div>
    </div>
  )
}

const API_PREVIEW = 12

/** The focused module's HTTP calls, both ways, in the relations card. */
function ApiSection({ id, links }: { id: string; links: ApiLink[] }) {
  const items = useMemo(() => {
    const seen = new Map<string, { key: string; label: string; hint: string; href: string }>()
    for (const l of links) {
      const out = l.client_module === id
      if (!out && l.server_module !== id) continue
      const key = `${out ? '→' : '←'} ${l.method} ${l.path}`
      if (!seen.has(key)) seen.set(key, { key, label: key, hint: (out ? l.server_module : l.client_module) ?? (out ? l.server_repo : l.client_repo), href: editorLink(l.abs, l.line) })
    }
    return [...seen.values()]
  }, [id, links])
  if (items.length === 0) return null
  return (
    <div className="rel-section">
      <div className="rel-label">⇄ HTTP · {items.length}</div>
      <div className="rel-list">
        {items.slice(0, API_PREVIEW).map((it) => (
          <a key={it.key} className="rel-item" href={it.href} title="Открыть вызов в VS Code">
            <span className="rel-title">{it.label}</span>
            <span className="rel-id">{it.hint}</span>
          </a>
        ))}
        {items.length > API_PREVIEW && <div className="muted small">ещё {items.length - API_PREVIEW} — lore api -m {id}</div>}
      </div>
    </div>
  )
}

const DEAD_PREVIEW = 8

/** The focused module's unused files and exports, in the relations card. */
function DeadSection({ id, dead, onShowAll }: { id: string; dead: DeadReport; onShowAll: () => void }) {
  const inside = (m: string | null) => m === id
  const items = [
    ...dead.files.filter((f) => inside(f.module)).map((f) => ({ key: f.abs, label: f.path.split('/').pop()!, hint: 'файл', href: editorLink(f.abs) })),
    ...dead.exports
      .filter((e) => inside(e.module))
      .map((e) => ({ key: `${e.abs}:${e.line}:${e.name}`, label: e.name, hint: `${e.path.split('/').pop()}:${e.line}`, href: editorLink(e.abs, e.line) })),
    ...dead.endpoints
      .filter((e) => inside(e.module) && !e.external)
      .map((e) => ({ key: `${e.abs}:${e.line}:${e.method}:${e.path}`, label: `${e.method} ${e.path}`, hint: `${e.file.split('/').pop()}:${e.line}`, href: editorLink(e.abs, e.line) })),
  ]
  return (
    <div className="rel-section rel-dead">
      <div className="rel-label">☠ Не используется · {items.length}</div>
      {items.length === 0 ? (
        <div className="muted small">Весь код модуля используется</div>
      ) : (
        <div className="rel-list">
          {items.slice(0, DEAD_PREVIEW).map((it) => (
            <a key={it.key} className="rel-item" href={it.href} title="Открыть в VS Code">
              <span className="rel-title">{it.label}</span>
              <span className="rel-id">{it.hint}</span>
            </a>
          ))}
          {items.length > DEAD_PREVIEW && (
            <button className="rel-more" onClick={onShowAll}>
              ещё {items.length - DEAD_PREVIEW} → вкладка «Мёртвый код»
            </button>
          )}
        </div>
      )}
    </div>
  )
}
