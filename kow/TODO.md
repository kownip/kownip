# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 1. Scheduler admin UI (moss tasks 16.8; pin is 0.35.0, scheduler API is in it)

- [ ] **Finish and verify the scheduler admin pages**: job priorities, progress and
  controls, failed-task inspection and retry, queue and live logs, library
  unprobed/failed files, automatic metadata, per-title refresh, scheduler settings.
  The pages exist (`packages/admin/src/pages/Queue.tsx`, `JobPage.tsx`,
  `SchedulerPages.test.tsx`); review and integrate the work in the tree, do not
  restart it. Gate: `npm run build && npm test && npm run lint && npm run typecheck`
  green, and a browser check at desktop and 390px of the job, queue, task detail
  and library failure flows.
- [ ] **Regenerate `packages/admin/src/api/openapi.json`** (`npm run gen:docs` in
  admin). It says 0.34.0; the pin (`api/PIN.md`) is 0.35.0. Own commit. Gate:
  `info.version` equals the pin and `ApiDocs.test.tsx` passes.

## 2. Browser checks owed

- [ ] **Pages after the one-app move** (Phase 4) and the **library page**
  (`apps/app/src/libraries/LibraryPage.tsx`, built 2026-11-13, never checked): look
  at them at desktop and 390px. Gate: checked, with defects fixed or listed here.
