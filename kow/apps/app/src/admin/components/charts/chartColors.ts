/** A colour a mark can take: the accent (a chart of one series, a total), one of the six `--chart-*` hues (a kind of
    thing), or `failed`, the state colour for work that went wrong. Nothing else takes a state colour. */
export type ChartColor = 'accent' | '1' | '2' | '3' | '4' | '5' | '6' | 'failed'

/** What each hue means, the same on every page: a person who learned that teal is direct play on Insights reads the
    Dashboard the same way. A new meaning gets its own line here; a list with its own fixed kinds (the kinds of work on
    Activity) has its own table, with the hues in order from 1. Any two hues can sit side by side. */
export const CHART_COLOR = {
  total: 'accent',
  direct: '1',
  transcode: '2',
  directStream: '3',
  movies: '4',
  shows: '5',
  reported: '3',
  failed: 'failed',
} as const satisfies Record<string, ChartColor>
