import { useEffect, type ReactNode } from 'react'

const LEAVE = 'Есть несохранённые изменения. Закрыть без сохранения?'

/** Overlay dialog; asks before closing (Esc, backdrop, ✕, tab close) while `dirty`. */
export default function Modal(props: { title: ReactNode; dirty: boolean; onClose: () => void; children: ReactNode; footer: ReactNode; wide?: boolean }) {
  const { title, dirty, onClose, children, footer, wide } = props
  const close = () => {
    if (!dirty || window.confirm(LEAVE)) onClose()
  }

  useEffect(() => {
    if (!dirty) return
    const guard = (e: BeforeUnloadEvent) => e.preventDefault()
    window.addEventListener('beforeunload', guard)
    return () => window.removeEventListener('beforeunload', guard)
  }, [dirty])

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && close()
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  })

  return (
    <div className="modal-backdrop" onMouseDown={(e) => e.target === e.currentTarget && close()}>
      <div className={`modal ${wide ? 'wide' : ''}`} role="dialog" aria-modal="true">
        <div className="modal-head">
          <h2>{title}</h2>
          <button className="icon-btn" onClick={close} title="Закрыть">
            ✕
          </button>
        </div>
        <div className="modal-body">{children}</div>
        <div className="modal-foot">{footer}</div>
      </div>
    </div>
  )
}

export const csv = (s: string) =>
  s
    .split(/[,\n]/)
    .map((x) => x.trim())
    .filter(Boolean)
