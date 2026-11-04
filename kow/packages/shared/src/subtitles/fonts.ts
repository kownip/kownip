import type { SubtitleFontId } from './style'

export interface SubtitleFont {
  id: SubtitleFontId
  label: string
  /** The @font-face family name (see fonts.css). */
  family: string
  /** The full CSS font-family value, with fallbacks. */
  stack: string
}

// Provisional list, pending approval. All are SIL OFL 1.1; the licence texts sit beside the files in
// assets/fonts/subtitles (Inter's is with the app font in assets/fonts).
export const SUBTITLE_FONTS: readonly SubtitleFont[] = [
  { id: 'sans', label: 'Inter', family: 'Inter', stack: '"Inter", system-ui, -apple-system, "Segoe UI", sans-serif' },
  { id: 'serif', label: 'Lora', family: 'Lora', stack: '"Lora", Georgia, "Times New Roman", serif' },
  { id: 'rounded', label: 'Nunito', family: 'Nunito', stack: '"Nunito", ui-rounded, "Hiragino Maru Gothic ProN", system-ui, sans-serif' },
  { id: 'mono', label: 'JetBrains Mono', family: 'JetBrains Mono', stack: '"JetBrains Mono", ui-monospace, "SF Mono", Menlo, Consolas, monospace' },
  { id: 'dyslexia', label: 'Atkinson Hyperlegible', family: 'Atkinson Hyperlegible', stack: '"Atkinson Hyperlegible", system-ui, sans-serif' },
]

export const subtitleFont = (id: SubtitleFontId): SubtitleFont => SUBTITLE_FONTS.find((f) => f.id === id) ?? SUBTITLE_FONTS[0]!
