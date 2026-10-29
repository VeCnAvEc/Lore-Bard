import { useEffect, useRef, useState, type PointerEvent } from 'react'
import type { WeekCount } from './api'
import { entriesWord, tipStyle, weekSpan } from './insights'
import './insights.css'

export type Range = [number, number]

const STEP_MS = 550
const DEFAULT_WINDOW = 3 // play window width in weeks (+1)

/** Week range picker over the whole log with an entries-per-week histogram behind it. */
export default function TimelineSlider(props: { weeks: WeekCount[]; range: Range | null; onChange: (r: Range | null) => void; className?: string }) {
  const { weeks, range, onChange, className } = props
  const n = weeks.length
  const [playing, setPlaying] = useState(false)
  const [hover, setHover] = useState<number | null>(null)
  const svgRef = useRef<SVGSVGElement>(null)
  const anchor = useRef<number | null>(null)
  const latest = useRef(range)
  latest.current = range

  useEffect(() => {
    if (!playing) return
    const t = setInterval(() => {
      const r = latest.current
      if (!r || r[1] >= n - 1) return setPlaying(false)
      onChange([r[0] + 1, r[1] + 1])
    }, STEP_MS)
    return () => clearInterval(t)
  }, [playing, n, onChange])

  if (n < 2) return null

  const [a, b] = range ? [Math.min(range[0], n - 1), Math.min(range[1], n - 1)] : [0, n - 1]
  const max = Math.max(1, ...weeks.map((w) => w.entries))
  const inRange = weeks.slice(a, b + 1).reduce((s, w) => s + w.entries, 0)

  const indexAt = (clientX: number) => {
    const rect = svgRef.current!.getBoundingClientRect()
    return Math.max(0, Math.min(n - 1, Math.floor(((clientX - rect.left) / rect.width) * n)))
  }
  const onDown = (e: PointerEvent<SVGSVGElement>) => {
    e.currentTarget.setPointerCapture(e.pointerId)
    anchor.current = indexAt(e.clientX)
    setPlaying(false)
    onChange([anchor.current, anchor.current])
  }
  const onMove = (e: PointerEvent<SVGSVGElement>) => {
    const i = indexAt(e.clientX)
    setHover(i)
    if (anchor.current !== null) onChange([Math.min(anchor.current, i), Math.max(anchor.current, i)])
  }
  const onUp = () => (anchor.current = null)

  const setEdge = (edge: 0 | 1, v: number) => {
    setPlaying(false)
    onChange(edge === 0 ? [Math.min(v, b), b] : [a, Math.max(v, a)])
  }

  const togglePlay = () => {
    if (!playing) {
      // Full span or already at the end: start a window from the first week.
      const width = range && range[1] - range[0] < n - 1 ? range[1] - range[0] : Math.min(DEFAULT_WINDOW, n - 1)
      if (!range || range[1] >= n - 1) onChange([0, width])
    }
    setPlaying(!playing)
  }

  const tip = hover !== null ? weeks[hover] : null

  return (
    <div className={`timeline nowheel ${className ?? ''}`}>
      <button className="tl-play" onClick={togglePlay} title={playing ? 'Пауза' : 'Проиграть по неделям'} aria-label={playing ? 'Пауза' : 'Проиграть по неделям'}>
        {playing ? '❚❚' : '▶'}
      </button>
      <div className="tl-track">
        <svg
          ref={svgRef}
          className="tl-hist"
          viewBox={`0 0 ${n} 100`}
          preserveAspectRatio="none"
          onPointerDown={onDown}
          onPointerMove={onMove}
          onPointerUp={onUp}
          onPointerLeave={() => setHover(null)}
          role="img"
          aria-label="Записей в неделю"
        >
          {weeks.map((w, i) => {
            const h = w.entries ? Math.max(6, (w.entries / max) * 100) : 0
            return <rect key={w.week} x={i + 0.12} width={0.76} y={100 - h} height={h} className={range && i >= a && i <= b ? 'in' : range ? 'out' : ''} />
          })}
          {range && <rect className="tl-window" x={a} width={b - a + 1} y={0} height={100} />}
        </svg>
        <input type="range" min={0} max={n - 1} value={a} onChange={(e) => setEdge(0, +e.target.value)} aria-label="Начало периода" />
        <input type="range" min={0} max={n - 1} value={b} onChange={(e) => setEdge(1, +e.target.value)} aria-label="Конец периода" />
        {tip && (
          <div className="tl-tip" style={tipStyle(hover!, n)}>
            {weekSpan(tip.week, tip.week)} · {entriesWord(tip.entries)}
          </div>
        )}
      </div>
      <div className="tl-label">
        <span>{weekSpan(weeks[a].week, weeks[b].week)}</span>
        <span className="muted">{range ? `${entriesWord(inRange)} · ${b - a + 1} нед.` : 'Весь период · выделите отрезок'}</span>
      </div>
      <button
        className="tl-reset"
        disabled={!range}
        onClick={() => {
          setPlaying(false)
          onChange(null)
        }}
      >
        Сброс
      </button>
    </div>
  )
}
