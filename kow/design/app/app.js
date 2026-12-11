// Fixture data shaped like the moss API (MovieListItem, ContinueItem, Episode). Invented titles, no real artwork.
const hue = (n) => `linear-gradient(160deg, hsl(${n} 55% 38%), hsl(${(n + 50) % 360} 60% 16%))`
const MOVIES = [
  ['The Glass Orchard', 2021, 118, 'PG-13', 210], ['Salt Road', 2019, 102, 'R', 20], ['Night Ferry', 2023, 131, 'PG-13', 250],
  ['Paper Moons', 2018, 96, 'PG', 40], ['A Quiet Engine', 2022, 124, 'R', 170], ['Harbour Lights', 2020, 109, 'PG-13', 190],
  ['Kestrel', 2017, 99, 'PG', 90], ['The Long Thaw', 2024, 142, 'R', 300], ['Low Tide', 2016, 88, 'PG', 150],
]
const COLLS = [['Top rated shows', [3, 5, 7, 1, 8, 2, 6, 4, 0]], ['Orchard Cycle', [0, 3, 8]], ['Studio Shorts', [4, 6, 3, 1, 5, 8, 2]]]
const ICON = {
  home: '<path d="M3 11 12 4l9 7v9a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z"/>',
  film: '<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M7 4v16M17 4v16M3 9h4M3 15h4M17 9h4M17 15h4"/>',
  tv: '<rect x="3" y="5" width="18" height="12" rx="2"/><path d="M8 21h8M12 17v4"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/>',
  user: '<circle cx="12" cy="8" r="4"/><path d="M4 21a8 8 0 0 1 16 0"/>',
}
const poster = (m, i, extra = '') => `<a class="poster" href="#movie" data-h="${m[4]}">
  <div class="art" style="background:${hue(m[4])}"><b>${m[0]}</b></div>${extra}
  <div class="name">${m[0]}</div><small>${m[1]} · ${Math.floor(m[2] / 60)}h ${m[2] % 60}m</small></a>`
const resume = (m, pct) => `<a class="poster wide" href="#movie" data-h="${m[4]}"><div class="art" style="background:${hue(m[4])}"><b>${m[0]}</b></div>
  <div class="bar"><i style="width:${pct}%"></i></div><div class="name">${m[0]}</div><small>${Math.round((100 - pct) * m[2] / 100)} min left</small></a>`
const coll = (c) => row(c[0], c[1].map((i) => poster(MOVIES[i], i)).join(''), '<a href="#library">See all</a>')
const row = (t, inner, more = '') => `<section class="row"><div class="row-head"><h2>${t}</h2>${more}</div><div class="scroller">${inner}</div></section>`

