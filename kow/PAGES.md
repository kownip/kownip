# Building a page in KOW

This is the recipe for admin pages (`packages/admin`). The client (`apps/app`) will get its own once its
browse screens exist; it shares the tokens, materials and components in `@kow/shared`.

The Libraries page is the reference, and Jobs (`packages/admin/src/pages/Jobs.tsx`) is the second page
built the same way, so read both. Read `packages/admin/src/pages/Libraries.tsx` and
`TOKENS.md` before starting a page. The rules below are what carried over from it.

## Shape of a page

1. **Title row**: `<div className="title-row"><h1>…</h1></div>`. The page root takes
   `page-head` so the phone layout puts the toolbar's icons beside the title.
2. **Toolbar** (`components/Toolbar`): the count and a one-line note as the lead; icon-only
   tools at the right. Order of tool groups: actions on a selection (count first, then the
   actions, then clear), the select-mode/select-all button, create, then view tools (filter, table
   settings) and the page's `⋯` menu. A divider sits between two groups only when both have content.
3. **Table** (`components/DataTable`): the content sits on the page, not in a card.
   Sortable and resizable columns, column visibility through `useTablePrefs`. Outside select mode a
   click opens the row at any width; inside it a click selects instead, and shift and cmd/ctrl
   extend the selection. The last column is the pinned **action column**: a row `⋯`
   menu, no fill, the other cells fade out behind it.
4. **Panels** (`Panel`, `Surface`) for anything below the table. Content is a quiet surface,
   never glass.

## Form pages (Settings)

`packages/admin/src/pages/Settings.tsx` is the reference for a page that edits values instead of listing rows. It
is not a table page, so it has no toolbar: a title, one lead line, then `Tabs` (`components/Tabs`) drawn like the phone tab bar (a glass capsule with one lit capsule sliding under the chosen tab), one
tab per area, kept in the `?area=` query so a reload keeps it. The open area is a label column (title and a short description, sticky on desktop) beside a `Surface` panel of
rows; at 1100px and below the label stacks above the panel. A row is the name, moss's description, the
key and where the value comes from on the left, and the control on the right (under the text on a phone).

- The page reads moss's list and only decides where a key is shown (`settingsModel.ts`), so a new
  setting appears without a release; an unknown key lands in Maintenance with a label made from its
  name. Log level is managed on Developer under Diagnostics, so it is omitted here.
- Related rows can have their own label column and panel within a tab, as with Search in Metadata and
  Sign-in and setup in Server. Each label sticks only within its own section.
- One save model: every control saves itself (a text field on blur or Enter, a `Segmented` choice on
  pick), the row shows a quiet "Saved" that hangs under the control without moving it, and the reset icon
  (not shown for a choice with one option) sends `null` for a value set in KOW. moss's refusal
  reason shows under the row; a `loopback_only` refusal becomes a banner.
- **Hardware Acceleration** (Transcoding): its own label column, then three panels: the On/Off switch, "Encoders
  Found" (what the probe measured), and the hardware rows, which expand when the switch is on. Everything saves
  at once and applies to new streams. A notice (panel glass tinted with `--notice-tint`, closable) sits under the
  label when the saved choice is not the best one for this machine. It shows once per visit to the tab: the first
  time the pointer enters the section, or on a touch screen when the section scrolls into view.
- Controls come from `components/Fields` (`TextInput`, `Segmented`, `Switch`, `ChoiceList`). Read-only
  and secret rows show the value or "Configured" and have no control.
- **Settings** has **General**, **Tasks**, and **Maintenance**. General includes browser preferences
  and server settings. **Playback** has **Playback** and **Transcoding**. **Library settings** has
  **General**, **Metadata** and **Naming** (the naming form, not setting rows), with routes under
  `/library/settings/`. Library keeps all three tabs visible. Settings and Playback hide tabs with no visible rows. `settingsModel.ts` assigns keys
  to tabs. Unknown keys go to Maintenance and count as advanced. `ACQUISITION_` keys are shown on the Requests
  settings view, not under Settings.
- **Advanced switch:** at the far right of the tab row (under the tabs on a phone), saved per browser.
  Off, only basic rows show. On, all rows show, and each advanced row is marked: its label in the small size, italic, in `--faint`, with a
  small "Advanced" tag so the signal is not colour alone. moss's own `advanced` flag decides (built in
  moss, `GET /admin/config` items carry `advanced`); until the pin includes it, `settingsModel.ts` holds the list of basic keys.
- **Theme** is a single-select row in General, Appearance. It sets `data-theme` on `<html>`. Only Glass
  exists, so other themes are listed as "Coming soon" and disabled.
- **Reduce transparency** sets `data-reduce-transparency` on `<html>`: "Follow system" removes the
  attribute and leaves the device setting in charge, "On" and "Off" override it.
- **Refresh interval** is how often the lists and the dashboard ask moss again; it does not touch a
  running job's log, which keeps its own faster poll, or the settings list.
- These preferences live in this browser only: `localStorage` under `kow.prefs`, handled by
  `packages/admin/src/prefs.ts`; the Advanced switch is under `kow.settings.advanced`.

### Time and schedule inputs

- A `duration` setting uses `DurationInput` (a whole number and a unit). A `schedule` setting, and a
  library's scan schedule, use `ScheduleInput` (`components/`): a preset menu, or custom text that is a
  duration (`6h`), a 5-field cron line or an alias (`@daily`).
- `ScheduleInput` sends each text to `POST /api/v1/admin/schedules/check`. A bad text shows moss's
  message under the field and is not saved; a good cron text shows the next runs in the server time
  zone. Pass `allowManual` where `manual` (no automatic run) is an answer.

## Requests, Releases and Download

Three pages that find and fetch releases. Each is a useful page, and keeps its settings behind a **Settings** button on
the title row, as Library does (`components/SettingsToggle.tsx`; the button is lit on the settings view and goes back).
While you are on one of these pages (or Library), a list unfolds under its side rail item
(`components/SettingsNav.tsx`): first the page's other pages (All; History and Blocklist), then Settings. The side rail
item itself opens the page (Waiting; the queue). Every item has an icon, sized from the label's text (0.95em; the chevron 0.85em): the other pages
(`HistoryIcon`, `BlocklistIcon`, `CardsIcon`), Settings (`SlidersIcon`, its chevron at the end) and each settings tab
(General `SettingsIcon`, Metadata `MetadataIcon`, Naming `PencilIcon`, Profiles `LayersIcon`, Formats `RosetteIcon`, Sizes
`RulerIcon`, Indexers `RadarIcon`, Download clients `ServerIcon`). No two icons in the side rail are the same or look alike. The settings tabs line up under Settings' label. While its tabs are unfolded, Settings takes the current page's colour (`--accent`). Settings
opens the settings view, and its tabs unfold under it (a chevron turns down, `Collapse`) while the view is open; a page
tab folds them again. Requests' Settings is a plain link, as its settings view has no tabs.
The panels are in `pages/AcquisitionDownloads.tsx`. The old `/acquisition?area=…` links open the page that has the tab now.

