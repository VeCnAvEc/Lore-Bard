import { createContext, useCallback, useContext, useState, type ReactNode } from 'react'
import './editor.css'

type Toast = { id: number; text: string; kind: 'ok' | 'error' }
type Notify = (text: string, kind?: Toast['kind']) => void

const ToastContext = createContext<Notify>(() => {})

export const useToast = () => useContext(ToastContext)

let nextId = 1

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([])
  const dismiss = (id: number) => setToasts((t) => t.filter((x) => x.id !== id))
  const notify = useCallback<Notify>((text, kind = 'ok') => {
    const id = nextId++
    setToasts((t) => [...t, { id, text, kind }])
    setTimeout(() => dismiss(id), kind === 'error' ? 7000 : 3000)
  }, [])

  return (
    <ToastContext.Provider value={notify}>
      {children}
      <div className="toasts" role="status">
        {toasts.map((t) => (
          <div key={t.id} className={`toast toast-${t.kind}`} onClick={() => dismiss(t.id)}>
            {t.text}
          </div>
        ))}
      </div>
    </ToastContext.Provider>
  )
}

/** Error text for a toast (server messages come as plain text). */
export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e))
