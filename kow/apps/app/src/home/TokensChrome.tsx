import { Glass } from '@kow/shared'
import type { Chrome } from './chrome'

/** The tokens skin: every surface is one of the shared material roles, drawn by CSS (backdrop blur
    and the theme's fill), so it always follows what is behind it. */
export const tokensChrome: Chrome = {
  skin: 'tokens',
  // `role` on Glass names a material role (see MATERIALS.md), not an ARIA role.
  /* eslint-disable jsx-a11y/aria-role */
  Bar: ({ children }) => <Glass as="header" role="bar" className="hm-bar">{children}</Glass>,
  Pane: ({ children, label, wide }) => (
    <Glass role="menu" className={`hm-pane${wide ? ' hm-pane--wide' : ''}`} aria-label={label}>{children}</Glass>
  ),
  /* eslint-enable jsx-a11y/aria-role */
  Action: ({ children, primary, onClick }) => (
    <button type="button" className={`btn hm-action${primary ? ' primary' : ''}`} onClick={onClick}>{children}</button>
  ),
  Round: ({ children, label, onClick, expanded, dot }) => (
    <button type="button" className="icon-btn hm-round" aria-label={label} aria-expanded={expanded} onClick={onClick}>
      {children}
      {dot && <i className="hm-dot" />}
    </button>
  ),
}
