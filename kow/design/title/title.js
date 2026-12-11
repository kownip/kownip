// Mock-up only. Fixtures are shaped like moss's Series / Season / EpisodeListItem / Movie / Progress.
// No cast, crew or trailers: the API has none (apps/app/DESIGN.md "What the API gives").
const play = '<svg viewBox="0 0 24 24"><path d="M7 4.5v15l13-7.5z"/></svg>'
const ic = (d) => `<svg class="ic" viewBox="0 0 24 24">${d}</svg>`
const plus = ic('<path d="M12 5v14M5 12h14"/>'), check = ic('<path d="m5 12 5 5 9-10"/>'), dots = ic('<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>')

const series = {
  title: 'Orchard Cycle', year: 2023, status: 'Continuing', rating: 'TV-MA', genres: ['Drama', 'Mystery'], networks: ['Northlight'], score: '8.4', h: 128,
  tagline: 'Every harvest has a price.',
  overview: 'When a failing cider estate is inherited by its estranged daughter, the family secrets buried between the rows begin to surface, one season at a time.',
  seasons: [
    { n: 1, count: 8, year: 2023, h: 128 }, { n: 2, count: 10, year: 2024, h: 150 }, { n: 3, count: 6, year: 2025, h: 190 }, { n: 0, count: 2, year: 2024, h: 40, name: 'Specials' },
  ],
  next: { s: 2, e: 4, title: 'The Pressing', left: '31 min left', pos: 0.42 },
}
const eps = [
  ['The Inheritance', 'Mara returns to the estate for the reading of her father’s will and finds the cellar door painted shut.', 58, 1],
  ['Windfall', 'A storm brings down the oldest trees. The workers ask who will pay them.', 52, 1],
  ['Rootstock', 'Mara searches the ledgers and finds a name she does not know.', 55, 0.6],
  ['The Pressing', 'Harvest begins early. Someone is selling fruit under the estate’s label.', 54, 0.42],
  ['Lees', 'A visit from the bank, and an old friend who stays too long.', 49, 0],
  ['Graft', 'Two orchards, one boundary, and a map that was never filed.', 57, 0],
  ['Cold Store', 'The cellar is finally opened.', 61, 0],
  ['Last of the Year', 'The first frost, and the first honest conversation in the house.', 63, 0],
].map(([title, d, min, p], i) => ({ n: i + 1, title, d, min, p }))
const movie = {
  title: 'The Long Orchard', year: 2021, rating: 'PG-13', genres: ['Drama'], runtime: 128, score: '7.9', h: 20, collection: 'Orchard Cycle',
  tagline: 'Some roots run deeper than the family.',
  overview: 'A widowed grower and a hired hand race a late frost across three hundred acres, and the debts that come due with it.',
  files: [
    { name: 'The.Long.Orchard.2021.2160p.mkv', v: '4K · HEVC · HDR10', a: 'English 5.1 · French 2.0', s: '4 subtitles', size: '14.2 GB', play: 'Direct play' },
    { name: 'The.Long.Orchard.2021.1080p.mp4', v: '1080p · H.264', a: 'English 2.0', s: '2 subtitles', size: '3.1 GB', play: 'Direct play' },
  ],
  more: [['Orchard Cycle', 128], ['Windfall', 150], ['Cold Frost', 200], ['Grafted', 60], ['Hillside', 100], ['Lees', 300]],
}

const facts = (t, kind) => `<div class="facts"><span>${t.year}</span><i>·</i><span class="cr">${t.rating}</span><i>·</i><span>${t.genres.join(', ')}</span><i>·</i>${kind === 'series' ? `<span>${series.seasons.filter(s => s.n).length} seasons</span><i>·</i><span>${t.status}</span>` : `<span>${Math.floor(t.runtime / 60)}h ${t.runtime % 60}m</span>`}<i>·</i><span>★ ${t.score}</span></div>`
const resumeBtn = (kind) => kind === 'series'
  ? `<button class="btn primary">${play}Resume S2·E4 <span style="font-weight:400">31 min left</span></button>`
  : `<button class="btn primary">${play}Play</button>`
const acts = (kind, light) => `<div class="actions">${resumeBtn(kind)}${light ? '' : `<button class="btn">${plus}My list</button>`}<button class="btn round" aria-label="Mark watched">${check}</button><button class="btn round" aria-label="More">${dots}</button></div>`
const poster = (t, w) => `<div class="art poster" style="--h:${t.h}${w ? `;width:${w}` : ''}"></div>`

const epRow = (e, cur) => `<li class="ep${e.p === 1 ? ' watched' : ''}" ${cur ? 'id=cur' : ''}>
  <span class="n">${e.n}</span>
  <div class="th art" style="--h:${128 + e.n * 9}">${e.p > 0 && e.p < 1 ? `<i class="bar"><i style="width:${e.p * 100}%"></i></i>` : ''}</div>
  <div><b>${e.title}</b><span class="d">${e.d}</span></div>
  <span class="m">${e.min} min${e.p > 0 && e.p < 1 ? `<em>${Math.round(e.min * (1 - e.p))} min left</em>` : ''}</span></li>`
