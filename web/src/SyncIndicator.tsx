import { useCallback, useEffect, useRef, useState } from 'react'
import { api, type SyncStatus } from './api'
import './insights.css'

const POLL_MS = 30_000

const time = (iso: string) => new Date(iso).toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' })

/** Top-bar git state of the context repo; "Обновить сейчас" pulls (never commits or pushes). */
export default function SyncIndicator({ onPulled }: { onPulled: () => void }) {
  const [s, setS] = useState<SyncStatus | null>(null)
  const [open, setOpen] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const ref = useRef<HTMLDivElement>(null)

  const refresh = useCallback(() => api.syncStatus().then(setS).catch(() => {}), [])

  useEffect(() => {
    refresh()
    const t = setInterval(refresh, POLL_MS)
    window.addEventListener('focus', refresh)
    return () => {
      clearInterval(t)
      window.removeEventListener('focus', refresh)
    }
  }, [refresh])

  useEffect(() => {
    if (!open) return
    const close = (e: MouseEvent) => !ref.current?.contains(e.target as globalThis.Node) && setOpen(false)
    window.addEventListener('mousedown', close)
    return () => window.removeEventListener('mousedown', close)
  }, [open])

  // A background pull that changed the repo: reload the data shown.
  const lastRun = useRef<string | null>(null)
  useEffect(() => {
    if (s?.last_run && lastRun.current && s.last_run !== lastRun.current && s.last_ok) onPulled()
    lastRun.current = s?.last_run ?? null
  }, [s, onPulled])

  const pull = async () => {
    setBusy(true)
    try {
      const next = await api.syncNow()
      lastRun.current = next.last_run
      setS(next)
      setError(null)
      if (next.last_ok) onPulled()
    } catch (e) {
      setError(String(e))
    } finally {
      setBusy(false)
    }
  }

  if (!s) return null
  const local = !s.repo || !s.remote
  const failed = s.last_ok === false
  const state = local ? 'local' : failed ? 'error' : s.behind > 0 ? 'behind' : s.ahead > 0 || s.dirty_count > 0 ? 'changed' : 'ok'
  const label = local
    ? 'локально'
    : [s.behind > 0 && `↓${s.behind}`, s.ahead > 0 && `↑${s.ahead}`, s.dirty_count > 0 && `●${s.dirty_count}`].filter(Boolean).join(' ') ||
      (failed ? 'ошибка' : 'синхр.')
  const tooltip = local
    ? s.repo
      ? 'У репозитория контекста нет remote `origin` — синхронизировать не с чем'
      : 'Контекст не в git-репозитории'
    : [
        `Ветка ${s.branch ?? '?'}${s.upstream ? ` → ${s.upstream}` : ''}`,
        `позади на ${s.behind}, впереди на ${s.ahead}, изменённых файлов ${s.dirty_count}`,
        s.last_run ? `последний pull в ${time(s.last_run)}: ${s.last_ok ? 'ok' : 'ошибка'}` : 'pull ещё не выполнялся',
      ].join('\n')

  return (
    <div className="sync" ref={ref}>
      <button className={`sync-pill sync-${state}`} onClick={() => setOpen(!open)} title={tooltip} aria-expanded={open}>
        <i className="sync-dot" />
        {label}
        {!local && s.last_run && <span className="sync-time">{time(s.last_run)}</span>}
      </button>
      {open && (
        <div className="sync-pop">
          {local ? (
            <p className="muted small">{tooltip}. Добавьте remote и используйте `lore sync` для commit + pull + push.</p>
          ) : (
            <>
              <div className="sync-facts">
                <span>Remote</span>
                <code title={s.remote ?? ''}>{s.remote}</code>
                <span>Ветка</span>
                <code>
                  {s.branch ?? '—'}
                  {s.upstream ? ` → ${s.upstream}` : ' (нет upstream)'}
                </code>
                <span>Позади / впереди</span>
                <b>
                  ↓{s.behind} / ↑{s.ahead}
                </b>
                <span>Авто-pull</span>
                <span>{s.interval_minutes ? `каждые ${s.interval_minutes} мин` : 'выключен (lore serve --sync N)'}</span>
                <span>Последний pull</span>
                <span>{s.last_run ? `${time(s.last_run)} · ${s.last_ok ? 'ok' : 'ошибка'}` : '—'}</span>
              </div>
              {s.last_message && <pre className={`sync-msg ${failed ? 'err' : ''}`}>{s.last_message}</pre>}
              {error && <pre className="sync-msg err">{error}</pre>}
              <button className="btn" disabled={busy || s.running} onClick={pull}>
                {busy || s.running ? 'Обновляю…' : 'Обновить сейчас'}
              </button>
              <p className="muted small">Только pull --rebase --autostash. Commit и push — командой `lore sync`.</p>
            </>
          )}
          {s.dirty_count > 0 && (
            <>
              <div className="section-label">Незакоммиченные файлы · {s.dirty_count}</div>
              <pre className="sync-dirty">{s.dirty.join('\n')}{s.dirty_count > s.dirty.length ? '\n…' : ''}</pre>
            </>
          )}
        </div>
      )}
    </div>
  )
}
