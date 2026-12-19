---
name: verify-acquisition-renames
description: "Verify that kownip's acquisition settings refer to each other by id: a rename of a quality profile, custom format, library or download client never changes a decision (the default profile and library, the client a grab goes to, where the poller looks for a grab, what a naming pattern picks), and a delete never leaves a reference to nothing (a profile or format in use is refused, or a profile names a replacement). proptest on the real stores and a real database, with broken variants that each property must catch. Use before finishing any change to crates/acquisition/src/{quality,naming,grab,poll,activity,requests}.rs, crates/acquisition/src/clients/store.rs, crates/release/src/naming/{format_refs,tokens}.rs, or a migration that touches acquisition_defaults, library_profiles or grabs."
---

# Verify acquisition renames

The acquisition settings point at each other: a title, a request, a library and the server default name a quality
profile; a profile scores custom formats; a naming pattern names custom formats; a grab names its download client and
the category it was sent in. Each reference must be by id, or, where it is text a user writes (a naming pattern names a
format by its name), a rename must rewrite it in the same transaction. Otherwise a rename silently changes which profile
a request gets, which client a grab goes to, or what a file is called. This skill checks that with property tests on the
real code.

**Sync commit:** `e1bbead5`, plus the changes that are committed together with this line (the import of rules, the
delay profiles and the held releases; `check.sh` passed on them on 2026-12-18). At the first use after that commit,
replace the hash here with it.

## When this skill applies

Run `git diff --name-only <sync commit>..HEAD` and `git status --short`. If a file in the coverage record changed, run
the check before you call the change done.

## Coverage record

| Check | Covered files and symbols | What it verifies |
| --- | --- | --- |
| proptest `crates/acquisition/src/rename_props.rs` `prop_renames_and_deletes_keep_every_reference` (state machine, real stores, SQLite or Postgres through `dbtest`) | `crates/acquisition/src/quality.rs`: `Store::{create_profile, update_profile, delete_profile, set_default_profile, default_profile, profile_usage, create_format, update_format, delete_format, import_rules, list_profiles, list_formats}`, `usage_tx`, `naming_tx`<br>`crates/acquisition/src/naming.rs`: `Store::{get, put}`<br>`crates/acquisition/src/clients/store.rs`: `Store::{default_library, set_default_library}`<br>`migrations/0005_acquisition_defaults.sql` | Random sequences of profile, format and library creates, renames (case-only renames and name collisions too), deletes with and without a replacement, library profile assignments, naming saves, and imports of formats together with a profile that scores them (all of it is stored, or nothing). After every step the database equals a model that keeps every reference by id: the profiles, the server default (the first profile, never empty while a profile exists), the library profiles, the default film library, the formats, and the formats the naming config names (every name resolves to a format). Each store answer equals the model's: `NameTaken`, `InUse`, `BadReplacement`, `FormatNameTaken`, `FormatNotNameable`, `FormatInNaming`, `UnknownFormats`, `UnknownFormat`. |
| proptest `rename_props.rs` `prop_client_order_ignores_names` | `crates/acquisition/src/grab.rs`: `client_order` | The order the grabber tries clients in depends on priority, age and id, never on the names. |
| proptest `rename_props.rs` `prop_a_grab_keeps_its_category` | `crates/acquisition/src/grab.rs`: `GrabRecord::connection` (used by `poll.rs` `poll_once`, `activity.rs`, the admin queue and title files) | A grab is looked for in the category it was sent with, whatever the client's name or category is now. A grab with no kept category follows the client's. |
| proptest `crates/release/src/naming/format_refs_props.rs` | `crates/release/src/naming/format_refs.rs`: `Config::{rename_format, format_refs, names_format}`, `modifiers`, `split`<br>`crates/release/src/naming/tokens.rs`: `custom_format_token`<br>`crates/release/src/naming/movie.rs`: `movie_file_name` | R1: a format rename (any case in the pattern, include and exclude lists, `{Custom Format:X}`, `{Custom Formats}`, optional `{[...]}`) gives the same file name with only the old name replaced by the new one. R2: the refs after a rename are the refs before it with the name replaced, in the same fields and order. |

