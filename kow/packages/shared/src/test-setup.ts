import '@testing-library/jest-dom/vitest'
import { afterEach } from 'vitest'

// Reduced motion is an attribute on <html>, which outlives a test.
afterEach(() => { if (typeof document !== 'undefined') document.documentElement.removeAttribute('data-reduced-motion') })
