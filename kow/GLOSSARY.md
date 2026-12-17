# Glossary: product terms

The words the client app, moss's API and the docs use for the same things. Use these in UI copy, API names, docs
and agent briefs. If a term here is wrong or missing, change it here first.

Status: **decided** (use it), **provisional** (use it, expect a revisit), **reserved** (not built; the word is held for
that meaning), **open** (needs a decision). Decisions below were made in the Home page design brainstorm, 2026-11-02.

## Content

| Term | Meaning | Status |
|---|---|---|
| **Title** | One movie or one series. What a poster represents. An episode is not a title. | decided |
| **Library** | A storage-level group of titles the admin sets up (path, scanner, cluster). An admin and storage concept. Viewers browse through personal shortcuts more than libraries. | decided |
| **Personal library** | A library flagged `personal` (home videos and similar). Listed under "Personal" in the Browse menu, kept out of the entertainment shelves, shown on Home only as a quiet "new clips" line. Visible only to people with access. | decided |
| **Cluster** | Where a library or title physically lives (for example `attic`, `basement`). Shown to viewers as availability context. | provisional: confirm against moss's definition when the front page is built |
| **Tag** | A label on a title, from provider metadata (genre, country, language, rating, theme) or added by an admin. Many per title. Internal and admin vocabulary only; **not** shown to viewers as "tags". | decided |

## Navigation and browsing

In keyboard shortcut descriptions, **modifier** means Option (⌥) on Mac and Alt on Windows and other platforms.
This refers to the Alt/Option key, not Command or Control.

| Term | Meaning | Status |
|---|---|---|
| **Setting preview (`SettingPreview`)** | The eye button beside a setting that demonstrates its effect. | decided |
| **Keyboard tip / keypress tip** | Contextual shortcut guidance that appears beside the question-mark button at the bottom right. Each tip is remembered in the browser; the General preference controls keyboard tips across the user’s devices. Clicking a tip opens that preference. | decided |
| **Home** | The landing page after sign-in: continue watching, new, shelves. | decided |
| **Browse** | The nav menu that lists the user's **pinned libraries**, with "Show all" at the bottom for the rest. Replaces the old "Libraries" label. | decided |
| **Pinned library** | A library the user chose to show in the Browse menu. Per user, stored in moss. | decided |
| **Personal shortcut** | A saved, pinnable page filled by filters ("Anime", "Asian dramas", "Kids"). Per user, stored in moss. Created and managed in Settings, never from the nav bar. Shown in the UI as "Shortcuts" (the row beside the icon) or "Personal shortcuts" (the icon's tooltip). Tried "hub" and "smart feed" first; settled 2026-11-02. | decided |
| **Pinned shortcut** | A personal shortcut shown in the nav bar, at most five. Per user, stored in moss. | decided |
| **Filter** | One rule of a personal shortcut (a kind, a tag, later a library or year). A shortcut's titles are those matching all of its filters. In the UI, a filter is a chip. | decided |
| **Collection** | An admin-made, named, hand-picked and ordered group of titles, shown as a horizontally scrolling row on Home ("IMDb's top shows"). Only admins edit it. Which collections a user sees can differ per user, so Homes differ. Not rule-based; do not reuse the shortcut shape. A shortcut page may contain collections as rows. | decided; moss plan 14.4 |
| **Search page** | `#/search`: the full search, with an Advanced panel (type, library, year) and an online option. Opened by the search icon button, or Enter on an empty search, in the Home search pane. Its online option is the only place moss queries metadata servers live. Requests start there. | decided; moss plan 14.5 |
| **Search online** | The Titles section's last line item ("See all results for…") now opens the search page; ticking **Search online instead** there is what asks the metadata providers. | decided |
| **Search** | One list of titles, libraries and settings with filter chips (All, Titles, Libraries, My requests, Settings). It also offers requests. | decided |
| **My list** | The user's own saved titles to watch later. | provisional |

## Shells (page frames)

One shared layout, `Shell` (`packages/shared/src/shell/Shell.tsx`), draws the left side rail and the content beside it. Each
area wraps it in its own shell that supplies the nav items. Use these names in code, docs and briefs.

| Term | Meaning | Status |
|---|---|---|
| **Shell** | The shared left-rail layout (`Shell`). Never used bare by a page: a page sits in one of the shells below. | decided |
| **App shell** | The client's frame: Back to app, Search, then Browse with its libraries underneath. `apps/app/src/AppShell.tsx`. The library pages use it. | decided |
| **Preferences shell** | The frame of the user's preferences: Back to app, Administration (admins only), then the preference sections. `apps/app/src/preferences/PreferencesShell.tsx`. | decided |
| **Admin shell** | The admin portal's frame: Back to Preferences, then the admin nav groups. `apps/app/src/admin/components/AdminShell.tsx`. | decided |

Home, the title page and the search pages use none of these: they sit under the Home **top bar** (`TopBar`).

## Loading states

| Term | Meaning | Status |
|---|---|---|
| **Page skeleton** | Anonymous placeholder shapes for the page layout before its content is known. | decided |
| **Component loading state** | A real component, such as a hero, row or card, shown while some of its content or actions are still loading. Available content can appear alongside placeholders. | decided |
| **Loaded state** | The component has received its available content. | decided |
| **Error state** | Loading and automatic retries have failed; the affected component can offer a retry control. | decided |

## Requests and status

| Term | Meaning | Status |
|---|---|---|
| **Request** | Asking for a title that is not in any library. Started from the online search page (reached through search), never from a separate Requests page or a card on Home. | decided |
| **Request states** | Requested (queued) → Searching → Downloading (with percent) → Preparing → in library. Or **No source found** (failed, retries). | decided |
| **In library / Offline** | A title that exists is *in library*. If its cluster is not reachable it is *offline*: shown, not playable, with "Tell me when it is back". | decided |
| **Quick actions** | The `⋯` menu on a search result; contents depend on the title's state. | decided |

## Together and activity

| Term | Meaning | Status |
|---|---|---|
| **Watch Together** | The feature: people watch one title in sync (`#/watch-together`). Short label, as on the phone tab bar: "Rooms". | decided |
| **Room** | One Watch Together session ("Join a room", "Start a room"). Where "room" alone is unclear (admin pages, logs, API errors): "Watch Together room". | decided |
| **Activity** | Reserved for a stream of what people did (friends' progress, finished titles). | reserved |
| **Notifications** | Reserved for alerts such as "your request is ready". | reserved |
| **Continue watching** | Titles the user started and has not finished. | decided |

## Words we decided against

| Word | Why not |
|---|---|
| **Feed** | Reads as a chronological or social stream, and may collide with a future Activity stream. |
| **Views** | Too vague. It was the working name for personal shortcuts. |
| **Tags** (in viewer UI) | Internal data vocabulary. Viewers see filters and shortcuts. |
| **Collections** (for shortcuts) | Held for hand-picked rows. |
| **Libraries** (as the nav label) | Replaced by Browse, because the menu shows only pinned libraries. |
| **Channels, Stations, Streams, Shelves, Lanes, Categories** | Considered and passed over; see the brainstorm. Streams also means playback streams. |

## Where these live in the API (moss)

Per-user and stored in moss: pinned libraries, personal shortcuts and pinned shortcuts, "My list", watch progress. See `docs/backlog.md` at the repo root
(Phase 14 leftovers). Tags and the `personal` library flag are title and library data in moss.
