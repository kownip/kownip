// Mock-up only. Fixtures follow moss's Movie / VideoFile / Track (api/moss-openapi.yaml):
// a Track has type, codec, language, title, default, forced, channels, width, height. Nothing else.
// Everything marked `needs` below is NOT in the API today: bitrate, frame rate, HDR, cast, crew.
const ic = (d) => `<svg class="ic" viewBox="0 0 24 24">${d}</svg>`
const play = '<svg viewBox="0 0 24 24"><path d="M7 4.5v15l13-7.5z"/></svg>'
const plus = ic('<path d="M12 5v14M5 12h14"/>'), check = ic('<path d="m5 12 5 5 9-10"/>'), dots = ic('<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>')

const movie = {
  title: 'The Long Orchard', year: 2021, rating: 'PG-13', genres: ['Drama'], runtime: 128, score: '7.9', h: 20,
  tagline: 'Some roots run deeper than the family.',
  overview: 'A widowed grower and a hired hand race a late frost across three hundred acres, and the debts that come due with it.',
  details: [['Released', 'Mar 12, 2021'], ['Language', 'English'], ['Spoken', 'English, French'], ['Studios', 'Northlight Pictures'], ['Countries', 'United Kingdom'], ['Collection', 'Orchard Cycle']],
  versions: [
    { name: '4K', edition: 'Theatrical', container: 'MKV', size: '14.2 GB', dur: '2h 8m', play: 'Direct play',
      video: { res: '4K', codec: 'HEVC', dim: '3840×2160' },
      audio: [['English', 'E-AC-3 5.1', 'default'], ['French', 'AAC 2.0', ''], ['English', 'AAC 2.0 · Commentary', '']],
      subs: [['English', 'SRT', ''], ['English', 'SDH', ''], ['French', 'SRT', ''], ['Spanish', 'SRT', 'forced']] },
    { name: '1080p', edition: 'Theatrical', container: 'MP4', size: '3.1 GB', dur: '2h 8m', play: 'Direct play',
      video: { res: '1080p', codec: 'H.264', dim: '1920×1080' },
      audio: [['English', 'AAC 2.0', 'default']], subs: [['English', 'SRT', ''], ['French', 'SRT', '']] },
  ],
  people: [['Ines Calder', 'Mara Voss'], ['Tomas Reuel', 'Eli'], ['Helen Park', 'Dr. Aldous'], ['Jun Okafor', 'Banker'], ['Rosa Lindqvist', 'Neighbour'], ['Aidan Frost', 'Foreman'], ['Pia Marchetti', 'Child']],
  crew: [['Director', 'Naomi Achterberg'], ['Writers', 'Naomi Achterberg, Colm Rafferty'], ['Producers', 'Dev Anand, Lise Brandt'], ['Cinematography', 'Matteo Ferro'], ['Music', 'Yara Solheim'], ['Editor', 'Beck Tallis']],
  more: [['Orchard Cycle', 128, 'Series'], ['Windfall', 150, 'Movie'], ['Cold Frost', 200, 'Movie'], ['Grafted', 60, 'Movie'], ['Hillside', 100, 'Movie'], ['Lees', 300, 'Movie']],
}
const series = { title: 'Orchard Cycle', year: 2023, rating: 'TV-MA', genres: ['Drama', 'Mystery'], seasons: 3, status: 'Continuing', score: '8.4', h: 128, tagline: 'Every harvest has a price.',
  overview: 'When a failing cider estate is inherited by its estranged daughter, the family secrets buried between the rows begin to surface, one season at a time.',
  eps: [['The Inheritance', 58, 1], ['Windfall', 52, 1], ['Rootstock', 55, 0.6], ['The Pressing', 54, 0.42]] }

const hue = (s) => [...s].reduce((h, c) => (h * 31 + c.charCodeAt(0)) % 360, 7)
const initials = (n) => n.split(' ').map((w) => w[0]).join('').slice(0, 2)
const sel = { v: 0, a: 0, s: -1 } // chosen version, audio track, subtitle (-1 = off)

const facts = (t, series) => `<div class="facts"><span>${t.year}</span><i>·</i><span class="cr">${t.rating}</span><i>·</i><span>${t.genres.join(', ')}</span><i>·</i>${series ? `<span>${t.seasons} seasons</span><i>·</i><span>${t.status}</span>` : `<span>${Math.floor(t.runtime / 60)}h ${t.runtime % 60}m</span>`}<i>·</i><span>★ ${t.score}</span></div>`

