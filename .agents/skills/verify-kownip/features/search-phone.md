# Search at phone width

At 760 px and below, kow has a top bar instead of the Home pane. On Home it has a `Search` button; on the search
page it holds the only search field. Advanced search is a bottom sheet that a gear button opens, and the results are
always a list.

## Sub-features

- `phone-field` the top bar `Search` button on Home opens the search page with the cursor in its field.
- `phone-query` Enter in the field searches. The query goes into the address (`?q=`).
- `phone-clear` `Clear search` empties the field and the query. `Close search` goes back in the app's history.
- `phone-advanced` the gear (`Advanced search`) opens a bottom sheet with Type, Library and Year. A dot on the gear
  shows when a filter is set.
- `phone-list` results show as a list even when the cards view is saved.

## How to get to it (user POV)

- The top bar `Search` button on any page with the phone chrome (Home, a title, Library, Preferences).

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`. The series `Frieren: Beyond Journey's End` is in `Anime`.
- Acquisition is on, as on every run from `launch`: the Advanced sheet shows the Year field only then
  (`kow/apps/app/src/search/SearchPages.tsx`). A `launch --fresh` run has it off and fails at the Year check.

Run: `drive search-phone --phone` (390x844, touch). `journeys/search-phone.mjs` does these steps:

- **Field.** Go to `app('/')`. Choose the top bar button `Search`. The URL becomes `#/search` and the field has
  focus.
- **Query.** Fill `Frieren` and press Enter. The URL has `q=Frieren`. Region `In your library` (exact name) lists the series.
- **Advanced.** Choose button `Advanced search`. A dialog `Advanced search` (bottom sheet) shows Type, Library and
  Year. Tick `Movies`: the gear shows its dot and the series is filtered out.
- **List.** Set `localStorage` `kow.search.view` to `"cards"` and reload. Results still show as a list.
- **Clear.** Choose `Clear search`, then `Close search`.
- **Proof.** Screenshots at 390 px of the query, the sheet and the list.

## Gotchas

- The phone layout starts at 760 px. `drive --phone` uses 390x844 with `isMobile` and touch.
- The search page's own field is hidden at phone width. The only searchbox there is the top bar's.
- The `/` tip lights the whole field on a phone, which has no `/` key.
- A region name matches as a substring: `In your library` also matches `Not in your library`. Use `exact: true`.