const epList = () => `<ul class="eps">${eps.map(e => epRow(e)).join('')}</ul>`
const epGrid = () => `<ul class="eps-grid">${eps.map(e => `<li><div class="th art" style="--h:${128 + e.n * 9}">${e.p > 0 && e.p < 1 ? `<i class="bar"><i style="width:${e.p * 100}%"></i></i>` : ''}</div><b>${e.n}. ${e.title}</b><span class="d">${e.d}</span></li>`).join('')}</ul>`
const seasonChips = () => `<div class="chips" role="group" aria-label="Season">${series.seasons.map((s, i) => `<button aria-pressed="${s.n === 2}">${s.name || 'Season ' + s.n}</button>`).join('')}</div>`
const seasonCards = () => `<div class="row sea">${series.seasons.map(s => `<a class="card${s.n === 2 ? ' on' : ''}" href="#"><div class="p art" style="--h:${s.h}">${s.name || 'S' + s.n}</div><b>${s.name || 'Season ' + s.n}</b><span>${s.count} episodes · ${s.year}</span></a>`).join('')}</div>`
const files = () => movie.files.map(f => `<div class="file"><div><b>${f.v}</b><br><span>${f.a} · ${f.s}</span><br><span>${f.name}</span></div><div style="text-align:right"><b>${f.play}</b><br><span>${f.size}</span></div></div>`).join('')
const moreRow = () => `<div class="row">${movie.more.map(([n, h]) => `<a class="card" href="#"><div class="p art" style="--h:${h}">${n}</div><b>${n}</b><span>${n === 'Orchard Cycle' ? 'Series' : 'Movie'}</span></a>`).join('')}</div>`
const aboutKv = (t, kind) => `<dl class="kv">${kind === 'series' ? `<dt>Network</dt><dd>${t.networks.join(', ')}</dd><dt>Status</dt><dd>${t.status}</dd><dt>First aired</dt><dd>2023-03-02</dd>` : `<dt>Runtime</dt><dd>${t.runtime} min</dd><dt>Collection</dt><dd>${t.collection}</dd>`}<dt>Genres</dt><dd>${t.genres.join(', ')}</dd><dt>Rating</dt><dd>${t.rating}</dd><dt>Library</dt><dd>${kind === 'series' ? 'Shows' : 'Movies'}</dd></dl>`
const nav = (kind) => `<div class="nav"><span>KOW</span><span class="crumb">${kind === 'series' ? 'Shows' : 'Movies'} › ${kind === 'series' ? series.title : movie.title}</span><a class="back" href="#">← Back</a></div>`
const epBlock = (kind, mode) => kind === 'series'
  ? `<section class="sec"><div class="sec-head"><h2>Episodes</h2>${mode === 'cards' ? '' : seasonChips()}</div>${mode === 'grid' ? epGrid() : epList()}</section>`
  : `<section class="sec"><h2>Versions</h2>${files()}</section>`

