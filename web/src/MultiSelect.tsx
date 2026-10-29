import { useMemo, useState, type CSSProperties } from 'react'
import { repoColor, type Repo } from './api'

/** Chips + searchable dropdown over module ids. Unknown ids can be added with Enter. */
export default function MultiSelect(props: {
  value: string[]
  options: string[]
  repos: Repo[]
  onChange: (v: string[]) => void
  placeholder?: string
}) {
  const { value, options, repos, onChange, placeholder } = props
  const [query, setQuery] = useState('')
  const [open, setOpen] = useState(false)
  const [cursor, setCursor] = useState(0)

  const matches = useMemo(() => {
    const qq = query.trim().toLowerCase()
    return options.filter((o) => !value.includes(o) && o.includes(qq)).slice(0, 50)
  }, [options, value, query])

  const add = (id: string) => {
    const v = id.trim().toLowerCase()
    if (v && !value.includes(v)) onChange([...value, v])
    setQuery('')
    setCursor(0)
  }

  const onKey = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown') setCursor((c) => Math.min(c + 1, matches.length - 1))
    else if (e.key === 'ArrowUp') setCursor((c) => Math.max(c - 1, 0))
    else if (e.key === 'Enter') add(matches[cursor] ?? query)
    else if (e.key === 'Backspace' && !query && value.length) onChange(value.slice(0, -1))
    else if (e.key === 'Escape' && open) setOpen(false)
    else return
    e.preventDefault()
    e.stopPropagation()
  }

  return (
    <div className="multiselect">
      <div className="ms-box">
        {value.map((v) => (
          <span key={v} className="chip" style={{ '--c': repoColor(repos, v.split('/')[0]) } as CSSProperties}>
            {v}
            <button type="button" className="ms-x" title="Убрать" onClick={() => onChange(value.filter((x) => x !== v))}>
              ×
            </button>
          </span>
        ))}
        <input
          value={query}
          placeholder={value.length ? '' : placeholder ?? 'Поиск модуля…'}
          onChange={(e) => {
            setQuery(e.target.value)
            setOpen(true)
            setCursor(0)
          }}
          onFocus={() => setOpen(true)}
          onBlur={() => setTimeout(() => setOpen(false), 150)}
          onKeyDown={onKey}
        />
      </div>
      {open && matches.length > 0 && (
        <div className="ms-list">
          {matches.map((m, i) => (
            <button type="button" key={m} className={i === cursor ? 'active' : ''} onMouseDown={() => add(m)}>
              <span className="dot" style={{ background: repoColor(repos, m.split('/')[0]) }} />
              {m}
            </button>
          ))}
        </div>
      )}
    </div>
  )
}
