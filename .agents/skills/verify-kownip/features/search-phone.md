# Search at phone width

At 760 px and below, kow has a top bar with a search field instead of the Home pane. On the search page, that
field is the only search field. Advanced search is a bottom sheet that a gear button opens, and the results are
always a list.

## Sub-features

- `phone-field` the top bar field on Home opens the search page with the cursor in its field.
- `phone-query` Enter in the field searches. The query goes into the address (`?q=`).
- `phone-clear` the clear button empties the field, and a second press closes the search.
- `phone-advanced` the gear (`Advanced search`) opens a bottom sheet with Type, Library and Year. A dot on the gear
  shows when a filter is set.
- `phone-list` results show as a list even when the cards view is saved.

## How to get to it (user POV)

- The top bar field on any page with the phone chrome (Home, a title, Library, Search, Preferences).

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`. The series `Frieren: Beyond Journey's End` is in `Anime`.

No journey yet. Write `journeys/search-phone.mjs`, and run it with `drive search-phone --phone` (390x844, touch):

- **Field.** Go to `app('/')`. Choose the top bar searchbox `Search`. The URL becomes `#/search` and the field has
  focus.
- **Query.** Fill `Frieren` and press Enter. The URL has `q=Frieren`. Region `In your library` lists the series.
- **Advanced.** Choose button `Advanced search`. A dialog `Advanced search` (bottom sheet) shows Type, Library and
  Year. Tick `Movies`: the gear shows its dot and the series is filtered out.
- **List.** Set `localStorage` `kow.search.view` to `"cards"` and reload. Results still show as a list.
- **Clear.** Choose `Clear search`, then `Close search`.
- **Proof.** Screenshots at 390 px of the query, the sheet and the list.

## Gotchas

- The phone layout starts at 760 px. `drive --phone` uses 390x844 with `isMobile` and touch.
- The search page's own field is hidden at phone width. The only searchbox there is the top bar's.
- The `/` tip lights the whole field on a phone, which has no `/` key.
- The Library filter has the same bug at phone width as on desktop (search-page.md, Gotchas).
