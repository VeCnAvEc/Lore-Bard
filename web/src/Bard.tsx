import type { CSSProperties } from 'react'

export type BardMood = 'idle' | 'sing' | 'sleep' | 'think'

type Props = {
  size?: number
  mood?: BardMood
  className?: string
  style?: CSSProperties
  title?: string
}

/**
 * Lore Bard mascot: a small bard with a feathered hat and a lute.
 * Pure inline SVG — no assets, works offline, adapts to the theme via CSS tokens.
 */
export default function Bard({ size = 48, mood = 'idle', className = '', style, title = 'Lore Bard' }: Props) {
  const eyes =
    mood === 'sleep' ? (
      <g stroke="var(--bard-ink)" strokeWidth="2.2" strokeLinecap="round" fill="none">
        <path d="M40 47q3 3 6 0" />
        <path d="M54 47q3 3 6 0" />
      </g>
    ) : mood === 'sing' ? (
      <g stroke="var(--bard-ink)" strokeWidth="2.2" strokeLinecap="round" fill="none">
        <path d="M40 48q3 -3 6 0" />
        <path d="M54 48q3 -3 6 0" />
      </g>
    ) : (
      <g fill="var(--bard-ink)">
        <circle cx="43" cy="47" r="2.6" />
        <circle cx="57" cy="47" r="2.6" />
        <circle cx="44" cy="46" r="0.9" fill="#fff" />
        <circle cx="58" cy="46" r="0.9" fill="#fff" />
      </g>
    )

  const mouth =
    mood === 'sing' ? (
      <ellipse cx="50" cy="57" rx="3.6" ry="4.2" fill="var(--bard-ink)" />
    ) : mood === 'think' ? (
      <path d="M46 57h7" stroke="var(--bard-ink)" strokeWidth="2" strokeLinecap="round" />
    ) : (
      <path d="M45 55.5q5 4.5 10 0" stroke="var(--bard-ink)" strokeWidth="2" strokeLinecap="round" fill="none" />
    )

  return (
    <svg
      className={`bard bard-${mood} ${className}`}
      style={style}
      width={size}
      height={size}
      viewBox="0 0 100 100"
      role="img"
      aria-label={title}
    >
      <title>{title}</title>
      {/* cloak */}
      <path d="M26 96q2 -26 24 -30q22 4 24 30z" fill="var(--bard-cloak)" />
      <path d="M50 66l-7 30h14z" fill="var(--bard-cloak-2)" />
      {/* lute */}
      <g className="bard-lute">
        <rect x="66" y="50" width="5" height="28" rx="2" transform="rotate(38 68 64)" fill="var(--bard-wood-2)" />
        <ellipse cx="62" cy="82" rx="12" ry="10" transform="rotate(38 62 82)" fill="var(--bard-wood)" />
        <circle cx="62" cy="82" r="3.2" fill="var(--bard-wood-2)" />
        <path d="M56 88l20 -22M58 90l20 -22" stroke="var(--bard-string)" strokeWidth="0.8" />
      </g>
      {/* face */}
      <circle cx="50" cy="50" r="19" fill="var(--bard-skin)" />
      <circle cx="39" cy="54" r="3.2" fill="var(--bard-cheek)" />
      <circle cx="61" cy="54" r="3.2" fill="var(--bard-cheek)" />
      {eyes}
      {mouth}
      {/* hat */}
      <path d="M27 40q4 -20 26 -21q18 0 22 15q-24 -4 -48 6z" fill="var(--bard-hat)" />
      <path d="M26 41q24 -9 50 -6" stroke="var(--bard-hat-2)" strokeWidth="3.5" strokeLinecap="round" fill="none" />
      {/* feather */}
      <g className="bard-feather">
        <path d="M66 27q14 -16 26 -18q-6 12 -24 22z" fill="var(--bard-feather)" />
        <path d="M68 29q10 -10 22 -18" stroke="var(--bard-feather-2)" strokeWidth="1.2" fill="none" />
      </g>
      {/* notes while singing */}
      {mood === 'sing' && (
        <g className="bard-notes" fill="var(--accent)">
          <path d="M14 30v-12l8 -2v12" stroke="var(--accent)" strokeWidth="1.6" fill="none" />
          <circle cx="12.5" cy="30" r="2.4" />
          <circle cx="20.5" cy="28" r="2.4" />
          <path d="M8 52v-9" stroke="var(--accent)" strokeWidth="1.6" />
          <circle cx="6.5" cy="52" r="2.2" />
        </g>
      )}
      {mood === 'sleep' && (
        <text x="72" y="44" fontSize="11" fontWeight="700" fill="var(--muted)" className="bard-zzz">
          z
        </text>
      )}
    </svg>
  )
}
