# Restart prompt: apply a setting that needs a restart

Some settings are read once, at start. After an admin saves one, every admin page shows a prompt: "N settings need a
restart to apply." with Later and Restart now. Restart now restarts moss in place (same process id), waits until the new
process answers, then clears the prompt and shows the toast "The server restarted".

## Sub-features

- `rp-none` no setting waits: no prompt.
- `rp-set` `GET /api/v1/admin/config` has `can_restart: true`, and the saved setting has `restart_required: true`.
- `rp-prompt` the prompt shows on any admin page (here Jobs), with Later and Restart now.
- `rp-later` Later hides the prompt on every page until the page is loaded again. A new setting that needs a restart
  shows it again.
- `rp-restart` Restart now shows "Restarting the server…" with no buttons, then the toast, and the prompt is gone.
- `rp-after` the dashboard's `server.started_at` is new, and the setting no longer has `restart_required`.
- Not in the journey: a server that cannot restart (`--ephemeral`: the prompt only says to restart kownip yourself), and
  a server that does not come back in 2 minutes (an error toast). `RestartPrompt.test.tsx` and the settings tests
  (`crates/admin/src/settings/tests.rs`, `src/server/tests/spec_gate/settings.rs`) cover them.

## How to get to it (user POV)

Save a setting that says "Restart needed" under it (for example Metadata language) on any settings page. The prompt
shows at the bottom right on wide screens, above the bottom bar on a phone.

## Driving it with verify-kownip

Preconditions:

- `launch --fresh`: the setting is saved in the run's own data. `doctor` is all `ok`.

```sh
node --no-warnings $V drive restart-prompt
node --no-warnings $V drive restart-prompt --phone
```

- **Proof:** `PASS` in `steps.log`; `rp-prompt.png` the prompt; `rp-restarting.png` the progress; `rp-restarted.png` the
  toast and no prompt; `rp-after.json` a new `started_at` and `restart_required: false`.

## Gotchas

- moss restarts in place: its process id and the run's process group stay the same, so `doctor` still passes after.
- The journey leaves the setting applied, so a second drive in the same run fails at `rp-set` (nothing waits for a
  restart). `stop` and `launch --fresh` again before each drive.
- The setting is saved over the API, so the journey reloads the page to make it read the settings again. A save made
  in the page itself shows the prompt at once (the save replaces the cached settings).
- A moss that starts again takes a few seconds. The journey waits up to 90 seconds for the toast.
