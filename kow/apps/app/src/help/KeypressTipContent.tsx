import { Keycap } from '@kow/shared'
import './KeyboardTip.css'

export const TIP_VISIBLE_MS = 8000

export type TipKind = 'poster' | 'episode' | 'summary'

/** The same example and formatting are used by the live tip and its preferences preview. */
export function KeypressTipContent({ kind }: { kind: TipKind }) {
  return <>{kind === 'poster' && <><Keycap>Space</Keycap> opens the title <b aria-hidden="true">·</b> </>}{(kind === 'episode' || kind === 'summary') && <><Keycap>Space</Keycap> expands text{kind === 'episode' && <> <b aria-hidden="true">·</b> </>}</>}{kind !== 'summary' && <><Keycap>Enter</Keycap> plays</>}</>
}
