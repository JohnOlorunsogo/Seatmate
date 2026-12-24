interface Props {
  /** `working`: the halves take turns. `drawn`: they draw themselves once. */
  motion?: 'working' | 'drawn'
  /** How loud each side is now, from 0 to 1. */
  levels?: [number, number]
}

/** The logo: two equal halves, one for each side of the conversation. */
export function Mark({ motion, levels }: Props) {
  const half = (level: number | undefined) =>
    level === undefined
      ? undefined
      : { opacity: 0.3 + 0.7 * Math.min(1, level * 1.6), transform: `scale(${1 + 0.06 * level})` }
  return (
    <svg className={`mark ${motion ?? ''}`} viewBox="0 0 100 100" aria-hidden="true">
      <path className="me" pathLength="1" style={half(levels?.[0])} d="M79 16H39a17 17 0 0 0 0 34h1" />
      <path className="others" pathLength="1" style={half(levels?.[1])} d="M21 84h40a17 17 0 0 0 0-34h-1" />
    </svg>
  )
}
