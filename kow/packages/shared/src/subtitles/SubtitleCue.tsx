import { createElement, type ReactNode } from 'react'
import './fonts.css'
import './subtitles.css'
import { cueLines, parseCue, type CueNode } from './markup'
import { subtitleCss } from './subtitleCss'
import type { SubtitleStyle } from './style'

const render = (nodes: CueNode[]): ReactNode[] =>
  nodes.map((n, i) => (typeof n === 'string' ? n : createElement(n.tag, { key: i }, render(n.children))))

export interface SubtitleCueProps {
  /** The cue text: lines split on newlines, `<i> <b> <u>` supported, anything else shown as text. */
  text: string
  style: SubtitleStyle
  /** Which edge of the safe area the cue sits against. */
  align?: 'bottom' | 'top'
}

/**
 * One subtitle cue, absolutely positioned inside the nearest positioned ancestor, which must also be
 * a size container (`container-type: size`) so the text scales with the player.
 */
export function SubtitleCue({ text, style, align = 'bottom' }: SubtitleCueProps) {
  return (
    <div className="kow-subtitle" data-align={align} style={subtitleCss(style)}>
      {cueLines(text).map((line, i) => (
        <div className="kow-subtitle__line" key={i}>
          <span className="kow-subtitle__text">{render(parseCue(line))}</span>
        </div>
      ))}
    </div>
  )
}
