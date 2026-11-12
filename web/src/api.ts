export type Repo = {
  name: string
  url?: string
  stack?: string[]
  description?: string
  local_path?: string | null
}

export type Project = { name: string; description?: string; root: string; repos: Repo[] }

export type GraphNode = {
  id: string
  title: string
  repo: string | null
  summary: string
  tags: string[]
  entries: number
  last_change: string | null
  missing: boolean
  /** Entries per week, keyed by the week's Monday (UTC, YYYY-MM-DD). */
  weekly?: Record<string, number>
  /** Code under the module paths changed after its doc was last updated. */
  stale?: boolean
  stale_commits?: number
}

export type GraphEdge = { source: string; target: string }
export type WeekCount = { week: string; entries: number }
export type Graph = { nodes: GraphNode[]; edges: GraphEdge[]; weeks?: WeekCount[] }

export type Count = { name: string; count: number }
export type ModuleStat = { id: string; title: string; repo: string | null; fixes: number; incidents: number; total: number; last_change: string | null }
export type Degree = { id: string; title: string; repo: string | null; uses: number; used_by: number }
export type Stats = {
  entries: number
  modules: number
  first: string | null
  last: string | null
  kinds: Count[]
  weeks: { week: string; total: number; kinds: Record<string, number> }[]
  painful: ModuleStat[]
  authors: Count[]
  agents: Count[]
  without_modules: number
  connected: Degree[]
}

export type DeadFile = { repo: string; path: string; abs: string; module: string | null; lines: number }
export type DeadExport = { repo: string; path: string; abs: string; module: string | null; name: string; kind: string; line: number }
export type DeadRepo = { name: string; files: number; entries: number; skipped: string | null }
export type DeadDep = { repo: string; path: string; abs: string; module: string | null; name: string; version: string; dev: boolean; only_dead: boolean }
/** A route no linked client calls; `external` says why outsiders may call it (webhook, public, …). */
export type DeadEndpoint = { repo: string; module: string | null; method: string; path: string; handler: string; file: string; abs: string; line: number; external: string | null }
export type DeadReport = { repos: DeadRepo[]; files: DeadFile[]; exports: DeadExport[]; endpoints: DeadEndpoint[]; deps: DeadDep[]; notes: string[] }
export type UsageGroup = {
  sessions: number
  median_tokens: number
  mean_tokens: number
  median_weighted_input: number
  mean_weighted_input: number
  median_output: number
  mean_tool_calls: number
  mean_grep: number
  mean_glob: number
  mean_read: number
}
export type UsageCohort = {
  with_lore: UsageGroup
  without_lore: UsageGroup
  comparison: { median_tokens_pct: number; median_weighted_input_pct: number; mean_search_calls_pct: number } | null
  refused: string | null
}
export type Usage = {
  sessions: UsageCohort
  threads: UsageCohort
  overhead: { lore_calls: number; result_tokens_est: number; tokens_per_session_est: number; share_of_new_input_pct: number | null }
  caveats: string[]
  discipline: Discipline
}
export type DisciplineWeek = { week: string; sessions: number; with_lore: number; edited: number; briefed_first: number }
/** `briefed_first` is out of `edited`: sessions that never edited a file can't brief "before the first edit". */
export type Discipline = { sessions: number; with_lore: number; edited: number; briefed_first: number; weeks: DisciplineWeek[]; caveats: string[] }
export type CommitCoverage = {
  since: string | null
  total: number
  logged: number
  repos: { name: string; total: number; logged: number; skipped: string | null }[]
  weeks: { week: string; total: number; logged: number }[]
}
export type DeadCount = { files: number; exports: number; endpoints: number }

/** Dead-code counts per module id; endpoints that may serve outside callers don't count. */
export function deadByModule(r: DeadReport): Map<string, DeadCount> {
  const out = new Map<string, DeadCount>()
  const slot = (m: string) => out.get(m) ?? out.set(m, { files: 0, exports: 0, endpoints: 0 }).get(m)!
  for (const f of r.files) if (f.module) slot(f.module).files++
  for (const e of r.exports) if (e.module) slot(e.module).exports++
  for (const e of r.endpoints) if (e.module && !e.external) slot(e.module).endpoints++
  return out
}