- **Requests** (`pages/Requests.tsx`, `/requests`): the requests that wait for approval, with Approve and Decline;
  the lead says how many. **All** (`/requests/all`) lists every request, its state, the last search result, Search now
  and Cancel. A row shows the title and year, who asked and the library. The side rail shows the waiting count as a
  badge. Settings (`/requests/settings`, no tabs): the "Requests need approval" switch (the server setting
  `KOWNIP_ACQUISITION_REQUIRE_APPROVAL`, kept off the Settings page) and a default quality profile for each library.
- **Releases** (`pages/Releases.tsx`, `/releases`): the release search. Every release shows its rank or why it was
  refused, and Grab sends it to a client. Settings (`pages/ReleaseSettings.tsx`, `/releases/settings/<tab>`): the
  rules moss uses to pick a release, as tabs Profiles, Formats and Sizes (below).
- **Download** (`pages/Download.tsx`, `/download`): the queue, with no tab strip: the open downloads with the client's
  status, progress and time left, polled every 10 seconds; Remove asks first and can add the release to the
  blocklist. **History** (`/download/history`: imported, failed, lost and removed downloads, newest first; "Show
  older downloads" loads the next page) and **Blocklist** (`/download/blocklist`) are pages of their own, under one
  tab strip (History · Blocklist) that the title row's History button opens. Settings
  (`/download/settings/<tab>`): Indexers and Download clients (with remote path mappings). The built-in engines'
  settings will join it.
- A page's other pages (All; History, which holds Blocklist too) are buttons on its title row beside Settings (`PageToggle` in
  `components/SettingsToggle.tsx`): pressed, a button opens its page; pressed again, it goes back. Old `?tab=` links
  open the page.

The rules on the Releases settings view follow Sonarr and Radarr:

