// A Testing Library wait (findBy, waitFor) ends as soon as its check passes. React can still have work queued then:
// the effects of the render that the check saw, and the renders that those effects start. A person cannot act in that
// gap, but a test can, and then it acts on a page that is half done. Under load the gap is wide enough to fail a test
// now and then. So every wait also waits until React's scheduler has nothing left to run.
//
// React's scheduler runs tasks in order of expiry. An idle task expires last, so it runs only after every task that
// is queued before it ends, including the tasks that those tasks queue.
import { configure, getConfig } from '@testing-library/react'
import { unstable_IdlePriority, unstable_scheduleCallback } from 'scheduler'

const wait = getConfig().asyncWrapper
configure({
  asyncWrapper: (cb) => wait(async () => {
    const result = await cb()
    await new Promise<void>((resolve) => { unstable_scheduleCallback(unstable_IdlePriority, () => resolve()) })
    return result
  }),
})
