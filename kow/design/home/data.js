/* Sample data for the client Home prototypes. Titles, libraries and watch progress follow moss's
   shapes (Title / MovieListItem / SeriesListItem / ContinueItem in api/moss-openapi.yaml). Everything
   under `needs` is NOT in moss today: it is what the Home design asks moss for. The prototypes outline
   those fields when "Show data gaps" is on. All titles and art are invented placeholders.
   Counts are computed from the rows, never typed in, so they reconcile. */
window.KOW_HOME = (() => {
  // pinned: per user, needs moss (pinned libraries show in the Browse menu; the rest sit behind "Show all").
  const libraries = [
    { id: 'movies', name: 'Movies', short: 'Movies', kind: 'movies', cluster: 'attic', pinned: true },
    { id: 'tv', name: 'TV shows', short: 'TV', kind: 'series', cluster: 'attic', pinned: true },
    { id: 'anime', name: 'Anime', short: 'Anime', kind: 'series', cluster: 'basement', pinned: true },
    { id: 'docs', name: 'Documentaries', short: 'Docs', kind: 'movies', cluster: 'basement', pinned: false },
    { id: 'home', name: 'Home videos', short: 'Home videos', kind: 'movies', cluster: 'attic', personal: true, pinned: false },
  ]
  // media: needs moss to expose the probed tracks at title level (today: per file, getMovie).
  const M = (v, a, s, o = {}) => ({ video: v, audio: a, subs: s, container: o.c || 'MKV', size_gb: o.gb || 12.4, direct: o.direct !== false, why: o.why || '' })
  const T = (o) => Object.assign({ playable: true, added: 30, hue: 150, variant: 0, genres: [], cluster: 'attic', status: 'available' }, o)
  const titles = [
    T({ id: 't1', kind: 'series', lib: 'tv', title: 'Ashfall Tapes', year: 2024, rating: 'TV-MA', genres: ['Drama', 'Mystery'], hue: 18, variant: 0, added: 2,
       seasons: 3, overview: 'A radio engineer finds forty-year-old tapes in a flooded archive and starts to hear a town that was never mapped.',
       resume: { s: 2, e: 4, name: 'Dead Air', pos: 0.38, left_min: 38, duration_min: 61 },
       media: M('HEVC 2160p HDR10', ['TrueHD Atmos 7.1 EN', 'AC3 5.1 JA'], ['EN', 'JA', 'ES', 'FR'], { gb: 41.2 }) }),
    T({ id: 't2', kind: 'movie', lib: 'movies', title: 'Saltmarsh', year: 2023, runtime_s: 6780, rating: 'R', genres: ['Thriller'], hue: 190, variant: 2, added: 5,
       overview: 'Two surveyors cross a tidal flat to reach a lighthouse before the water does.',
       resume: { pos: 0.41, left_min: 67, duration_min: 113 },
       media: M('HEVC 2160p HDR10', ['DTS-HD MA 5.1 EN'], ['EN', 'ES'], { gb: 38.2 }) }),
    T({ id: 't3', kind: 'series', lib: 'anime', title: 'Moth & Lantern', year: 2022, rating: 'TV-14', genres: ['Fantasy', 'Slice of life'], hue: 275, variant: 1, added: 9, cluster: 'basement',
       seasons: 1, overview: 'A lamp-lighter and a moth who can talk keep the last road through a forest lit.',
       resume: { s: 1, e: 7, name: 'The Long Dark Mile', pos: 0.62, left_min: 9, duration_min: 24 },
       media: M('H.264 1080p', ['AAC 2.0 JA'], ['EN', 'JA'], { gb: 6.1, direct: false, why: 'HEVC audio track not supported here' }) }),
    T({ id: 't4', kind: 'series', lib: 'tv', title: 'Copper Line', year: 2021, rating: 'TV-14', genres: ['Drama'], hue: 32, variant: 3, added: 14,
       seasons: 4, overview: 'The last night-shift crew on a commuter railway, told one stop at a time.',
       resume: { s: 3, e: 2, name: 'Points Failure', pos: 0.12, left_min: 44, duration_min: 50 },
       media: M('H.264 1080p', ['AC3 5.1 EN'], ['EN', 'ES', 'DE'], { gb: 4.9 }) }),
    T({ id: 't5', kind: 'movie', lib: 'movies', title: 'Paper Lanterns', year: 2024, runtime_s: 6120, rating: 'PG-13', genres: ['Romance', 'Drama'], hue: 345, variant: 0, added: 1,
       overview: 'A lantern festival, one missed train, and a night to say the thing neither of them said in ten years.',
       media: M('HEVC 2160p Dolby Vision', ['Atmos 7.1 EN'], ['EN', 'FR', 'ES'], { gb: 33.5 }) }),
    T({ id: 't6', kind: 'movie', lib: 'movies', title: 'Northbound', year: 2022, runtime_s: 7920, rating: 'PG-13', genres: ['Adventure'], hue: 205, variant: 1, added: 3,
       overview: 'Three sisters drive a failing ferry company to the end of the road to save it.',
       media: M('HEVC 1080p', ['EAC3 5.1 EN'], ['EN'], { gb: 9.8 }) }),
    T({ id: 't7', kind: 'series', lib: 'tv', title: 'Nightshift Kitchen', year: 2025, rating: 'TV-PG', genres: ['Comedy'], hue: 48, variant: 2, added: 4,
       seasons: 1, overview: 'After midnight, the only open kitchen in the city feeds everyone who should be asleep.',
       media: M('H.264 1080p', ['AAC 5.1 EN'], ['EN', 'ES'], { gb: 7.2 }) }),
    T({ id: 't8', kind: 'movie', lib: 'movies', title: 'Kestrel', year: 2020, runtime_s: 5700, rating: 'R', genres: ['Action'], hue: 8, variant: 3, added: 20, playable: false, status: 'offline', cluster: 'basement',
       overview: 'A courier with one working arm and a stolen drone.',
       media: M('HEVC 1080p', ['DTS 5.1 EN'], ['EN'], { gb: 8.4 }) }),
    T({ id: 't9', kind: 'movie', lib: 'docs', title: 'The Salt Road', year: 2021, runtime_s: 5460, rating: 'NR', genres: ['Documentary'], hue: 58, variant: 2, added: 6, cluster: 'basement',
       overview: 'Following the last caravan across the Danakil, one slab at a time.',
       media: M('H.264 1080p', ['AAC 2.0 EN'], ['EN', 'AR'], { gb: 5.6 }) }),
    T({ id: 't10', kind: 'movie', lib: 'docs', title: 'Deep Ledger', year: 2024, runtime_s: 4920, rating: 'NR', genres: ['Documentary'], hue: 165, variant: 1, added: 8, cluster: 'basement',
       overview: 'An accountant, a sunk ship and thirty years of unopened books.',
       media: M('HEVC 1080p', ['EAC3 5.1 EN'], ['EN'], { gb: 7.7 }) }),
    T({ id: 't11', kind: 'series', lib: 'anime', title: 'Tidewatchers', year: 2023, rating: 'TV-14', genres: ['Sci-fi'], hue: 225, variant: 0, added: 11, cluster: 'basement',
       seasons: 2, overview: 'Teenagers who log the sea\'s moods for a city that has forgotten it needs one.',
       media: M('H.264 1080p', ['AAC 2.0 JA'], ['EN', 'JA', 'ES'], { gb: 9.1 }) }),
    T({ id: 't12', kind: 'movie', lib: 'movies', title: 'A Quiet Orbit', year: 2025, runtime_s: 8280, rating: 'PG-13', genres: ['Sci-fi'], hue: 255, variant: 3, added: 0,
       overview: 'Six months alone on a relay station, and a message that arrives early.',
       media: M('HEVC 2160p HDR10', ['TrueHD Atmos 7.1 EN'], ['EN', 'FR', 'DE', 'JA'], { gb: 52.0 }) }),
    T({ id: 't13', kind: 'movie', lib: 'home', title: 'Summer at Nan\'s', year: 2019, runtime_s: 2640, rating: 'NR', genres: ['Home video'], hue: 38, variant: 1, added: 40,
       overview: 'Home video, 2019.', media: M('H.264 1080p', ['AAC 2.0'], [], { gb: 2.1 }) }),
    T({ id: 't14', kind: 'series', lib: 'anime', title: 'Kitchen Garden Club', year: 2020, rating: 'TV-G', genres: ['Comedy', 'Slice of life'], hue: 120, variant: 2, added: 17, cluster: 'basement',
       seasons: 1, overview: 'Five students and one allotment.', media: M('H.264 1080p', ['AAC 2.0 JA'], ['EN'], { gb: 5.0 }) }),
    T({ id: 't15', kind: 'movie', lib: 'movies', title: 'Glasshouse', year: 2021, runtime_s: 6240, rating: 'R', genres: ['Horror'], hue: 95, variant: 0, added: 22,
       overview: 'The plants are fine. The caretaker is not.', media: M('HEVC 1080p', ['EAC3 5.1 EN'], ['EN', 'ES'], { gb: 10.4 }) }),
    T({ id: 't16', kind: 'series', lib: 'tv', title: 'Low Tide Radio', year: 2019, rating: 'TV-14', genres: ['Drama'], hue: 175, variant: 1, added: 33,
       seasons: 2, overview: 'A pirate station on a sandbank, a lighthouse keeper and the town that listens.', media: M('H.264 1080p', ['AAC 2.0 EN'], ['EN'], { gb: 8.8 }) }),
    T({ id: 't17', kind: 'series', lib: 'tv', title: 'Seoul Night Market', year: 2024, rating: 'TV-14', genres: ['Drama', 'Romance'], hue: 355, variant: 0, added: 7,
       seasons: 1, overview: 'Two rival food-stall owners share one alley and one broken streetlight.', media: M('H.264 1080p', ['AAC 2.0 KO'], ['EN', 'KO'], { gb: 6.4 }) }),
    T({ id: 't18', kind: 'series', lib: 'tv', title: 'Hanoi Rain', year: 2023, rating: 'TV-14', genres: ['Drama'], hue: 195, variant: 2, added: 13,
       seasons: 2, overview: 'A tram conductor, a monsoon and the passengers who keep missing their stop.', media: M('H.264 1080p', ['AAC 2.0 VI'], ['EN', 'VI'], { gb: 7.9 }) }),
    T({ id: 't19', kind: 'movie', lib: 'movies', title: 'Pip and the Paper Boat', year: 2022, runtime_s: 5100, rating: 'G', genres: ['Animation', 'Family'], hue: 85, variant: 1, added: 15,
       overview: 'A paper boat, a puddle and a very large river.', media: M('H.264 1080p', ['AAC 5.1 EN'], ['EN', 'ES'], { gb: 4.2 }) }),
    // Not in the library: the requestable catalogue (needs: a request source, e.g. seerr-style).
    // req.stage: 1 queued, 2 searching, 3 downloading, 4 processing (then it is in the library); req.failed when no source was found. Needs a request source that reports progress.
    T({ id: 'r1', kind: 'movie', lib: null, title: 'The Cartographers', year: 2025, genres: ['Adventure'], hue: 22, variant: 2, status: 'requested', req: { stage: 3, pct: 43, eta: 'about 12 min' }, playable: false, overview: '' }),
    T({ id: 'r2', kind: 'series', lib: null, title: 'Kestrel Bay', year: 2024, genres: ['Drama'], hue: 200, variant: 1, status: 'requested', req: { stage: 1 }, playable: false, overview: '' }),
    T({ id: 'r5', kind: 'movie', lib: null, title: 'Harbour Lights', year: 2022, genres: ['Drama'], hue: 40, variant: 2, status: 'requested', req: { stage: 2, eta: 'checking 4 sources' }, playable: false, overview: '' }),
    T({ id: 'r6', kind: 'series', lib: null, title: 'Tin Roof Summer', year: 2023, genres: ['Comedy'], hue: 70, variant: 1, status: 'requested', req: { stage: 4, eta: 'checking audio and subtitle tracks' }, playable: false, overview: '' }),
    T({ id: 'r7', kind: 'movie', lib: null, title: 'Moonlit Ferry', year: 2021, genres: ['Romance'], hue: 250, variant: 0, status: 'requested', req: { stage: 0, failed: true, eta: 'will retry tomorrow' }, playable: false, overview: '' }),
    T({ id: 'r3', kind: 'movie', lib: null, title: 'Kestrel Run', year: 2018, genres: ['Action'], hue: 12, variant: 3, status: 'missing', playable: false, overview: '' }),
    T({ id: 'r4', kind: 'series', lib: null, title: 'The Salt Wives', year: 2023, genres: ['Drama'], hue: 330, variant: 0, status: 'missing', playable: false, overview: '' }),
  ]
  // Tags: needs moss. Genres below stand in for provider genres; the extras stand in for keywords, country and language tags.
  const extra = { t3: ['anime'], t11: ['anime'], t14: ['anime', 'kids'], t17: ['asian', 'k-drama'], t18: ['asian', 'vietnamese'], t19: ['kids'] }
  titles.forEach(t => { t.tags = [...new Set([...t.genres.map(g => g.toLowerCase()), ...(extra[t.id] || [])])] })
  // Hubs (per user, needs moss): a pinned page defined by filters: a kind and tags that must all match. pinned = shown in the nav.
  const views = [
    { id: 'movies', name: 'Movies', kind: 'movie', tags: [], pinned: true },
    { id: 'tv', name: 'TV shows', kind: 'series', tags: [], pinned: true },
    { id: 'anime', name: 'Anime', tags: ['anime'], pinned: true },
    { id: 'asian', name: 'Asian dramas', tags: ['asian', 'drama'], pinned: true },
    { id: 'kids', name: 'Kids', tags: ['kids'], pinned: false },
    { id: 'vn', name: 'Vietnamese dramas', tags: ['vietnamese', 'drama'], pinned: false },
    { id: 'docs', name: 'Documentaries', tags: ['documentary'], pinned: false },
  ]
  const personalNew = { lib: 'home', n: 3, who: 'Nan' } // needs moss: per-library "new since last visit"
  const byId = Object.fromEntries(titles.map(t => [t.id, t]))
  const inLibrary = titles.filter(t => t.lib)
  const matchView = v => inLibrary.filter(t => (!v.kind || t.kind === v.kind) && v.tags.every(g => t.tags.includes(g)))
  const continueWatching = inLibrary.filter(t => t.resume).sort((a, b) => a.added - b.added)
  const recent = [...inLibrary].sort((a, b) => a.added - b.added).slice(0, 10)
  const count = id => inLibrary.filter(t => t.lib === id).length
  // The prototype user and a watch-together presence (needs: watch-together session API).
  const user = { name: 'Ren', is_admin: true }
  const together = [{ who: 'Mika', title: 'Ashfall Tapes', ep: 'S2 E3' }]
  const epLabel = t => t.resume && t.resume.s ? `S${t.resume.s} E${t.resume.e}` : ''
  const minLeft = t => t.resume ? `${t.resume.left_min} min left` : ''
  const runtime = t => t.runtime_s ? `${Math.floor(t.runtime_s / 3600)}h ${Math.round(t.runtime_s % 3600 / 60)}m` : (t.seasons ? `${t.seasons} season${t.seasons > 1 ? 's' : ''}` : '')
  const art = (t, wide) => {
    const h = t.hue, h2 = (h + 42) % 360
    const L = []
    if (t.variant === 0) L.push(`radial-gradient(circle at ${wide ? 72 : 66}% 36%, hsl(${h} 90% 66%) 0 9%, hsl(${h} 90% 66% / .0) 9.4%)`)
    if (t.variant === 1) L.push(`repeating-linear-gradient(115deg, hsl(${h} 70% 55% / .30) 0 12px, transparent 12px 34px)`)
    if (t.variant === 2) L.push(`linear-gradient(180deg, transparent 60%, hsl(${h2} 55% 10%) 60%)`)
    if (t.variant === 3) L.push(`radial-gradient(40% 55% at 30% 72%, hsl(${h} 80% 52% / .85), transparent 70%)`, `radial-gradient(35% 45% at 70% 30%, hsl(${h2} 80% 55% / .6), transparent 70%)`)
    L.push(`radial-gradient(70% 90% at 82% 18%, hsl(${h} 70% 46% / .85), transparent 62%)`)
    L.push(`radial-gradient(60% 70% at 12% 92%, hsl(${h2} 62% 34% / .85), transparent 66%)`)
    L.push(`linear-gradient(165deg, hsl(${h} 45% 20%), hsl(${h2} 55% 6%))`)
    return `background:${L.join(',')}`
  }
  // needs moss: admin-curated collections, ordered, assigned to users/groups (this user sees the ones assigned to them)
  const pick = (...ids) => ids.map(i => byId[i]).filter(Boolean)
  const collections = [
    { id: 'c1', name: 'Slow-burn mysteries', items: pick('t1', 't2', 't5', 't8', 't12', 't17') },
    { id: 'c2', name: 'Rainy-night picks', items: pick('t18', 't6', 't9', 't3', 't11', 't14') },
  ].filter(c => c.items.length)
  return { collections, views, matchView, personalNew, libraries, titles, byId, inLibrary, continueWatching, recent, count, user, together, epLabel, minLeft, runtime, art }
})()
