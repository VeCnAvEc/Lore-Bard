import type { Repo } from './api'

/** Web base of a GitHub/GitLab remote: `git@github.com:o/r.git` → `https://github.com/o/r`. */
export function repoWebBase(url: string | undefined): string | null {
  if (!url) return null
  let u = url.trim()
  const ssh = u.match(/^(?:ssh:\/\/)?git@([^:/]+)[:/](.+)$/)
  if (ssh) u = `https://${ssh[1]}/${ssh[2]}`
  const m = u.match(/^https?:\/\/(?:[^@/]+@)?([^/]+)\/(.+?)(?:\.git)?\/?$/)
  if (!m || !/(^|\.)(github\.com|gitlab\.[a-z.]+)$|^gitlab\./.test(m[1])) return null
  return `https://${m[1]}/${m[2]}`
}

/** Link to a commit, preferring the repo of the entry's modules, then any repo with a known remote. */
export function commitUrl(repos: Repo[], modules: string[] | undefined, sha: string): string | null {
  if (!/^[0-9a-f]{4,40}$/i.test(sha)) return null
  const own = (modules ?? []).map((m) => repos.find((r) => r.name === m.split('/')[0]))
  for (const r of [...own, ...repos]) {
    const base = repoWebBase(r?.url)
    if (base) return `${base}${base.includes('gitlab') ? '/-' : ''}/commit/${sha}`
  }
  return null
}
