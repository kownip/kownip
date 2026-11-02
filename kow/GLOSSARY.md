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

| Term | Meaning | Status |
|---|---|---|
| **Home** | The landing page after sign-in: continue watching, new, shelves. | decided |
| **Browse** | The nav menu that lists the user's **pinned libraries**, with "Show all" at the bottom for the rest. Replaces the old "Libraries" label. | decided |
| **Pinned library** | A library the user chose to show in the Browse menu. Per user, stored in moss. | decided |
| **Personal shortcut** | A saved, pinnable page filled by filters ("Anime", "Asian dramas", "Kids"). Per user, stored in moss. Created and managed in Settings, never from the nav bar. Shown in the UI as "Shortcuts" (the row beside the icon) or "Personal shortcuts" (the icon's tooltip). Tried "hub" and "smart feed" first; settled 2026-11-02. | decided |
| **Pinned shortcut** | A personal shortcut shown in the nav bar, at most five. Per user, stored in moss. | decided |
| **Filter** | One rule of a personal shortcut (a kind, a tag, later a library or year). A shortcut's titles are those matching all of its filters. In the UI, a filter is a chip. | decided |
| **Collection** | An admin-made, named, hand-picked and ordered group of titles, shown as a horizontally scrolling row on Home ("IMDb's top shows"). Only admins edit it. Which collections a user sees can differ per user, so Homes differ. Not rule-based; do not reuse the shortcut shape. A shortcut page may contain collections as rows. | decided; moss plan 14.4 |
| **Search online** | The last line item of the Titles section when no exact match exists. Opens the online search page (advanced options), the only place moss queries metadata servers live. Requests start there. | decided; moss plan 14.5 |
| **Search** | One list of titles, libraries and settings with filter chips (All, Titles, Libraries, My requests, Settings). It also offers requests. | decided |
| **My list** | The user's own saved titles to watch later. | provisional |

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
| **Watch party** | A shared viewing session (nav icon, "Join Mika", "Start a watch party"). | provisional |
| **Watch together** | The action on a title that starts a watch party. Same feature, verb form. | open: one name for both, or keep noun and verb |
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

Per-user and stored in moss: pinned libraries, personal shortcuts and pinned shortcuts, "My list", watch progress. See `moss/docs/PLAN.md`
Phase 14. Tags and the `personal` library flag are title and library data in moss.
