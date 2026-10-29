# TMDB fixtures

Hand-written, trimmed to the fields the client reads. Verified against the live
TMDB v3 API on 2026-10-29 (task V.1): every field the parser relies on has the
same name, nesting and type in real responses, and the parser maps the full live
bodies (movie 603, tv 1399, season 1, both searches, configuration) correctly.

Known, harmless differences from live: real responses carry many more fields
(logos, crew, guest_stars, genre_ids, ...); backdrops have a null `iso_639_1`
(the client reads it as `*string`); `tv.episode_run_time` is now an empty array.