- **Profiles**: a grid of `SettingsCard`s (`components/SettingsCard.tsx`), A to Z by name, then a dashed "Add profile"
  card (`AddCard`). A card shows the name, a Clone button (`CloneIcon`), a status line (a dot, "Upgrades on" or "Upgrades
  off", "Cutoff <quality>") and the allowed qualities as chips. The cutoff chip is filled. A group chip shows `+N`; on
  hover or focus a tip (`TipChip`, `data-material="tip"`) lists its members. A card shows 6 chips, then "Show N more".
  The whole card opens `ProfileModal` (the name button stretches over the card; Clone and the chips sit above it). Clone
  opens the same dialog as a new profile named "<name> - Copy".
  `ProfileModal` (`components/ProfileModal.tsx`) is a wide centred dialog (`Drawer variant="modal"`) with Cancel and Save pinned under
  it, and Delete at the left when you edit. Its form uses `FormRow` (`components/FormRow.tsx`: label column at the
  left, right-aligned and bold; the control, a hint and an error beside it). **Left column:** Name; Upgrades allowed (a
  tick box); Upgrade until (a `Select` of the allowed qualities, the cutoff); Minimum format score; Upgrade until format
  score (0: never stop); Minimum format score increment (1 or more); then Custom formats (a table of Custom format and Score,
  one number field for each format, empty: no score; the list re-sorts by score a second after you stop typing).
  **Right column:** Qualities, best first: a bordered row for each
  with a tick box, the name, the members of a group as tags, and at the right a drag handle and a "more" menu. Drag a row by its handle
  to move it (a line shows where it lands); the handle also takes the Up and Down arrow keys. The menu does the same
  without a drag: move up, move down, move out of the group, move into a group (`moveChoices()` and `applyMove()`).
  "Edit groups" swaps the
  tick boxes for group tools (as in Radarr): a single quality gets a "make group" button (`GroupIcon`); a group shows
  its icon, a name field, an Ungroup button, and its qualities as dashed rows with their own handles. Drop a quality on
  the middle of a group to put it in the group; drop it near the top or bottom edge of a group to put it before or after
  the group. A group that becomes empty goes away. "Done editing groups" brings the tick boxes back. The cutoff is
  always an allowed row; refusing the cutoff row moves it to the nearest allowed one. The drag logic is in
  `moveTo()` and `moveMember()` in `acquisitionModel.ts`. A plain line from `summary()` in
  `acquisitionModel.ts` sits under the columns. "Edit sizes" (next to "Edit groups"; the two exclude each other) swaps the
  list for one `ProfileSizeRow` per quality, in item order: the name, "Default" or "Custom for this profile", a "Use the
  default sizes" button, the size slider and three number fields. The profile keeps its own limits for a quality only when they
  differ from the global ones (`setSize()`, `clearSize()`); they save with the profile, and a refusal from moss shows under
  the row of the quality it names. Under 1000px the columns stack: settings, qualities, then the scores.
  Deleting asks first and names the profile.
- **Formats**: a grid of `SettingsCard`s, A to Z by name, then an "Add format" card. A card shows the name, Clone and
  Export buttons, a status line (a dot, "N conditions") and a chip for each condition (its name, else its value, from
  `conditionTitle()`; the full sentence from `describe()` is its tooltip). A required condition is green and a negated
  one is red. The card opens `FormatModal` (`components/FormatModal.tsx`), the same kind of dialog. Clone opens it as a new
  format named "<name> - Copy". Export (`ExportDialog`, `components/FormatTransfer.tsx`) shows the format as JSON with
  Copy and Download. **Left:** Name, then Conditions as cards: the condition's name (else its value) as the card name,
  chips for the type, the value when a name is set, Negated and Required, a Clone button, then an "Add condition" card. "Add condition" opens a list of types, then
  `ConditionEditor`, a second dialog with an optional Name (up to 100 characters; it changes no match), the type, the value (text or pattern, a pick, a number or a From/To range, by
  type), Required and Negated. It changes the format only on Add or Save; Delete shows when you edit. A new format has
  Import at the left of the footer: it takes pasted JSON (`ImportDialog`, `parseImport()` in `formatModel.ts`) and
  replaces the name and conditions. A rule line says how the conditions combine: conditions of one type are
  alternatives, and every type must hold. A refusal from moss names its condition above the list.
  **Right:** "Try a release": moss parses a release name and says whether the unsaved format matches. Deleting asks
  first and says the format's score leaves every profile.
- **Sizes**: a table in one panel. A header row (Quality and title, Size per minute of runtime, Minimum, Preferred,
  Maximum) sits over one `SizeRow` (`components/SizeRow.tsx`) for each quality, best first, in the same columns, in MB
  per minute. A "Reset all" button (after a confirm) puts every changed quality back to its default. A line under the
  table says each limit is per minute; a second line says a quality title is what the `{Quality Title}` and
  `{Quality Full}` naming tokens show. Under each quality name is a Title field (the name is its placeholder; it saves
  when focus leaves it; empty goes back to the name). The row's reset icon and "Reset all" change sizes only, never titles. Under each name are the size ranges for a 45-minute episode and a 110-minute film. A slider
  (`SizeSlider`, `components/SizeSlider.tsx`) has three thumbs on one track, 0 to 2000 MB per minute, as on Radarr: Minimum,
  Preferred and Maximum. The track is a curve, as on Radarr: a size sits at its value to the power 1/1.1, and sizes
  round to 0.1. The thumbs keep their order. A Preferred or Maximum thumb at the end of the track means no
  limit. Each thumb takes the arrow keys (one step along the track), Page Up and Down, Home and End. The three number fields show the same values and
  work as before: a drag fills them, and typing moves the thumbs. Under each field a size per hour ("1.8 GB/h", or
  "Unlimited") has a tip with the size at 60, 90 and 120 minutes. A drag saves when you let go; typing saves when focus
  leaves the row. A quiet "Saved" shows; the reset icon is on when the row differs from its default. A wrong value stays
  in its field with the reason, and nothing is sent. Under 1180px the slider moves to its own line under the name and
  fields, and the slider column leaves the header. Under 860px the header goes and each field shows its own label.
- **Naming** is a tab of the Library settings view (`/library/settings/naming`; Sonarr and Radarr keep it under Settings → Media Management): the moss file naming settings (`GET` and `PUT /admin/naming`) as one form with Save and "Discard changes" (both off until something changes). `components/NamingPanel.tsx`. Four `FormSection`s, each a `Surface` panel of
  `FormRow`s: Characters (Replace illegal characters; Colon replacement, a `Select` with Sonarr's six choices, Custom adds
  a text field), Movies (Standard movie format, Movie folder format), Episodes (standard, daily and anime episode formats,
  Multi-episode style with an example, series, season and specials folder formats) and Release group (the text a bare
  `{Release Group}` shows when a file has none). Format fields are monospace. Under a format, "Example" shows the name it
  makes: 400 ms after the last change the unsaved config goes to `POST /admin/naming/test`. A refusal from the test or from
  Save (`invalid_naming`) shows Sonarr's or Radarr's message under the field it names. A "Tokens" disclosure under a format
  lists the tokens moss accepts for it (`tokens` in the settings); a chip puts `{token}` at the caret. The daily and anime
  formats say they are kept for an import: kownip has no series types yet. Pure logic in `namingModel.ts`.
- The profile list runs best first on screen and worst first on the wire; `acquisitionModel.ts` does the
  reversing and the other pure logic (moves, groups, checks that repeat moss's, size reading, scores as typed).
  `formatModel.ts` holds the same for custom formats (and export, import and clone).

## Apps

`packages/admin/src/pages/Apps.tsx` (route `/apps`, next to Users) manages the apps that sign in through moss's OpenID Connect
provider. A list page: toolbar (add, then refresh, rotate signing key, table settings), `AppsTable`, and `AppDrawer` for
add and edit.

- Off state: when `/api/v1/server` says `oidc_provider: false` (or the list answers 404 resource `oidc`) the page shows one
  panel that says the public URL must be https or localhost. No table. The public URL is the `KOWNIP_SERVER_PUBLIC_URL`
  setting; there is no admin setting to link to yet.
- Drawer form: name, redirect addresses (one per line), sign-out addresses, switches (Public app, Require PKCE, Skip the
  consent screen, Allow plain http), two lifetimes (number and unit, sent as seconds) and allowed roles (none: everyone). A
  public app forces PKCE on. `invalid_client_field` shows under the field `error.details.field` names. Below the form, for an
  edit: Secrets (confidential apps), Claims preview, Setup help, Delete.
- A secret is shown once, in `AppSecret` (a dialog with copy buttons), and only in the state of the opener. Lists show the
  `prefix` only.
- `components/CopyButton` copies a value (icon form for tables, labelled form for panels). Pure logic is in `appsModel.ts`.

## A library's own page

The Library page uses accordion cards. Each card shows a chevron, a library icon, the name,
the path, an item count, and the scan state. Select a card or press Enter to expand its details.
Only one card opens at a time. The
details show library facts, counts, and status notes. Changes to scan interval and automatic
metadata save immediately. The details also offer Scan library, Refresh metadata, Open library,
and a pencil to edit the library. In select mode, a row click toggles selection.

The row menu also has **Rename files** (`components/RenameDialog.tsx`, a `Drawer variant="modal"`). It asks moss for a
rename preview (`POST /admin/libraries/{id}/rename-preview`) and lists each file that would change: a status tag (green
Rename; amber Name taken, Too long, No name or Unsafe path, each with a tip), the path now and the new path in monospace
with the folder faint, and the subtitle and `.nfo` files that move with it. Renames come first. A summary line counts
renames and kept files. A tick box moves files into the folders the naming settings make (a new preview). "Rename N
files" applies the plan; nothing changes before it. On success the dialog closes with a toast. If a file changed or
failed, the dialog stays and lists those files with the reason. A busy library (409) or unwritable folder (403) shows the
reason; an old plan (404) is previewed again.

Open library in the details or row menu goes to the app's library page (`/library/:id`). Dashboard
and job-page library links go there too. The old `/admin/libraries/:id` address redirects there.
Use `AppLink` and `libraryPath` from `router.tsx` for these links.

## Job pages

`packages/admin/src/pages/JobPage.tsx` (route `/jobs/:id`) is the page for one job, replacing the old `JobDrawer`
side drawer. Opening a job from the Jobs page (a click on a row, Enter, or the row menu's "Open job")
navigates here.

- Shape: a `crumb` back to Jobs above the `h1` (the job's kind · library), then `Panel`/`Surface`
  sections — quiet surfaces, never glass — for the details, the running progress, the result and the
  log.
- Details: the state pill, kind, library (a link to `/libraries/:id` when the library still exists),
  root path, started, finished, the ticking elapsed / total duration and the job id in mono, plus the
  error text when the job failed.
- Progress (running only): the shared `ProgressBar` and phase text, polled while the job runs and left
  alone once it ends.
- Result: scan figures (found/added/updated/unchanged/restored/removed/purged/failed) or metadata
  figures (matched/unmatched/skipped/failed), the failed files (path + message) for scans and the
  provider errors for metadata; an honest "no result yet / reported none" note otherwise.
- Log: every entry from `GET /api/v1/jobs/{id}/logs` (time, level as a word, message, structured
  fields), a capped-height scroll that stays pinned to the newest line while running, and the
  dropped-lines note. moss's log ring is bounded, so there is no "load older" beyond it.
- A running job has a "Cancel job" action (no confirmation, as the drawer had it). An unknown id is an
  empty state with a link back to Jobs.
- Running now (queued, running or paused jobs only): `components/RunningTasks` lists this job's tasks
  that moss is running, picked out of `GET /admin/queue` by `job_id`: kind, key, a Details link and a
  Log button. Log points the live task log below at that task; "Show every task of this job" points it
  back. The live log is open while the job is active. moss's stored job log holds only summary lines and
  failures; per-task lines exist only in the live stream, so a finished job's log stays short.

The queue page (`pages/Queue.tsx`, route `/queue`) is the scheduler's own view: the `workers` lane as
`WorkerSlots` tiles, the other lanes as bars, what waits at each priority, the running tasks and a live
log. The Jobs page opens with a running-jobs card (`pages/RunningJobs.tsx`, each running job with progress) and, at the far right,
a small queue card. The job page is flat: titled sections parted by hairlines, no card or glass per section; only the
logs sit in an inset well. The queue page is reached from the queue card at the top of the Jobs page (`pages/QueueCard.tsx`: workers busy, running,
waiting; the whole card is the link, and it keeps its dashes if moss cannot report) and is deliberately not
in the navigation. A finished job's row menu has "Re-run job" (`useRerunJob`): a scan or metadata job goes
back to its library, a reindex to the search index; hidden while the job is active or its library is gone.
moss does not say which worker holds a task, so a tile reads "a slot is busy with this", not a fixed
worker; a real per-worker view needs `worker`, `started_at` and `label` on `running_tasks`
(`MOSS-REQUESTS.md`).

The Jobs page uses the same one-button select mode as Libraries: the button enters with nothing
selected, then selects every visible job or clears that selection, and the close/× or Escape leaves
the mode.

## API docs

`packages/admin/src/pages/ApiDocs.tsx` (route `/api-docs`) is a long reading page for the pinned moss
contract: one scrolling column of sections with a sticky outline beside it. It is not a form or a
table page, so it has no toolbar: a title, a short header band (spec title, version, servers, the
pinned-contract note), then the reference itself.

- Data comes from `packages/admin/src/api/openapi.json`, a JSON copy of `api/moss-openapi.yaml` written by
  `npm run gen:docs` (`packages/admin/scripts/gen-openapi.mjs`, build-time `js-yaml` only). The page never
  hand-maintains an endpoint list; a changed spec only needs regenerating, and the JSON is committed
  like `schema.d.ts`. `resolveJsonModule` is on in `tsconfig.app.json` for that import.
- The pure logic lives in `pages/apiDocsModel.ts` (collect, group, search, `$ref` resolution with
  cycle protection and a depth cap, schema flattening) and is unit-tested. The page renders from it.
- Shape: the right column is every operation in turn, grouped by the last resource noun in the path
  (Health, Metrics, Dashboard, Libraries, Jobs, Activity, Movies, Series, Episodes, Items, Continue
  watching, Images, Media), each group under an `h2` and each operation an `article` titled by the spec's
  `summary`. Methods are not merged: each operation keeps its own section, with its method badge and mono
  path above the title, plus `admin`/`user`/`ops` and `x-status` badges.
- Outline: the shared `components/Outline` (`Outline`, two levels: group, then one button per operation,
  labelled by summary with a mono method badge). It sits in a sticky, independently-scrolling column with the
  filter box above it. `hooks/useScrollSpy` marks the section under the header (`aria-current="location"`),
  and a click scrolls to it. The filter hides sections and outline items together.
- Detail: method badge, mono path, operationId, summary, plain-text paragraphs (no markdown renderer),
  a parameters table, request body, responses (status + description + schema), and auth. Schemas expand
  `$ref` inline, indented, with required marks (ink vs muted), arrays, enums, formats, defaults and
  examples.
- Deep link: the operation being read lives in the query (`#/api-docs?op=getJob`) and follows the scroll
  (replace, so back does not walk through every section). Opening a link scrolls to that section. An
  unknown `op` shows an honest not-found note above the sections.
- Phone (≤860px): one column; the filter and outline fold into a "Jump to" disclosure above the sections.
  Long paths and schemas wrap inside their own box; there is no horizontal page scroll.
- The parameters table is a read-only spec table, not a
  `DataTable`: it has no sort, selection or row actions, so it scrolls inside its own box instead.

## Users

`packages/admin/src/pages/Users.tsx` is a table page: title row, toolbar, `DataTable`. It answers one question,
who can sign in and what can they see, and states one finding in the toolbar's lead line: moss denies by
default, so a new user sees nothing until given a role ("6 users · 2 admins · 1 sees nothing yet"). The same
people carry a warning "No access" pill (`.pill.warn`, in `ListPage.css`).

- **Toolbar:** add (+), then filter (All, Admins, Disabled, No access) and table settings. There is no select
  mode: no bulk action is defined yet, and a select mode with nothing to do is noise. Add it with the first one.
- **Columns:** User (display name over `@username` in mono; "You" marks the signed-in row), Access (Admin, up
  to two role names then +n, or No access), Status (a Disabled pill, nothing when active), Last seen,
  Created (ISO day), then the pinned row menu. Disabled rows stay but read as switched off (muted name).
- **Row menu:** Edit, Reset password (opens the drawer in the password field), Make or Remove admin,
  Disable or Enable. Disabling asks first and names the consequence; so does removing your own admin role.
  Enabling and making someone admin do not ask.
- **Drawer (`UserDrawer.tsx`):** one form for add and edit. Rules sit beside their field and are tied with
  `aria-describedby`; moss's refusals (`username_taken`, `invalid_user`, `last_admin`) show beside the field
  they name via `refusalFor` in `usersModel.ts`, which branches on `error.code`. An edit ends with a Disable
  section that says what it does.
- **Phone:** the shared card layout, four lines: name and menu, username, last seen, access and status.
  Created leaves the card and stays in table settings.
- **Not built yet:** the Roles tab (roles, member counts, the libraries each unlocks; `Tabs` with a `?tab=`
  query, as Settings does) and sign-in. Per-library access is edited from the Libraries drawer.
- **Data:** real admin routes. `packages/admin/src/api/users.ts` joins the server's separate lists (users, roles, each
  user's roles, each library's access) into one `User` shape in a single shared `['directory']` query, so
  `useUsers` and `useRoles` never disagree. Create and update make a second call for roles. "Last seen" shows a
  dash until the server reports it (`MOSS-REQUESTS.md` item 15).

## Errors on any page

- A page that cannot load shows `ErrorPanel` (`@kow/shared`) with the react-query `error`, a title such as
  "Couldn't load the jobs", and `onRetry`. It shows moss's message (or "Can't reach the server" for a network
  failure, or "The server did not answer in time" after the request timeout), Retry and Details. An admin also
  sees the code and the request id. `retryLabel` and `message` change the button label and the shown text.
- A render error does not leave a blank page. `ErrorBoundary` (`@kow/shared`) wraps the app and the routes, and
  shows `CrashPanel`: "This screen stopped working" with Reload and Details. The route boundary clears when the
  route changes. A page needs no boundary of its own.
- A failed action shows `useErrorToast()(err, "Couldn't save …")`: a toast with a "Details" button. The toast
  stays while the pointer or focus is on it.
- Details opens `ErrorDialog`: code, status, request id (click to copy), time, "View report" (a preview with
  Copy and Download; an admin's report adds the server log for the request) and "Send to admin" ("Save as
  issue" for an admin). Send is off when the error has no request id.
- Branch on `error.code`, never on the message. `describeError` turns any thrown value into the title and text.

## Issues

`packages/admin/src/pages/Issues.tsx` (route `/issues`) lists the errors people sent to the admin. It is a
table page: title row, toolbar (filter Open, Resolved, All; table settings), `DataTable`.

- **Side rail:** Issues has a badge with the open count (`ShellItem.badge`), asked for every minute and on
  each page change. The badge is the only notification.
- **Columns:** Status (Open is a warning pill), Error (the title over the code in mono), Sent by, Sent, and
  Request id (hidden by default), then the row menu (Open issue, Resolve or Reopen, Delete).
- **Drawer (`IssueDrawer.tsx`):** the facts, "View in Logs" (filtered by the request id) and "Open job",
  the reporter's note, and the stored report with Copy and Download. The report is a snapshot: it stays after
  the log rows are purged. Resolve or Reopen in the footer; Delete asks first.

## Logs

`packages/admin/src/pages/Logs.tsx` (route `/logs`) is the server log, as Sonarr and Radarr show theirs.

- A status panel: disk use of the cap, how long each kind of line is kept, the last clean-up, rows not
  stored. While debug logging is on, a banner says until when and has Stop.
- `Tabs` (`?tab=files`): **Log** and **Files**.
- **Log:** the toolbar filter (level, time range) and table settings; a find row (text, request id, job).
  The filters live in the query (`?request_id=`, `?job=`, `?level=`, `?since=`, `?q=`), so an issue or a job
  links here filtered. A text search without a range looks at the last 24 hours (moss needs a window). The
  table shows time, level, the message over its fields, and the request id; a row opens a drawer with the
  whole row and "Show this request". Pages are newest first with Previous and Next (cursor pages).
- **Files:** `moss.log` and its rotated files, with View (the last 1000 lines) and Download.
- Retention and debug logging are settings: Settings has a **Logs** tab for the `KOWNIP_LOGS_*` keys, and
  Developer, Diagnostics has "Debug logging" (1 hour, 24 hours, Stop).
- The job and task pages have "Download job report" and "View in Logs" (`components/JobReportActions`).

## Pre-app screens (Login, Setup, Admins only)

Screens shown before there is a signed-in person are not pages in the recipe above: no header, side rail, toolbar
or title row. `AuthCard` (`components/AuthCard.tsx`) draws them as a split screen over the `Backdrop`:

- Left column: the kownip tile (`KownipMark` in a 76px `--radius-card` surface tile), a display title
  (`--font-display`, `--fs-display`), one lead line, then the form (max 400px, centred text, fields aligned to the
  start). An optional `footer` sits at the bottom of the column: one quiet `.auth-link` button or a hint line.
- Right, from 960px: `SigninArt`, a picture panel inset `--inset-art` from the window, `--radius-art`, sticky at full
  height. It shows the forest photo (`assets/signin/forest.webp`, CC0, credit in that folder's README) or, with the
  Sign-in artwork setting on backdrops, 3 to 5 library backdrops in strips slanted 10 degrees off vertical, fading in
  one after another as they load. A backdrop that fails puts the forest back. Below 960px there is no panel.

Fields are `AuthField` (a `TextInput` under a visible label, with an optional hint line); the one error is a single
`role="alert"` line; the action is a full-width `.btn.primary`.

Login follows moss's `signin.methods` (`GET /api/v1/server`): with passkeys and passwords it shows a chooser (passkey
button, password button), and the password form has "Other ways to sign in" in the footer to go back. Passwords only:
the form at once. Passkeys only: the passkey button and "No passkey? Ask your admin for a sign-in link." Passkeys only
in a browser with no passkeys: a message and no button. The title is "Sign in to <server name>"; with no name it ends in the logo's "kownip." (`KownipName`). Passkey
autofill runs on the password form only. The behaviour contract (gate, `next`, 401 handling) is in `AUTH.md`.

## Dashboard

`packages/admin/src/pages/Dashboard.tsx` (route `/dashboard`) is the page for the server's state. It has no
toolbar and no table: a title with the age of the data, one status band, then two columns. Its
shape is read from `useDashboard` (`GET /api/v1/admin/dashboard`) only; every figure is moss's.

- Title: `h1` "Dashboard" with "Updated <time>" at the right, the age in words ("3 min ago",
  ticking through `useNow`), the full date in the tooltip. Two days old or more, the date.
- Status band (`Surface`, full width): the database as a `pill` (positive or negative, never colour
  alone), then moss's version, API spec and uptime as a short definition list.
- Wide column (left, 1fr): **Needs attention** first, then **Running jobs** (the shared `ProgressBar`
  per job, linking to `/jobs/:id`), **Libraries** (name, counts, last scan and the warning pills, each
  name linking to `/libraries/:id`, six rows then "All N libraries"), and **Recent jobs** (five rows,
  then "All jobs"). Rows link to where a thing is fixed.
- Narrow column (340px, right): **Totals** (four `Tile`s: video files, not probed, not matched, running
  jobs), **Recent activity** (eight events, then "N more events not shown here"; moss's dropped count
  still shows below), and **Not available from moss yet**.
- Attention rows come from the data only. A failed job, failed scan files, failed metadata lookups,
  unprobed and unmatched items (each linking to its job or library), and an unhealthy database. A
  section moss could not build is an attention row too, so "Nothing needs attention." is never said
  about data KOW does not have. With nothing to attend to, it says so in one line.
- Not available: one dashed `Surface` (`pending`) that names each gap and the MOSS-REQUESTS.md section
  it waits on. No ghost chart or table.
- States: a skeleton of the real shape while the first response comes (`role="status"`, not a bare
  "Loading…"); a full error inside the page; partial failures in place (libraries missing, counts
  missing, each named in attention and in its own panel); empty lists keep their panel and say what
  is missing. An empty jobs list after a moss restart is "since moss last started", never "nothing ever ran".
- Phone (860px and under): one column in this order: status, attention, totals, running jobs,
  libraries, recent jobs, activity, not available. The side and main columns are `display: contents`
  there, so the order is set on each section.
- Page CSS: `Dashboard.css` (layout, status band, skeleton). The pills and the title row stay in
  `pages.css`, which other pages share.

## Side rail, tab bar and the magnifier

Any bar of navigation items (the side rail, the phone tab bar, a page's tabs) uses the magnifier, so it behaves the
same everywhere. Do not write another one: call `hooks/useMagnifier.ts`.

**The effect.** Press and drag across the bar (a phone also takes a press and hold) and the current-item
capsule becomes a lens, centred on the pointer. It follows on an underdamped spring, so a quick drag
overshoots and stretches along its motion. Each item is magnified and tinted with `--accent` by how close the
lens is (`--mag`, continuous, so the size never snaps between items). Letting go picks the item under the lens;
a plain click or tap is untouched. Do not navigate while scrubbing.

**Using it.**

- `useMagnifier(ref, { items, current, gesture, prefix, stretchMax, onPick, onCancel })` returns the pointer
  handlers to spread on the bar. `gesture` says how a pointer scrubs (axis, slop, optional hold) or `null` to ignore
  it. `onPick` receives the item to open; the page decides what that means (navigate, change tab).
- It writes `--p-x --p-y --p-w --p-h` (the capsule's box), `--p-sx --p-sy` (stretch, only while scrubbing), `--p-on`,
  `data-scrub` on the bar, `data-pick` on the item under the lens and `--mag` on every item, with `p` the prefix.
  `placeOn(bar, prefix, el)` rests the capsule on an item.
- The bar's CSS owns the look. Position the capsule with the `translate` property, never `transform: translate`:
  the scrub rule scales the capsule with `transform`, and `scale` runs after `translate`, so a translating
  transform would multiply the offset and make the lens drift from the pointer. Measure items by
  `offsetLeft`/`offsetWidth`, never `getBoundingClientRect`, because a magnified item is scaled.
- Examples: `Shell` in `packages/shared/src/shell/` (the frame the admin portal and user preferences share; vertical on a wide screen, horizontal on a phone) and `components/Tabs.tsx`.

**The side rail.** On a wide screen the current page is one capsule that slides down the side rail and its width comes
from layout (the side rail minus its margins), so it follows the side rail as it widens. The side rail is wide by default and does not react to the pointer. The
icon-only double-chevron toggle at the bottom collapses it to icons and expands it again: the chevrons point
left while it is wide and turn half a turn to point right when it is narrow, and hovering it names the action: "Collapse" fades in beside the icon while the side rail is wide, an "Expand sidebar"
tooltip shows while it is narrow (persisted as `kow.rail`).

## Reuse, do not rebuild

- Menus: `Menu`. The row menu on a multi-selection offers only what applies to every
  selected row, with the selection count as its heading.
- Tooltips: `Tip` inside an `icon-btn`.
- Icons: `packages/shared/src/icons/`, one file per icon re-exported from its `index.ts`, drawn in the shared
  `Icon` frame (20px viewBox, stroke 1.5, round caps and joins, no fill); pill state shapes use
  `Shape`. Add a new icon there; a new icon next to the select-all or scan icons should
  look like it was drawn by the same hand (same corner radius, same weight).
- Pills, progress, rows, tiles: the components in `components/`.
- Loading bars: `SkeletonBar` (`components/Skeleton.tsx`, styled by `Skeleton.css`). A page's loading
  state keeps its real layout and puts one `SkeletonBar` per value or line; it does not add its own grey bar.
- Quality profile editor, custom format editor, editor row, size row and settings card: `ProfileModal`, `ProfileSizeRow`, `FormatModal`, `FormRow`, `SizeRow`, `SettingsCard` (`components/`), used by Acquisition.
- Form page sections: `FormSection` (`components/FormSection.tsx`), a title and a short line beside the content; Settings
  draws the same layout with its own `set-block` rules.
- Drawers and confirmations: `Drawer` (`variant="modal"` makes it a wide centred dialog; `footer` pins buttons under the body), `ConfirmDialog` (page- or drawer-level; `tone="danger"` for a destructive confirm).
- A list page's root takes `list-page`; its shared rules (states, banner, drawer facts and
  stats, pills, progress cells) live in `components/ListPage.css`, so a new page imports
  nothing from `Libraries.css`.
- Tables: pass `className="dt-flat"` to `DataTable` for the flat table with hairline rows and
  the card list at 1320px and below; page-specific cell rules go in the page's own CSS.
- Phone rows: `DataTable` takes `onRowLongPress` (press and hold reports a row), `selecting` (the page is
  in select mode) and `plainClickOpens` (a click opens the row at any width unless select mode is on,
  when it toggles). Select mode is page state, entered by a long press or the toolbar's select-mode
  button and left by the close/× control or Escape, so deselecting the last row does not leave it.
  Library cards stack their count and state below the name and path on a phone. The
  `ToolGroup float` selection actions sit above the bottom navigation.
- Browse (`apps/app/src/libraries/`): `AppShell` is the client frame (Back to app, Search, Browse with its
  library tree in `ShellItem.sub`, wide side rail only). A fold is `FoldToggle`, a state word is `Pill`, a row of
  recent titles is `PosterStrip` (use `focusable` for keyboard navigation), and `PosterArt` is the shared
  tile frame also used by Home. A per-browser setting (view, folds, pins) is `useStored`.
- A one-time tip on an element: `Spotlight` (`components/Spotlight.tsx`). It takes a stable `target` finder, a title and a
  body, and calls `onClose` (`mark` also gives the target the keyboard-focus outline); keep the "seen" flag in the caller (see `home/SlashTip.tsx`).
- Hooks: `useRowSelection` (click, shift range, prune on filter), `useNow` (a ticking clock), `useMagnifier`
  (the scrub lens for any bar of items, see above).

## Tokens, not values

Colours, radii, font sizes, glass recipes and the control height come from
`packages/shared/src/tokens/kow.css` and the material roles in `MATERIALS.md`. No raw hex colours, no new radii, no
new font sizes, and no fill or blur of your own: name a material role and let the recipe paint it.
If a page needs a value that is not a token, add the token and document it in `TOKENS.md`.

## Behaviour that must match

- Phone (≤860px): the table becomes cards, the toolbar's tools join the title row, tooltips
  and dividers are gone, every label stays in the accessible name.
- Wide (≥1321px): columns can outgrow the table, which scrolls sideways inside itself.
- Menus open in a portal and flip upward near the bottom edge.
- Keyboard: toolbar buttons, menus (arrows, Home, End, Escape) and rows all work.
- Every icon-only control has an accessible name.

## The Lounge widget

`LoungeWidget` sits in the Shell `actions` slot (and the Home top bar). Not in a room it lists rooms (a locked room asks for
its code in place), takes a code, and says "Start a room from a title's page." On a phone the panel is a bottom sheet
(`Drawer variant="bottom"`): each view hands its title, Back and Settings to the sheet's header (`SheetHeadContext`).
Tests: `LoungeWidget.test.tsx`.

In a room the header button grows into a pill (the same button; it opens the panel). It holds the round still (the
episode still, else the show's backdrop or poster), the status (three moving bars while playing, a pause mark otherwise,
nothing with no title), the short title (`SPY x FAMILY · S1 E4`, or the room name with no title) and up to two avatars,
then "+N" (an amber ring on Can't play or Being waited for). It is at most 300px wide. Longer text scrolls slowly to its end
and back with faded edges; under reduced motion it is cut with an ellipsis and the full text is the tooltip. A phone
shows the still and the status only. The full player keeps the plain icon button.

When the room starts a title that this device does not show, a join notice drops down from the pill: "<host> started
<Title>", Join and Not now (`LoungeBridge`). The pill then has an amber edge, the same text and a Join button, until the
person joins or the title changes. The player opens or switches by itself only for the host or acting host, for a device
that already shows the room's player, and for the first title after a join or a resume.

The panel in a room has no header. A Now Playing card comes first: the still, "Now playing · Paused", the show,
"S1 · E4 · <episode title>", a progress bar with the time played and the time left, and Open player (the whole card
opens it). With no title: an empty frame, "No title yet", and "<host> picks what to watch." (the host reads "Play any
title to watch it here."), with "<name> stopped the video" after a stop. Then the members (a status dot on the avatar:
green in sync, grey idle or offline, amber for attention; the mark on the right). For the host and the acting host
each member they may act on is one button that opens a menu: Make host (the host), Make acting host (the acting host,
not for the host) and Remove from room (danger colour, asks first; the acting host cannot remove the host). Other
people's rows do nothing. Then an icon row: Invite on the left,
Leave and End room (host only, in the danger colour) on the right. Settings (the shared `SlidersIcon`, as every settings
button) is an icon at the top right of the card for the host and acting host. Room settings is a grouped list
(`SettingGroup`, `SettingValueRow`, `SettingSwitchRow`, `SettingStepperRow` in shared): Room (the name), Playback (Who
controls playback, When someone stalls, Play the next episode), Joining (Who can join, Member limit as a stepper, 2 to
16) and Waiting (Wait for slow members: 3, 5, 10, 20 or 30 s), each group with a one-line footer that says what the
choice does. No Members section. Every icon button has a tooltip and an accessible name. Invite holds "Copy invite link" (the
absolute `#/lounge/<code>` address), the code with its own copy button, and, for the host or acting host, the people to
invite. There are no playback buttons in the panel.

In the player (`PlayerLounge.tsx`): a member strip in the head (four faces, "+N", a dot for a mark), short notices, one prompt at a
time (share, join, then drift; the drift prompt counts down from 5 s and answers sync), a waiting screen that names who the room waits
for ("Resume now" for the host), and play, skip and seek off for guests when control is host-only. A room is started only
from the Lounge drawer or dropdown and the Lounge Rooms page ("Start a Lounge Room": a name, then create). It starts with
no title; the host's next Play sets it (`useRoomPlay`, `set_item`). A title page has no Lounge action. `#/lounge/:code`
previews a room and joins on one tap (`JoinPage`). The first title after a join (a code, an invite link, a room
in the list) opens by itself; a room entered by itself never opens one. Invite lists people from `/lounges/{id}/invitable` (no access is marked; sharing asks first). A member of a room is
in it: when the page loads or the user signs in and `/lounges/current` names a room, the page enters it by itself
(`LoungeRoot`), connected as not watching, with no Resume step. Such a room drives no player and opens none: the join
notice asks, and a player already open stays the person's own until they join (Join, Open player, or a Play of the
room's title). After Leave or End the page does not enter that room again by itself. Notices name who paused, resumed or skipped (`changed_by`), and stay silent for your own change. The library edit drawer has the switch "Allow sharing in Lounge Rooms" (`lounge_sharing`, sent only when changed).

## Phone layout (760px and below)

At 760px and below every client page has the phone chrome (`apps/app/src/phone/PhoneChrome.tsx`). Desktop does not
change. The admin portal keeps its own frame.

- **Top bar** (`PhoneTopBar`, the `bar` role): flush with the top edge, `--phone-bar-h` tall plus the top safe area. Left:
  the kownip mark (it opens Home), or Back on a title, a library and Lounge Rooms. Middle: a search field. Right: the
  Lounge button (`LoungeWidget`). It hides when the page scrolls down and comes back when it scrolls up; it stays while
  something in it has focus. Off the Search page the field is a button that opens Search with the field focused. On
  the Search page it is the live field (`?q=`) and the page hides its own field. Focus opens it to the full width; the
  mark and the Lounge button step aside. One X at its right end clears the text ("Clear search", the focus stays),
  or, when the field is empty, closes search and goes back ("Close search").
- **Tab bar** (`PhoneTabs`): Home (`#/`), Library (`library/*`), More (`more` and `preferences/*`). It is the settings
  pages' phone tab bar: the markup and CSS of the Shell's phone side rail (`Shell.css`, the `.ph-rail` box). The page
  keeps `--phone-tabs-h` (plus the bottom safe area) free at the bottom. The mini player and toasts sit above it; the
  full player hides it.
- **Shell pages** (Library, Search, Shortcuts, Preferences) pass the chrome through `Shell`'s `phone` prop. The Shell then
  hides its own header and side rail at 760px and below. Home, a title, More and Lounge Rooms render
  `WindowPhoneChrome` through `TopBar`.
- **More** (`#/more`, phone only; wider screens go to Home): a profile card, then the preference pages, System (admins),
  Lounge Rooms (opens `#/lounge`), and Sign out last in the danger colour. The list, rows and card are the shared
  `MoreScreen`, `ProfileCard` and `MoreGroup` (`packages/shared/src/components/MoreList.tsx`). The admin portal's More
  uses them too.
- **Home hero** (`home/PhoneHero.tsx`): as tall as the smaller of 66% of the screen and 1.6 times its width, under
  the top bar. The backdrop runs 40% further down behind the first shelf and fades into the ground. One track holds the
  previous, the current and the next page, each complete (backdrop, clear art, facts, buttons); it follows the finger
  and slides as one piece, so nothing fades, mounts again or waits for data during a swipe or an auto-advance. Each page
  reads its own details (`home/heroReady.ts`): the title text and the buttons show at once, the backdrop, the clear art
  and the overview fill in where they are. The copy sits at the bottom left and takes at most 40% of the hero: the
  clear art in a box at most 60% of the width (280px) and 72px tall (`object-fit: contain`; the title text in the same
  box without it), the facts on one muted line, the overview in two lines (dropped on a short screen), then a compact
  Play or Resume (40px, as wide as its label) and the round Details and More actions, 8px apart. Pages change by
  swiping (`home/heroSwipe.ts`: a quarter of the width or a fast flick turns the page; a rubber band at the ends) and
  turn by themselves every 8 seconds on the same track (paused while a finger is down, off under reduced motion, where
  a turn is instant). A bar per page shows where you are. No arrows. A poster tap opens its title at once.
- **Title page as a sheet** (`title/TitleSheet.tsx`): `#/title/:id` is a near full-height bottom sheet (`Drawer
  variant="bottom" size="tall" head="float"`) over the page it was opened from. That page keeps rendering underneath
  (App.tsx renders the routes at the background location: the last page that was not a title in this visit), so
  closing finds it at its scroll position. A direct load or a reload has Home underneath. The sheet covers the top bar
  and the tab strip; its only chrome is a round X at the top left over the picture. It closes by the X, a swipe down
  from the top of the content, the backdrop, Escape and Back. A poster grows into the sheet's picture (a view
  transition; the sheet does not slide in as well) and shrinks back on close (the card takes the name in the same
  update). The backdrop's scroll effect follows the sheet's body (`scroll(nearest)`; the script fallback listens to
  the body). Behind the content a colour wash: the backdrop drawn small, blurred, scaled up and dimmed, fixed to the
  sheet; the sharp picture fades into it with a mask over its lower part. Inside, no hero: a header (the picture, the
  clear art, facts, the Play row and the labelled actions, the overview cut to three lines), then the season chips and
  the episodes. An episode opens a tall bottom sheet (`EpisodeSheet`) over it, with every action of the wide screen's
  episode menu (`episodeMenu`). A host's Play still goes through `useRoomPlay`.
- **Labelled actions** (`title/LabelledActions.tsx`, the title header and the episode sheet): the Play row (Play or
  Resume across the width; for Resume a round Play from beginning beside it, as tall), then round 44px actions in equal
  columns, each with a short muted label under it (Watchlist, Watched, Subtitles, Audio, More). 16px above the Play
  row and above the icon row, 6px between an icon and its label, 24px under the icon row.
- **Library tab**: the libraries as a grouped list (the servers first when there are several). A library page has a
  three-column poster grid and one Sort and filter chip that opens a bottom sheet.
- **Bottom sheets**: `Drawer variant="bottom"` (`size="tall"` opens under the top safe area). A grab bar, then a header
  with the X (or `back`) on the left, the title in the middle and `actions` on the right (`head="float"`: no grab bar
  and no header row, only a round X over the content). Drag down by the grab bar, the header or the body at its top:
  past 30% of the height or a fast flick closes it, otherwise it springs back. Only a tap that starts and ends on the
  backdrop closes it (a drag does not). Focus goes back to the opener without a scroll.
- **Empty states**: the shared `EmptyState` (centred muted text, an optional icon above and action below). At phone
  width it fills the free height under the content above it, down to the tab strip, and centres the message there
  with no scroll. Admin lists and the client's Home and Library use it (the admin keeps its wide-screen looks through
  the `empty`, `live-none` and `acq-empty` classes).
- **Lounge Rooms** (`#/lounge`): the page form of the Lounge panel, built from the same pieces in `LoungeViews.tsx`.
- **Player at phone width**: the Lounge button opens the same bottom sheet as elsewhere, over the player. The cast
  button (AirPlay on Safari, else Cast) sits at the top right on the row of Back and the title, only when a screen is
  found, and shows and hides with the other controls; the bottom row does not have it. Full screen uses the element
  Fullscreen API where it exists; on an iPhone (no such API) it opens Safari's own video player
  (`webkitEnterFullscreen`), which shows the stream's WebVTT track while kow's own subtitle layer is hidden (no reload).
- On a touch screen a tap on the player's picture shows or hides its controls; it does not play or pause.
- On a phone or touch tablet the keyboard help button is not drawn.
- **Search page**: no List/Cards switch (always the list, the saved choice stays for wide screens), compact rows, and
  Advanced as a gear at the end of the heading row that opens a bottom sheet (a dot while a filter is set).
- **Admin portal at phone width**: the header is the shared `PhoneTopBar` (`packages/shared/src/shell/PhoneTopBar.tsx`,
  through `Shell`'s `phoneBar` prop): the mark goes back to the app, the field opens the app's Search, and the right slot
  is the Downloads button (the download queue in a bottom sheet, with Remove and See all). The client fills the slot
  with the Lounge button through `PhoneBarActions`. The tab bar is Dashboard and More; a page opened from More becomes a
  middle tab until the portal is left. More is the shared More list built from `NAV_GROUPS`.
- **Admin page headers at phone width**: header controls sit on the title row at the right; the section's settings
  button (`SectionGear`, the same `SlidersIcon` as the wide Settings button) is last. A section's other pages are one
  selector under the description (`SectionNav`), from `SECTION_PAGES` in `navItems.ts`, where `settings: true` marks
  the settings view. Every tab strip given `phoneMenu` (`Tabs`) becomes a selector (a bottom sheet for more than six).
  A page's lead is `PageLead`: the full description on a wide screen, the one-sentence `summary` from `PAGE_LEADS` on a
  phone. On Settings the "Saved" stamp sits on the setting's title row at the right.
- **Header actions** (`HeaderActions`, admin components): up to three show as icon buttons; with more, the two most
  used (the first two given) stay and the rest go into a "More actions" menu; the settings button is always last.
  No page has more than three yet.

## Checking a page

1. Tests next to the page (`*.test.tsx`): toolbar order and dividers, selection and bulk
   actions, row menu, empty, loading and error states. `Libraries.test.tsx` is the template.
2. `npm run typecheck`, `npm run lint`, `npm test`.
3. Look at it in a browser at desktop width (about 1400px) and phone width (390px): no
   clipped menus, no overflow, the action column over the page, the phone header on one row.
