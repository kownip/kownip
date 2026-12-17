/** A specific audio track of a file (its `Track.number`), or a language as the tracks name it ("en"). A track number
    belongs to its file, so the request also names the file. */
export type AudioPick = { track: number; fileId: string } | { language: string }

/** Off; a specific text track; a language preference; or a picture track burned into the video. A track number
    belongs to its file, so a track pick also names the file. */
export type SubtitlePick = { off: true } | { track: number; fileId: string } | { language: string } | { burn: number; fileId: string }

/** The file a pick names, if it names one. */
export const fileOfPick = (pick: AudioPick | SubtitlePick | undefined): string | undefined => (pick && 'fileId' in pick ? pick.fileId : undefined)
