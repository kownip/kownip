# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 1. Task scheduler leftovers (design: `docs/task-scheduler.md`)

- [ ] **16.11 Scheduled work view.** `GET /api/v1/admin/schedules` (admin only) with
  one item per recurring runner (metadata changes feed, title expiry sweep, scan
  timer per library, history prune): id, label, scope, cadence, `last_run`,
  `next_run` (null with a reason when unknowable), `runs_as_task`. Today nothing
  exposes next fire times (`api/openapi.yaml` has no such route). Decide first
  whether the sweep and changes feed become scheduled tasks; add no task kind just
  for the view. Gate: fake-clock tests for each cadence boundary and the
  manual/never cases; route listed in the spec (version bump); `make check` green;
  then re-pin kow and `npm run gen:api` (kow's Schedules page is a separate kow item).
- [ ] **16.10 Docs for the built scheduler.** `docs/task-scheduler.md` still shows
  tasks 16.0 to 16.8 as `[ ]` and a Go API sketch, though the scheduler is built
  (`src/platform/tasks/`, migrations 0014 to 0016, spec 0.34.0). Mark built tasks,
  drop the finished briefs and the Go sketch, keep the decision log. Gate: no
  unticked box for a built task; no `internal/` or `func (s *Scheduler)` text
  except where marked historical.
