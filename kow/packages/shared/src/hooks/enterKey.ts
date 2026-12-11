/** True when Enter commits the text in a field, not a character an input method (IME) is still composing.
    Japanese, Chinese and Korean input use Enter to confirm a candidate: that keydown is not a submit.
    `keyCode` 229 catches Safari, which can clear `isComposing` before the confirming keydown arrives. */
export function isCommitEnter(event: { key: string; keyCode: number; nativeEvent: KeyboardEvent }): boolean {
  return event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229
}