const layouts = {
  A: {
    name: 'A · Backdrop hero', note: 'The direction already decided in apps/app/DESIGN.md (Netflix / Plex): full-bleed backdrop on a scrim, title, facts, one primary action, overview; everything else scrolls beneath. Season chips switch the list in place, so a series is one page, not two. The most cinematic; spends the first screen on mood rather than data.',
    html: (t, k) => `<div class="A">${nav(k)}<section class="hero"><div class="art" style="--h:${t.h}"></div><div class="hero-copy"><p class="tagline">${t.tagline}</p><h1>${t.title}</h1>${facts(t, k)}<p class="lede">${t.overview}</p>${acts(k)}</div></section>
      <div class="body">${epBlock(k, 'list')}${k === 'movie' ? `<section class="sec"><div class="sec-head"><h2>More from ${movie.collection}</h2></div>${moreRow()}</section>` : ''}</div></div>`,
  },
  B: {
    name: 'B · Poster + facts column', note: 'Plex / Jellyfin desktop. A sticky left column keeps the poster, the Play action and the facts in view while the episode list scrolls, so there is always a way to start playing. No backdrop; the densest and most functional, and the cheapest to build and keep readable. Artwork is the poster only.',
    html: (t, k) => `<div class="B">${nav(k)}<div class="wrap"><aside>${poster(t)}<div style="display:grid;gap:10px">${resumeBtn(k).replace('btn primary', 'btn primary')}<button class="btn">${plus}My list</button></div></aside>
      <main><div class="head"><h1>${t.title}</h1>${facts(t, k)}<p class="lede">${t.overview}</p></div>
      <div class="two"><div>${epBlock(k, 'list')}</div><div class="sec"><p class="label">Details</p>${aboutKv(t, k)}${k === 'movie' ? `<p class="label" style="margin-top:22px">Collection</p><p>${movie.collection}</p>` : ''}</div></div></main></div></div>`,
  },
  C: {
    name: 'C · Episode-first', note: 'Infuse “classic” / Apple TV “up next”. A slim banner, a compact title bar, then the thing you came to do: an Up next card with the resume bar, tabs for Episodes / About / Files. Fastest path to playing the right episode; best for a show you are already midway through. Weaker for first-time browsing.',
    html: (t, k) => `<div class="C">${nav(k)}<div class="banner"><div class="art" style="--h:${t.h}"></div></div><div class="wrap">
      <div class="titlebar">${poster(t)}<div style="display:grid;gap:8px"><h1>${t.title}</h1>${facts(t, k)}</div><div class="actions"><button class="btn round" aria-label="My list">${plus}</button><button class="btn round" aria-label="Mark watched">${check}</button><button class="btn round" aria-label="More">${dots}</button></div></div>
      ${k === 'series' ? `<div class="up"><div class="th art" style="--h:150"><i class="bar"><i style="width:42%"></i></i></div><div><p class="label">Up next · S2 E4</p><b style="font-size:var(--fs-lg)">${series.next.title}</b><p class="lede" style="color:var(--muted);margin-top:4px">${eps[3].d}</p><p style="margin-top:6px;color:var(--accent);font-size:var(--fs-sm)">${series.next.left}</p></div><button class="btn primary">${play}Resume</button></div>`
        : `<div class="up"><div class="th art" style="--h:20"><i class="bar"><i style="width:18%"></i></i></div><div><p class="label">Continue</p><b style="font-size:var(--fs-lg)">${movie.title}</b><p style="margin-top:4px;color:var(--accent);font-size:var(--fs-sm)">1h 45m left</p></div><button class="btn primary">${play}Resume</button></div>`}
      <div><div class="tabs" role="tablist"><button role="tab" aria-selected="true">${k === 'series' ? 'Episodes' : 'Overview'}</button><button role="tab" aria-selected="false">About</button><button role="tab" aria-selected="false">${k === 'series' ? 'Files' : 'Versions'}</button></div>
      ${k === 'series' ? `<div class="sec" style="padding-top:18px">${seasonChips()}<div style="height:10px"></div>${epList()}</div>` : `<div class="sec"><p class="lede">${t.overview}</p><div style="height:18px"></div>${files()}<div class="sec-head" style="margin-top:28px"><h2>More from ${movie.collection}</h2></div>${moreRow()}</div>`}</div></div></div>`,
  },
  D: {
    name: 'D · Season-first', note: 'Makes the two tiers explicit: a short hero, then seasons as poster cards (tier 2), and the selected season’s episodes as a thumbnail grid. Overview and facts sit in a side column. Best for long shows with distinct seasons and good season artwork; heavier when a show has one season (the row collapses away).',
    html: (t, k) => `<div class="D">${nav(k)}<section class="hero"><div class="art" style="--h:${t.h}"></div><div class="hero-copy"><div style="display:grid;gap:10px;max-width:640px"><h1>${t.title}</h1>${facts(t, k)}</div>${acts(k, true)}</div></section>
      <div class="body"><div class="cols"><div>${k === 'series' ? `<section><div class="sec-head"><h2>Seasons</h2></div>${seasonCards()}</section><section class="sec"><div class="sec-head"><h2>Season 2</h2><span class="facts">10 episodes · 2024</span></div>${epGrid()}</section>` : `<section><h2 style="font-size:var(--fs-lg);margin-bottom:12px">Versions</h2>${files()}</section><section class="sec"><div class="sec-head"><h2>More from ${movie.collection}</h2></div>${moreRow()}</section>`}</div>
      <aside><p class="tagline" style="margin-bottom:8px">${t.tagline}</p><p class="lede" style="margin-bottom:20px">${t.overview}</p>${aboutKv(t, k)}</aside></div></div></div>`,
  },
}

const state = { layout: 'A', kind: 'series' }
const seg = (id, items, key) => {
  const el = document.getElementById(id)
  el.innerHTML = items.map(([v, l]) => `<button aria-pressed="${state[key] === v}" data-v="${v}">${l}</button>`).join('')
  el.onclick = (e) => { const v = e.target.dataset?.v; if (v) { state[key] = v; draw() } }
}
function draw() {
  const L = layouts[state.layout], t = state.kind === 'series' ? series : movie
  seg('layout', Object.entries(layouts).map(([k, l]) => [k, l.name]), 'layout')
  seg('kind', [['series', 'Series'], ['movie', 'Movie']], 'kind')
  document.getElementById('note').textContent = L.note
  document.getElementById('stage').innerHTML = L.html(t, state.kind)
  history.replaceState(null, '', `#${state.layout}-${state.kind}`)
}
const m = location.hash.match(/#([ABCD])-(series|movie)/)
if (m) { state.layout = m[1]; state.kind = m[2] }
draw()
