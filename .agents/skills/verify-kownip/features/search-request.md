# A title no library has: the request card

When search finds a film or series that no library holds, the user can open a card with its art, facts, overview,
seasons, cast and links. From there they can request it with all defaults (Quick request) or choose the options
(Request…). `#/discover/<id>` is a link to the card.

## Sub-features

- `req-card` a "Not in your library" result opens a dialog with the title, the facts, the overview and the state
  "Not in your library. Not requested.". The header's search opens the same dialog, and the page stays.
- `req-details` the dialog then shows the backdrop, the cast, the crew and, for a series, the seasons. When the
  provider does not answer it shows "More details could not be loaded." and the rest stays.
- `req-quick` Quick request creates a request. The state changes to the request state, and the request shows
  under the user's requests.
- `req-options` Request… opens the Request dialog ("Request series" or "Request movie": seasons for a series, quality
  profile, library, tags). More options opens a second view (download client, folder name and the rest). Done goes back.
  Cancel closes the dialog.
- `req-owned` a result that a library already holds shows "In your library." and an Open link.
- `req-discover` `#/discover/<id>` opens the card over the search page. Closing it shows the search page.

## How to get to it (user POV)

- Choose a result under "Not in your library" on the search page (list or cards).
- Choose such a title in the header's search.
- Open a `#/discover/<id>` link.

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`, and a TMDB key is present.
- A query whose online answer holds a title with `discovery: true`. On 2026-12-09, `Frieren` gave the movie
  `Young Ones Are Even Cold in the Summer`. Take the title from the saved online answer, not from this file.

No journey yet. Write `journeys/search-request.mjs` with these steps:

- **Card.** Go to `app('/search?q=Frieren')`. Wait for the online answer and take the first item with
  `discovery: true`. In region `Not in your library` choose the button whose name starts with its title. A dialog
  with that title shows, with the status `Not in your library. Not requested.` and the buttons `Request…` and
  `Quick request`.
- **Options.** Choose `Request…`. The Request dialog shows (`Request movie` or `Request series`). Choose `More options`:
  the dialog's name is now `More options`. Choose `Done`, then `Cancel`: the card comes back and nothing is
  requested (`GET /api/v1/requests` as this user does not list the title).
- **Quick.** Open the card again and choose `Quick request`. The button shows `Requesting…`, then the status
  shows the request state. Save the answer of `POST /api/v1/requests` and then of `GET /api/v1/requests` (the user's requests, which list the title).
- **Discover.** Go to `app('/discover/<id>')` with the same id. The dialog shows the request state, not the buttons.
  Choose `Close`: the page is `#/search`.
- **Proof.** The card before and after the request, the card from its link, and the two JSON answers.

## Gotchas

- This feature writes a request. It goes to the copy only, and with no indexers and download clients nothing is
  searched or downloaded. Never drive it on the developer's servers.
- Online results depend on TMDB and change over time. Pick the title at run time.
- One request per title and user: a second run in the same `launch` finds it already requested. Run
  `stop` and `launch` for a clean state.
- The routes come from `kow/apps/app/src/search/requests.ts` (`loadMyRequests`, `createRequest`). The shape of a request's state text is in `requestStateText` there.