// The hero's buttons, as in the approved mock: Play, My list, watched, more. Same on the series page.
const actions = (label, inline = '') => `<div class="actions"><button class="btn primary">${play}${label}</button><button class="btn ghost">${plus}My list</button><button class="btn ghost round" aria-label="Mark watched">${check}</button><button class="btn ghost round" aria-label="More">${dots}</button>${inline ? `<i class="vr"></i>${inline}` : ''}</div>`
const hero = (t, label, { series, extra = '', cls = '', sub = '', inline = '' } = {}) => `<section class="mh ${cls}" aria-label="${t.title}"><div class="art" style="--h:${t.h}"></div>
  <div class="mh-top"><a class="btn ghost sm back" href="#">← Back</a><span class="crumb">${series ? 'Shows' : 'Movies'} › ${t.title}</span></div>
  <div class="mh-copy"><p class="tagline">${t.tagline}</p><h1>${t.title}</h1>${facts(t, series)}<p class="lede">${t.overview}</p>${inline ? actions(label, inline) : actions(label)}${sub}</div>${extra}</section>`

const ver = () => movie.versions[sel.v]
const chev = ic('<path d="m6 9 6 6 6-6"/>')
const tick = ic('<path d="m5 12 5 5 9-10"/>')

// A compact dropdown: one pill showing the current choice, a small list when open. Replaces the always-open lists.
let open = new URLSearchParams(location.search).get('open')
const dd = (id, key, value, items, checked) => `<div class="dd${open === id ? ' open' : ''}"><button class="dd-b btn ghost sm" data-open="${id}" aria-haspopup="listbox" aria-expanded="${open === id}"><span class="k">${key}</span>${value}${chev}</button>
  ${open === id ? `<ul class="dd-l" role="listbox" aria-label="${key}">${items.map(([label, sub, attr, val], i) => `<li role="option" ${attr}="${val}" aria-selected="${i === checked}">${tick}<span>${label}${sub ? `<small>${sub}</small>` : ''}</span></li>`).join('')}</ul>` : ''}</div>`
const selectors = () => { const v = ver(), a = v.audio[sel.a], s = sel.s < 0 ? null : v.subs[sel.s]
  return `<div class="sels">
  ${dd('v', 'Video', `${v.video.res} · ${v.video.codec} · ${v.container}`, movie.versions.map((x, i) => [`${x.video.res} · ${x.video.codec}`, `${x.container} · ${x.size}`, 'data-v', i]), sel.v)}
  ${dd('a', 'Audio', `${a[0]} ${a[1].split(' · ')[0]}`, v.audio.map(([l, c], i) => [l, c, 'data-a', i]), sel.a)}
  ${dd('s', 'Subtitles', s ? `${s[0]} ${s[1]}` : 'Off', [['Off', '', 'data-s', -1], ...v.subs.map(([l, c], i) => [l, c, 'data-s', i])], sel.s + 1)}</div>` }

// Chapters: a horizontal strip, one still per chapter with its start time. Click plays from there.
const chapters = [['Cold Open', 0], ['The Ledger', 6], ['Hired Hand', 14], ['First Frost Warning', 23], ['The Bank', 31], ['Night Fires', 42], ['Smudge Pots', 53], ['The Neighbour', 64], ['Dawn Count', 77], ['What the Frost Left', 90], ['Auction', 104], ['Next Spring', 118]]
const stamp = (m) => `${Math.floor(m / 60)}:${String(m % 60).padStart(2, '0')}:00`
const chapterStrip = () => `<section data-needs="needs moss: chapters and stills"><div class="sec-t"><h2>Chapters</h2><span>${chapters.length} · ${Math.floor(movie.runtime / 60)}h ${movie.runtime % 60}m</span></div>
  <div class="chap" tabindex="0" aria-label="Chapters">${chapters.map(([t, m], i) => `<a class="ch" href="#"><div class="th art" style="--h:${(movie.h + i * 23) % 360}"><span class="at">${stamp(m)}</span><span class="disc">${play}</span></div><b>${i + 1}. ${t}</b></a>`).join('')}</div></section>`

const peopleRail = () => `<div class="people" data-needs="needs moss: cast">${movie.people.map(([n, c]) => `<div class="person"><div class="avatar" style="--h:${hue(n)}">${initials(n)}</div><b>${n}</b><span>${c}</span></div>`).join('')}</div>`
const crewKv = () => `<dl class="crew" data-needs="needs moss: crew">${movie.crew.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join('')}</dl>`
const creditsTable = () => `<div class="credits" data-needs="needs moss: cast and crew">${[...movie.crew.slice(0, 3), ...movie.people.slice(0, 7).map(([n, c]) => [c, n])].map(([a, b]) => `<div><b style="font-weight:500">${b}</b><span>${a}</span></div>`).join('')}</div>`
const details = () => `<dl class="det">${movie.details.map(([k, v]) => `<div><dt>${k}</dt><dd>${v}</dd></div>`).join('')}</dl>`
const moreRow = () => `<div class="row">${movie.more.map(([n, h, k]) => `<a class="card" href="#"><div class="p art" style="--h:${h}">${n}</div><b>${n}</b><span>${k}</span></a>`).join('')}</div>`
const sec = (title, body, aside = '') => `<section><div class="sec-t"><h2>${title}</h2>${aside ? `<span>${aside}</span>` : ''}</div>${body}</section>`
const verdict = () => `<span class="verdict">${ver().play} · ${ver().size} · ${ver().dur}</span>`