Not covered here (tested by example only): the Usenet account rekey (`crates/download/src/engine_usenet/runtime.rs`
`rekey`, test `an_account_change_moves_the_jobs_to_the_new_key`; the engine's concurrency is the verify-usenet skill's),
the download client pin refusal (`refuse_pinned` in `crates/admin/src/acquisition/mod.rs`), the request default library
(`Requests::default_library`), a held release (`crates/acquisition/src/holds.rs`, `migrations/0014_release_delay.sql`:
it is judged by the profile its request or title has now, never by the one kept in its row; test
`a_hold_follows_its_request_to_a_replaced_quality_profile`), titles and requests in `profile_usage` (the model has library and server-default uses
only), and the HTTP status of each refusal (the spec gate).

## How to run the check

From the repository root, with cargo:

```sh
bash .agents/skills/verify-acquisition-renames/scripts/check.sh           # properties and broken variants (~1 min warm)
bash .agents/skills/verify-acquisition-renames/scripts/check.sh --props   # the properties only
```

The stores run on SQLite in memory. To run them on Postgres, set `KOWNIP_TEST_POSTGRES_DSN` to a throwaway server,
one suite at a time per server:

```sh
B=/opt/homebrew/opt/postgresql@15/bin D="$(mktemp -d)/pg"
$B/initdb -D "$D" -U postgres -A trust >/dev/null
$B/pg_ctl -D "$D" -o "-p 54329 -k /tmp -c listen_addresses=127.0.0.1" -l "$D.log" -w start
$B/createdb -h 127.0.0.1 -p 54329 -U postgres moss_test
KOWNIP_TEST_POSTGRES_DSN=postgres://postgres@127.0.0.1:54329/moss_test bash .agents/skills/verify-acquisition-renames/scripts/check.sh --props
$B/pg_ctl -D "$D" stop
```

Exit 0 means every property holds and every broken variant fails the property named for it. A line marked `FAIL` says
what moved. A failing property prints the shortest failing step list (`step N <op>: got X, want Y`, or `after step N:
<what differs>`).

The broken variants change one line of the real code each, run the test, and put the file back (also on Ctrl-C). Do not
run the full check while another agent edits the same files in this worktree.

| Broken variant | The change | Caught by |
| --- | --- | --- |
| `format-rename-keeps-patterns` | `update_format` does not rewrite the naming patterns | the state machine: naming names a format that does not exist |
| `format-delete-ignores-naming` | `delete_format` deletes a format the naming patterns name | the state machine |
| `first-profile-not-default` | `create_profile` does not make the first profile the default | the state machine |
| `profile-delete-ignores-use` | `delete_profile` deletes a profile in use without a replacement | the state machine: `got ok, want InUse` |
| `import-ignores-a-refusal` | `import_rules` stores the formats although the profile is refused | the state machine: `got ok, want NameTaken` |
| `import-skips-score-check` | a new profile may score a format that does not exist | the state machine: `got ok, want UnknownFormat` |
| `rename-matches-case` | `rename_format` matches names with case | R1 |
| `rename-drops-exclude` | `rename_format` drops the `-` of an exclude list | R1 |
| `grab-uses-client-category` | `GrabRecord::connection` ignores the grab's category | `prop_a_grab_keeps_its_category` |
| `client-order-by-name` | `client_order` sorts by name before age | `prop_client_order_ignores_names` |

## Workflow when code changes

1. Run `check.sh`.
2. A property fails: read the shortest failing input. If the code is wrong, fix the code. If the rule changed on
   purpose, change the model in `rename_props.rs` (or the property) to the new rule, and say so to the user.
3. A broken variant reports that its line occurs 0 times: the code moved. Update the variant's `old` text in
   `check.sh` to the new line that has the same role, and check that the variant is still caught.
4. A new reference between acquisition settings (a new table that names a profile, format, client or library), or a
   new way to rename or delete one: add an op and a model field to the state machine, a check in `check`, and a broken
   variant that the new check catches.
5. Update the coverage record and the sync commit.

For a larger change, run the pstack `/maintain-formal-verification-skill` skill on this skill.
