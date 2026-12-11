import { afterEach } from 'vitest'
import { forgetUnsaved } from './storage'

// A write that a test made storage refuse is remembered for the visit; no test may see another's.
afterEach(forgetUnsaved)