const layouts = {
  A: {
    name: 'A · Bar under the hero',
    note: 'The hero stays clean (title, facts, the four buttons). A slim playback bar sits directly under it: three dropdowns (Video, Audio, Subtitles) and the direct-play verdict on the right. Chapters follow, then faces and crew. Keeps the choices out of the way until you want them, but one step removed from Play.',
    html: () => `${hero(movie, 'Play')}<div class="sheet"><div class="bar2">${selectors()}${verdict()}</div>${chapterStrip()}${sec('Cast', peopleRail(), 'invented, moss has no cast yet')}${sec('Crew', crewKv())}${sec('Details', details())}${sec('More from Orchard Cycle', moreRow())}</div>`,
  },
  B: {
    name: 'B · Under the buttons',
    note: 'The dropdowns are a second row inside the hero, directly under Play and its siblings, so the choice and the action are one gesture. The hero grows by one line; nothing sits between it and Chapters. Credits are the ruled list.',
    html: () => `${hero(movie, 'Play', { sub: selectors() })}<div class="sheet">${chapterStrip()}${sec('Cast and crew', creditsTable(), 'invented, moss has no cast or crew yet')}${sec('Details', details())}${sec('More from Orchard Cycle', moreRow())}</div>`,
  },
  C: {
    name: 'C · In the button row',
    note: 'One row: Play, My list, watched, more, a hairline divider, then the three dropdowns as small pills. Most compact; the hero is exactly as tall as the mock. On a phone the pills wrap to a second line.',
    html: () => `${hero(movie, 'Play', { inline: selectors() })}<div class="sheet">${chapterStrip()}${sec('Cast', peopleRail(), 'invented, moss has no cast yet')}${sec('Crew', crewKv())}${sec('Details', details())}${sec('More from Orchard Cycle', moreRow())}</div>`,
  },
  S: {
    name: 'Series hero',
    note: 'The same hero buttons on a series page. Play becomes Resume S2·E4; the other three are unchanged. Season chips and the episode list below are as built.',
    html: () => `${hero(series, 'Resume S2·E4 <span style="font-weight:400">31 min left</span>', { series: true })}<div class="sheet"><section><div class="sec-t"><div class="chips">${['Season 1', 'Season 2', 'Season 3', 'Specials'].map((s, i) => `<button aria-pressed="${i === 1}">${s}</button>`).join('')}</div><span>10 episodes</span></div>
      <ul class="eps">${series.eps.map(([t, m, p], i) => `<li class="ep${p === 1 ? ' watched' : ''}"><span class="n">${i + 1}</span><div class="th art" style="--h:${128 + i * 9}">${p > 0 && p < 1 ? `<i class="bar"><i style="width:${p * 100}%"></i></i>` : ''}</div><div><b>${t}</b></div><span class="m">${m} min</span></li>`).join('')}</ul></section></div>`,
  },
}

const state = { layout: 'A' }
function draw() {
  const L = layouts[state.layout], keep = scrollY
  document.getElementById('layout').innerHTML = Object.entries(layouts).map(([k, l]) => `<button aria-pressed="${k === state.layout}" data-l="${k}">${l.name}</button>`).join('')
  document.getElementById('note').textContent = L.note
  document.getElementById('stage').innerHTML = L.html()
  scrollTo(0, keep)
  history.replaceState(null, '', `#${state.layout}`)
}
document.addEventListener('click', (e) => {
  const t = e.target.closest('[data-l],[data-v],[data-a],[data-s],[data-open]')
  if (!t) { if (open) { open = null; draw() } return }
  const d = t.dataset
  if (d.open) open = open === d.open ? null : d.open
  else if (d.l) { state.layout = d.l; open = null }
  else {
    if (d.v !== undefined) { sel.v = +d.v; sel.a = 0; sel.s = -1 }
    else if (d.a !== undefined) sel.a = +d.a
    else if (d.s !== undefined) sel.s = +d.s
    open = null
  }
  e.preventDefault()
  draw()
})
document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && open) { open = null; draw() } })
document.getElementById('gaps').onchange = (e) => document.body.classList.toggle('gaps', e.target.checked)
if (/^#[ABCS]$/.test(location.hash)) state.layout = location.hash[1]
draw()