export type RiskSeverity = 'critical' | 'high' | 'medium' | 'low'
export type RiskStatus = 'open' | 'fixed' | 'wontfix'
export type RiskLocation = { spec: string; repo: string | null; path: string; line: number | null; abs: string | null }
export type Risk = {
  id: string
  title: string
  severity: RiskSeverity
  status: RiskStatus
  modules: string[]
  files: string[]
  found: string
  body: string
  file: string
  locations: RiskLocation[]
}

/** Open risks per module id, most severe first (the server's order). */
export function openRisksByModule(risks: Risk[]): Map<string, Risk[]> {
  const out = new Map<string, Risk[]>()
  for (const r of risks) {
    if (r.status !== 'open') continue
    for (const m of r.modules) out.set(m, [...(out.get(m) ?? []), r])
  }
  return out
}
export type ApiLink = {
  client_repo: string
  client_module: string | null
  server_repo: string
  server_module: string | null
  method: string
  path: string
  call: string
  file: string
  abs: string
  line: number
  route_file: string
  route_line: number
}
export type ApiReport = { links: ApiLink[] }

/** `optional: null` — the code doesn't show whether the field may be left out. */
export type ParamField = { name: string; ty: string | null; optional: boolean | null }
/** `none`: the handler declares nothing; `unknown` / `partial`: the shape could not be read, see `note`. */
export type ParamSet = { status: 'none' | 'known' | 'partial' | 'unknown'; dto: string | null; fields: ParamField[]; note: string | null }
export type EndpointParams = { path: ParamField[]; query: ParamSet; body: ParamSet; headers: ParamField[]; upload: boolean; raw_request: boolean }
export type EndpointCaller = { repo: string; module: string | null; call: string; file: string; abs: string; line: number }
export type Endpoint = {
  repo: string
  module: string | null
  method: string
  path: string
  handler: string
  file: string
  abs: string
  line: number
  external: string | null
  params: EndpointParams
  callers: EndpointCaller[]
}
export type EndpointsReport = {
  repos: { name: string; routes: number; calls: number; skipped: string | null }[]
  endpoints: Endpoint[]
  callers_note: string | null
}

/** The graph layout kept in the context repo: direction (`LR`, `TB`) → module id → `[x, y]`. */
export type SharedLayout = { version: number; layouts: Record<string, Record<string, [number, number]>> }

/** Opens the file at a line in the local VS Code. */
export const editorLink = (abs: string, line = 1) => `vscode://file/${abs}:${line}`

export type SyncStatus = {
  repo: boolean
  remote: string | null
  branch: string | null
  upstream: string | null
  ahead: number
  behind: number
  dirty: string[]
  dirty_count: number
  interval_minutes: number | null
  running: boolean
  last_run: string | null
  last_ok: boolean | null
  last_message: string | null
}

export type Module = {
  id: string
  title: string
  repo?: string
  summary?: string
  paths?: string[]
  depends_on?: string[]
  tags?: string[]
  body: string
  file: string
}

export type Entry = {
  id: string
  date: string
  kind: string
  title: string
  modules?: string[]
  agent?: string
  author?: string
  commits?: string[]
  tags?: string[]
  body: string
  file: string
}

export type Hit = { kind: 'module' | 'entry' | 'risk'; id: string; title: string; snippet: string; score: number }

export type EntryRef = { id: string; date: string; kind: string; title: string }
export type DigestModule = { id: string; title: string; repo: string | null; first_time: boolean; kinds: Record<string, number>; entries: EntryRef[] }
/** `date`: when the risk was found (opened) or when its status changed (closed); `approximate` — not committed yet. */
export type DigestRisk = { id: string; title: string; severity: RiskSeverity; status: RiskStatus; modules: string[]; date: string; approximate: boolean }
export type Digest = {
  project: string
  /** Monday (UTC) and Sunday of the week. */
  week: string
  end: string
  /** Weeks that have entries, newest first. */
  weeks: { week: string; entries: number }[]
  total: number
  kinds: Count[]
  modules: DigestModule[]
  without_modules: EntryRef[]
  decisions: Entry[]
  incidents: Entry[]
  risks_opened: DigestRisk[]
  risks_closed: DigestRisk[]
  markdown: string
}

export const ENTRY_KINDS = ['fix', 'feature', 'refactor', 'decision', 'incident', 'note']

export type ProjectSummary = { name: string; description?: string; root: string; modules?: number; entries?: number; error?: string }

