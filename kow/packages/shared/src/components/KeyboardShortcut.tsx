import { Fragment, type ComponentProps } from 'react'

/** The app's navigation modifier: Option on Apple platforms, Alt elsewhere. */
export function shortcutModifier() {
  return /Mac|iPhone|iPad/.test(navigator.platform) ? '⌥' : 'Alt'
}

/** A single key or chord, using the same keycap throughout the app. */
export function Keycap({ className, ...props }: ComponentProps<'kbd'>) {
  return <kbd {...props} className={['keycap', className].filter(Boolean).join(' ')} />
}

/** Keep sequence and alternative separators outside the individual keycaps. */
export function KeyboardShortcut({ keys }: { keys: string }) {
  return <>{keys.split(/( then | \/ | · )/).map((part, index) =>
    /^( then | \/ | · )$/.test(part) ? <Fragment key={index}>{part}</Fragment> : <Keycap key={index}>{part}</Keycap>,
  )}</>
}
