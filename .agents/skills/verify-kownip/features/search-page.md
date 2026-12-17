# Search page

The search page (`#/search`) searches the user's libraries and the online metadata providers together. It shows
the results in sections: "In your library", "Not in your library", and "Libraries and settings". Filters narrow
the search, and the results show as a list or as cards.

## Sub-features

- `page-query` a query from the field and the Search button goes into the address (`?q=`) and lists library matches
  with the library name ("In Anime").
- `page-online` the providers answer under "Not in your library": results, "Nothing found.", or an error in words.
- `page-kind` Advanced, Type: ticked types filter both sections and write `kind=` to the address.
- `page-kind-offline` with only Episodes or Libraries ticked, the online search is off and no online result shows.
- `page-library` Advanced, Library: only that library's titles, and no online search.
- `page-year` Advanced, Year: filters the online results only.
- `page-view` "Show results as" List or Cards (desktop only, saved in `kow.search.view`).
- `page-open` a film or series a library holds opens its details dialog (`In your library.`); the dialog's Open link
  opens the title page. A title no library holds opens the same dialog with the request buttons (search-request.md).
  An episode, a library or a setting still opens its page at once.
- `page-miss` a query with no match shows "No library has a match.".
- `page-more` "Show more" loads the next 20 library results.

## How to get to it (user POV)

- The Search item of the side rail on Browse, Library and Search pages.
- "See all results for “…”", Enter on an empty field, or the round search button in the Home search pane.
- A link or a typed address `#/search?q=<words>`.
- At phone width, the top bar field (search-phone.md).

## Driving it with verify-kownip

Preconditions:

- `doctor` is all `ok`.
- The series `Frieren: Beyond Journey's End` is in `Anime`, and `Silver Screen` holds no Frieren title.
- A TMDB key for `page-online`. Without one, the step must show the provider error and the run says "online not
  verified".
- Acquisition is on (`launch` turns it on). With it off, the Year field, "Not in your library" and the online
  search do not show.

Run `node --no-warnings $V drive search-page`. The steps:

- **Query.** Go to `app('/search')`. Heading `Search` and a hint that starts `Type a title, library or setting.` show. Fill
  the searchbox `Search` in the `search` landmark with `Frieren`, choose button `Search`. The URL ends
  `#/search?q=Frieren`. The region `In your library` has a button whose name starts with the series title and that
  contains `In Anime` (`page-query.search.json`).
- **Online.** The answer of `/api/v1/search/online?q=Frieren` is saved with its status
  (`page-online.search-online.json`). `Searching online…` goes away. On 200, region `Not in your library` shows a
  result or `Nothing found.`. On an error, it shows an alert.
- **Type.** Choose `Advanced`. In region `Advanced search` tick `Movies`. The URL has `kind=movie` and
  `In your library` shows `No library has a match.`. Untick it: the series comes back.
- **Type, online off.** Tick only `Episodes`. The URL has `kind=episode`. `In your library` shows the episode
  `Frieren the Slayer` and not the series, and region `Not in your library` does not show. Untick it.
- **View.** In radiogroup `Show results as` choose `Cards`. The series shows as a poster button in `In your library`
  (films and series are buttons that open the dialog; other kinds are links).
  Choose `List`: the button comes back.
- **Open.** Choose the series. Dialog `<series>` opens; its status reads `In your library.` (`page-open.dialog`).
  Choose its link `Open`: the URL is `#/title/<id>` and the page shows its title.
- **Miss.** Go to `app('/search?q=qzxvykw')`. `In your library` shows `No library has a match.`.
- **Library.** Go to `app('/search?q=Frieren')`, choose `Advanced`, choose `Silver Screen` in combobox `Library`.
  The URL has `library=`. `In your library` must show `No library has a match.`, and region
  `Not in your library` must not show.
- **Proof.** `page-online.png`, `page-kind.png`, `page-kind-offline.png`, `page-view.cards.png`, `page-miss.png` and the two JSON files.
  `PASS` in `steps.log` when the app is right.

Not in the journey yet: `page-year`, `page-more` (needs more than 20 matches), the `Libraries and settings`
section, and the "No title matched … Showing results for …" status.

## Gotchas

- 2026-12-17: since `8340a2bc` (2026-12-15) a held film or series opens the details dialog, not the title page, and in
  Cards it is a button, not a link. The journey expected the old behaviour; it was changed to match.

- **Fixed bug (2026-12-09), `page-library` and `page-kind-offline`.** A filter that turns the online search off left the
  cached online answer on the page, because the online query's key does not hold the library, and with only Episodes
  ticked it is the key of the unfiltered search. The fix (`4ff277f1`, merged as `eead7748`) reads the online answer only when the
  search asks the providers. If either step fails again, that bug is back.
- Two results can be in the same library (the series and an episode). Scope `In Anime` to the series' own button.
- A library match can also come back from the online search. The page merges both lists, so do not count buttons.
- The phone layout has no `Advanced` button and no view choice. Use search-phone.md there.
- The cards view is saved in `localStorage` (`kow.search.view`). A new context starts with the list.
