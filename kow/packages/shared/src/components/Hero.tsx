import { useEffect, useRef, useState, type ButtonHTMLAttributes, type CSSProperties, type ReactNode, type Ref } from 'react'
import { Menu, type MenuEntry } from './Menu'
import { Select } from './Fields'
import './Hero.css'

export interface HeroProps {
  /** Accessible name of the hero. */
  label: string
  /** A CSS `background` value for the picture: a `url(...)` or a gradient. */
  art: string
  /** 0-360. The scrim fades into this hue, so the text reads on any picture. */
  hue?: number
  /** Lives over the picture's top-left corner (a back button, a breadcrumb). */
  top?: ReactNode
  sectionRef?: Ref<HTMLElement>
  /** A `view-transition-name`, so a card the user clicked can morph into this hero. */
  transitionName?: string
  /** Skip the fade-in: the hero arrives already on screen (a card has just grown into it). */
  still?: boolean
  /** The text block: an eyebrow, `h1`, meta lines, then a `HeroActions`. */
  children: ReactNode
}

/** The billboard at the top of Home and of a title's page. One size, one set of paddings: the pages put their own
    words in it but never resize it. The picture is clear at the top; from where the text begins it blurs and fades
    into the title's own colour. */
export function Hero({ label, art, hue = 0, top, sectionRef, transitionName, still, children }: HeroProps) {
  const copy = useRef<HTMLDivElement>(null)
  const [foot, setFoot] = useState(300) // the text block's height: the blur starts where the text does
  useEffect(() => {
    const el = copy.current
    if (!el) return
    setFoot(el.offsetHeight)
    const watch = typeof ResizeObserver === 'undefined' ? undefined : new ResizeObserver(() => setFoot(el.offsetHeight))
    watch?.observe(el)
    return () => watch?.disconnect()
  }, [])
  return (
    <section ref={sectionRef} className="hero" data-material="tile" style={{ '--foot': `${foot}px`, viewTransitionName: transitionName } as CSSProperties} aria-label={label}>
      <div key={art} className={`hero-fill${still ? ' is-still' : ''}`} style={{ '--hh': hue } as CSSProperties}>
        <div className="hero-art" style={{ background: art }} />
        <div className="hero-art hero-blur" style={{ background: art }} />
        <div className="hero-scrim" />
      </div>
      {top && <div className="hero-top">{top}</div>}
      <div ref={copy} className="hero-copy">{children}</div>
    </section>
  )
}

/** The row under the text: buttons first, then (for a movie) the selectors after a divider. */
export function HeroActions({ children }: { children: ReactNode }) {
  return <div className="hero-actions">{children}</div>
}

export function HeroDivider() {
  return <i className="hero-vr" aria-hidden="true" />
}

interface HeroButtonProps extends Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className'> {
  /** The one filled action in the hero. */
  primary?: boolean
}

/** A hero action with a word on it: 52px tall, radius 14. */
export function HeroButton({ primary, children, ...rest }: HeroButtonProps) {
  return <button type="button" className={`btn hero-btn${primary ? ' primary' : ''}`} data-material={primary ? undefined : 'control'} {...rest}>{children}</button>
}

/** A hero action that is only an icon, as tall as `HeroButton`. `tip` is read by a page-level tooltip, if it has one. */
export function HeroIconButton({ label, tip, children, ...rest }: Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'className' | 'aria-label'> & { label: string; tip?: boolean }) {
  return <button type="button" className="btn hero-btn hero-icon" data-material="control" aria-label={label} data-tip={tip ? label : undefined} {...rest}>{children}</button>
}

/** The hero's "more" menu: an icon button that opens a menu. */
export function HeroMenu({ label, items, children }: { label: string; items: MenuEntry[]; children: ReactNode }) {
  return <Menu label={label} items={items} alignStart triggerClassName="btn hero-btn hero-icon" triggerMaterial="control" triggerLabel={label}>{children}</Menu>
}

/** One playback choice: a pill that shows the current value and opens a short list. With one choice or none it shows
    the value and does not open, so the pill still says what will play. */
export function HeroSelector({ name, value, items }: { name: string; value: string; items: MenuEntry[] }) {
  return <Select name={name} value={value} items={items} className="hero-sel" glass />
}
