import type { ReactNode } from 'react'
import type { RuleOrigin } from '../api/queries/rulePresets'
import { originTip, originWords } from '../pages/rulePresetModel'

/** Where a rule came from, as the last parts of its card's status line. */
export const originSegments = (origin: RuleOrigin | undefined): ReactNode[] =>
  originWords(origin).map((words) => <span key={words} title={originTip(origin)}>{words}</span>)
