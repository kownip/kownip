# TMDB fixtures

Hand-written from memory, not captured from the live API. The TV fixtures
(`tv_search.json`, `tv.json`, `tv_season.json`) and the `still_sizes` entry in
`configuration.json` are verification debt: task V.1 in `docs/PLAN.md` diffs
them against real responses before they are trusted.

The shape follows the documented TMDB v3 responses; field names and nesting
may drift from the current live API.
