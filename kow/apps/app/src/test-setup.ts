import '@testing-library/jest-dom/vitest'

// jsdom has no `HTMLImageElement.decode`; the title prefetch waits for it.
if (typeof HTMLImageElement !== 'undefined') HTMLImageElement.prototype.decode ??= () => Promise.resolve()