const VIEWS = {
  home: () => `<div class="feature"><h2>Night Ferry</h2><p>2023 · 2h 11m · PG-13. A night crossing that changes who boards the last boat.</p><div class="actions"><button class="btn primary">▶ Resume</button><button class="btn">Details</button></div></div><h1>Home</h1><p class="sub">Signed in as alice</p>
    ${row('Continue watching', resume(MOVIES[2], 62) + resume(MOVIES[0], 18) + resume(MOVIES[7], 85))}
    ${COLLS.slice(0, 2).map(coll).join('')}
    ${row('Recently added · Movies', MOVIES.slice(0, 7).map((m, i) => poster(m, i)).join(''), '<a href="#library">See all</a>')}
    ${row('Recently added · Shows', MOVIES.slice(3, 9).map((m, i) => poster(m, i)).join(''), '<a href="#series">See all</a>')}`,
  library: () => `<h1>Movies</h1><p class="sub">${MOVIES.length} titles</p>
    <div class="bar-tools"><div class="search">Search Movies</div><button class="chip" aria-pressed="true">All</button><button class="chip" aria-pressed="false">Collections</button><button class="chip" aria-pressed="false">Unwatched</button></div>
    ${coll(COLLS[1])}
    <div class="grid">${[...MOVIES, ...MOVIES].map((m, i) => poster(m, i)).join('')}</div>`,
  movie: () => `<div class="hero"><div class="backdrop" style="background:${hue(210)}"></div><div class="text">
      <h1>The Glass Orchard</h1><p class="tagline">Some things only grow in the cold.</p>
      <div class="facts"><span>2021</span><span>1h 58m</span><span class="pill">PG-13</span><span>Drama · Mystery</span></div>
      <p class="overview">A surveyor returns to her family's abandoned orchard to sell it, and finds the trees still fruiting under a roof of ice.</p>
      <div class="actions"><button class="btn primary">▶ Resume 42:10</button><button class="btn">Start over</button><button class="btn">Mark watched</button></div></div></div>
    <div class="detail-body">
      ${row('More in Orchard Cycle', [MOVIES[0], MOVIES[3], MOVIES[8]].map((m, i) => poster(m, i)).join(''))}
      <section class="row"><h2>Files</h2><div class="files">
        <div class="file"><b>The.Glass.Orchard.2021.1080p.mkv</b><span>1080p · h264 · 2 audio · 3 subtitles · 7.7 GB</span></div></div></section></div>`,
  series: () => `<div class="hero"><div class="backdrop" style="background:${hue(300)}"></div><div class="text">
      <h1>Harbour Nights</h1><div class="facts"><span>2022–</span><span class="pill">TV-14</span><span>3 seasons</span><span>Crime</span></div>
      <p class="overview">The night shift at a small port town's ferry office keeps seeing the same passenger.</p>
      <div class="actions"><button class="btn primary">▶ Play S2 E4</button><button class="btn">Season 1</button></div></div></div>
    <div class="detail-body"><h2>Season 2</h2><div class="eps">${[1, 2, 3, 4].map((n) => `<div class="ep"><div class="art" style="background:${hue(300 + n * 12)}"></div>
      <div><h3>${n}. Episode title ${n}</h3><p>47 min · One-line overview for the episode goes here and wraps when it is long enough to need two lines.</p>${n < 4 ? '<div class="bar"><i style="width:100%"></i></div>' : ''}</div></div>`).join('')}</div></div>`,
  empty: () => `<div class="state"><h1>No libraries yet</h1><p>Your account can't see any libraries. Ask an admin to give you access.</p></div>`,
}
const NAV = [['home', 'Home', 'home'], ['library', 'Movies', 'film'], ['series', 'Shows', 'tv'], ['search', 'Search', 'search'], ['empty', 'Account', 'user']]
function render() {
  const key = (location.hash.slice(1) || 'home'), view = VIEWS[key] ? key : 'home'
  const cur = key === 'movie' ? 'library' : key
  document.getElementById('rail').innerHTML = NAV.map(([k, l, i], n) => (n === 3 ? '<hr>' : '') + `<a href="#${k}" data-label="${l}" aria-label="${l}" ${cur === k ? 'aria-current="page"' : ''}><svg viewBox="0 0 24 24">${ICON[i]}</svg></a>`).join('')
  document.getElementById('page').innerHTML = VIEWS[view]() + '<div class="fixture">fixture data, placeholder artwork</div>'
  scrollTo(0, 0)
}
addEventListener('hashchange', render); render()

// ---- background draft ----
const BGS = [['ambient', 'Ambient colour'], ['blobs', 'Drifting blobs'], ['collage', 'Poster collage'], ['billboard', 'Billboard'], ['tint', 'Library tint'], ['none', 'Flat black']]
let bg = 'ambient', grain = false
const TINT = { home: 210, library: 30, movie: 210, series: 200, empty: 210 }
function paintBg() {
  const el = document.getElementById('bg'), key = location.hash.slice(1) || 'home'
  el.dataset.v = bg; document.body.dataset.bg = bg
  el.innerHTML = bg === 'ambient' || bg === 'blobs' ? '<i></i><i></i><i></i>'
    : bg === 'collage' ? `<div class="wall">${Array.from({ length: 48 }, (_, n) => `<i style="background:${hue(MOVIES[n % 9][4])}"></i>`).join('')}</div>`
    : bg === 'billboard' ? `<div class="bb" style="background:${hue(250)}"></div>` : ''
  el.style.setProperty('--tint', key === 'library' ? 30 : key === 'series' ? 200 : 255)
  document.body.classList.toggle('grain', grain)
  document.getElementById('switch').innerHTML = BGS.map(([k, l]) => `<button data-bg="${k}" aria-pressed="${bg === k}">${l}</button>`).join('') + `<button data-grain aria-pressed="${grain}">Grain + vignette</button>`
}
document.body.insertAdjacentHTML('afterbegin', '<div class="bg" id="bg"></div><div class="switch" id="switch"></div>')
document.getElementById('switch').addEventListener('click', (e) => {
  const b = e.target.closest('button'); if (!b) return
  if (b.dataset.grain !== undefined) grain = !grain; else bg = b.dataset.bg
  paintBg()
})
document.addEventListener('mouseover', (e) => { const p = e.target.closest('[data-h]'); if (p) document.documentElement.style.setProperty('--h', p.dataset.h) })
addEventListener('hashchange', () => { document.documentElement.style.setProperty('--h', TINT[location.hash.slice(1) || 'home']); paintBg() })
paintBg()
