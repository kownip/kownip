# TODO

The queue of work that needs doing, in the order to take it. When an item is
done, verified (its gate passes), committed and merged, **delete it from this
file**. Nothing here is history; `git log` is. Not-yet-important work lives in
`docs/backlog.md`. An item needs its gate written before it starts.

## 0. Re-pin kow

- [ ] **Re-pin kow after the commit.** `kow/api/PIN.md` records 0.35.0; `api/sync.sh`
  refuses an uncommitted `api/`. Run `api/sync.sh` and `npm run gen:api` in kow.
  Gate: PIN.md says 0.39.0 and the moss commit.