export type ModulePatch = Partial<Pick<Module, 'title' | 'repo' | 'summary' | 'paths' | 'depends_on' | 'tags' | 'body'>>

export type NewEntry = {
  title: string
  kind: string
  modules: string[]
  tags: string[]
  commits: string[]
  date?: string
  request?: string
  reason?: string
  response?: string
  changes?: string
  notes?: string
  body?: string
}

export type EntryPatch = Partial<Pick<NewEntry, 'title' | 'kind' | 'modules' | 'tags' | 'commits' | 'body'>>

/** Project every request is scoped to (`?project=`); null = the server's default. */
let currentProject: string | null = null
export const getProject = () => currentProject
export const setProject = (name: string | null) => {
  currentProject = name
}

const q = encodeURIComponent

function scoped(path: string): string {
  return currentProject ? `${path}${path.includes('?') ? '&' : '?'}project=${q(currentProject)}` : path
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(scoped(path), init)
  if (!res.ok) throw new Error((await res.text()) || `${res.status} ${res.statusText}`)
  return res.json()
}

const get = <T,>(path: string) => request<T>(path)

/** Mutating call; the server requires `X-Lore-Write: 1`. */
const send = <T,>(method: string, path: string, body?: unknown) =>
  request<T>(path, {
    method,
    headers: { 'Content-Type': 'application/json', 'X-Lore-Write': '1' },
    body: body === undefined ? undefined : JSON.stringify(body),
  })

export const api = {
  projects: () => get<ProjectSummary[]>('/api/projects'),
  saveModule: (id: string, patch: ModulePatch) => send<Module>('PUT', `/api/module?id=${q(id)}`, patch),
  createEntry: (entry: NewEntry) => send<Entry>('POST', '/api/entries', entry),
  updateEntry: (id: string, patch: EntryPatch) => send<Entry>('PUT', `/api/entry?id=${q(id)}`, patch),
  deleteEntry: (id: string) => send<{ deleted: string }>('DELETE', `/api/entry?id=${q(id)}`),
  project: () => get<Project>('/api/project'),
  graph: () => get<Graph>('/api/graph'),
  module: (id: string) => get<{ module: Module; entries: Entry[] }>(`/api/module?id=${q(id)}`),
  entries: (module?: string) => get<Entry[]>(`/api/entries${module ? `?module=${q(module)}` : ''}`),
  search: (query: string) => get<Hit[]>(`/api/search?q=${q(query)}`),
  brief: (modules: string[]) => get<{ markdown: string }>(`/api/brief?module=${q(modules.join(','))}`),
  stats: () => get<Stats>('/api/stats'),
  digest: (week?: string) => get<Digest>(`/api/digest${week ? `?week=${q(week)}` : ''}`),
  dead: () => get<DeadReport>('/api/dead'),
  risks: () => get<Risk[]>('/api/risks'),
  setRiskStatus: (id: string, status: RiskStatus) => send<Risk>('PUT', `/api/risk?id=${q(id)}`, { status }),
  usage: () => get<Usage>('/api/usage'),
  coverage: () => get<CommitCoverage>('/api/coverage'),
  apiLinks: () => get<ApiReport>('/api/apilinks'),
  endpoints: () => get<EndpointsReport>('/api/endpoints'),
  layout: () => get<SharedLayout>('/api/layout'),
  saveLayout: (dir: string, positions: Record<string, { x: number; y: number }>) => send<SharedLayout>('PUT', `/api/layout?dir=${q(dir)}`, { positions }),
  syncStatus: () => get<SyncStatus>('/api/sync'),
  syncNow: () => send<SyncStatus>('POST', '/api/sync'),
}

/** Kind colours, shared by charts; same hues as the `.kind-*` CSS classes. */
export const KIND_COLORS: Record<string, string> = {
  fix: '#f2555a',
  feature: '#3ecf8e',
  refactor: '#38bdf8',
  decision: '#c084fc',
  incident: '#f5a524',
  note: '#8b90a0',
}

const PALETTE = ['#7c8cff', '#3ecf8e', '#f5a524', '#f2555a', '#38bdf8', '#c084fc', '#f472b6', '#a3e635']

export function repoColor(repos: Repo[], name: string | null | undefined): string {
  const i = repos.findIndex((r) => r.name === name)
  return i < 0 ? '#8b8fa3' : PALETTE[i % PALETTE.length]
}

export function formatDate(iso: string): string {
  return new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
}
