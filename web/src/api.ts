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
}

export type GraphEdge = { source: string; target: string }
export type Graph = { nodes: GraphNode[]; edges: GraphEdge[] }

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
}

const PALETTE = ['#7c8cff', '#3ecf8e', '#f5a524', '#f2555a', '#38bdf8', '#c084fc', '#f472b6', '#a3e635']

export function repoColor(repos: Repo[], name: string | null | undefined): string {
  const i = repos.findIndex((r) => r.name === name)
  return i < 0 ? '#8b8fa3' : PALETTE[i % PALETTE.length]
}

export function formatDate(iso: string): string {
  return new Date(iso).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' })
}
