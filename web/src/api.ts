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

export type Hit = { kind: 'module' | 'entry'; id: string; title: string; snippet: string; score: number }

async function get<T>(path: string): Promise<T> {
  const res = await fetch(path)
  if (!res.ok) throw new Error(await res.text())
  return res.json()
}

const q = encodeURIComponent

export const api = {
  project: () => get<Project>('/api/project'),
  graph: () => get<Graph>('/api/graph'),
  module: (id: string) => get<{ module: Module; entries: Entry[] }>(`/api/module?id=${q(id)}`),
  entries: (module?: string) => get<Entry[]>(`/api/entries${module ? `?module=${q(module)}` : ''}`),
  search: (query: string) => get<Hit[]>(`/api/search?q=${q(query)}`),
  brief: (modules: string[]) => get<{ markdown: string }>(`/api/brief?module=${q(modules.join(','))}`),
  stats: () => get<Stats>('/api/stats'),
  syncStatus: () => get<SyncStatus>('/api/sync'),
  syncNow: async (): Promise<SyncStatus> => {
    const res = await fetch('/api/sync', { method: 'POST' })
    if (!res.ok) throw new Error(await res.text())
    return res.json()
  },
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
