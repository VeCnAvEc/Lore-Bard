import { useEffect, useState } from 'react'
import { api, getProject, setProject, type ProjectSummary } from './api'

const KEY = 'lore:project'

function stored(): string | null {
  try {
    return localStorage.getItem(KEY)
  } catch {
    return null
  }
}

/** Before the first render: scope the API to the last chosen project if the server still serves it. */
export async function initProject() {
  const last = stored()
  if (!last) return
  try {
    const list = await api.projects()
    if (list.some((p) => p.name === last)) setProject(last)
  } catch {
    // older server without /api/projects — stay on the default project
  }
}

/** Project picker in the top bar; hidden when the server serves a single project.
 *  `current` (the loaded project's name) only triggers a refresh of the counts. */
export default function ProjectSwitcher({ current, onSwitch }: { current: string; onSwitch: () => void }) {
  const [projects, setProjects] = useState<ProjectSummary[]>([])

  useEffect(() => {
    api.projects().then(setProjects).catch(() => setProjects([]))
  }, [current])

  if (projects.length < 2) return null

  const choose = (name: string) => {
    setProject(name)
    try {
      localStorage.setItem(KEY, name)
    } catch {
      // storage disabled — the choice just isn't remembered
    }
    onSwitch()
  }

  return (
    <select className="project-switch" value={getProject() ?? projects[0].name} onChange={(e) => choose(e.target.value)} title="Проект">
      {projects.map((p) => (
        <option key={p.name} value={p.name} disabled={!!p.error}>
          {p.name}
          {p.error ? ' — недоступен' : ` · ${p.modules ?? 0} мод. · ${p.entries ?? 0} зап.`}
        </option>
      ))}
    </select>
  )
}
