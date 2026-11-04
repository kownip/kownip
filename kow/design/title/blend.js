// Mock-up only. Fixtures are shaped like moss's Series / Season / EpisodeListItem / Progress.
// File details come from Movie/Episode `files` and tracks. No cast, crew or trailers: the API has none.
const play = '<svg viewBox="0 0 24 24"><path d="M7 4.5v15l13-7.5z"/></svg>'
const I = (d) => `<svg class="ic" viewBox="0 0 24 24">${d}</svg>`
const ico = {
  play: I('<path d="M7 5v14l12-7z"/>'), restart: I('<path d="M4 12a8 8 0 1 0 3-6.2M4 4v4h4"/>'), check: I('<path d="m5 12 5 5 9-10"/>'),
  down: I('<path d="M12 4v11m-5-4 5 5 5-5M5 20h14"/>'), info: I('<circle cx="12" cy="12" r="9"/><path d="M12 11v5M12 8v.5"/>'), file: I('<path d="M7 3h7l5 5v13H7z"/><path d="M14 3v5h5"/>'),
  cc: I('<rect x="3" y="6" width="18" height="12" rx="3"/><path d="M10.5 10.2a2 2 0 1 0 0 3.6M16.5 10.2a2 2 0 1 0 0 3.6"/>'), blank: I(''),
  plus: I('<path d="M12 5v14M5 12h14"/>'), dots: I('<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>'), list: I('<path d="M4 7h16M4 12h16M4 17h10"/>'),
}
const series = { title: 'Orchard Cycle', year: 2023, status: 'Continuing', rating: 'TV-MA', genres: ['Drama', 'Mystery'], network: 'Northlight', score: '8.4', h: 128,
  tagline: 'Every harvest has a price.', overview: 'When a failing cider estate is inherited by its estranged daughter, the family secrets buried between the rows begin to surface, one season at a time.' }
const seasons = [{ n: 1, c: 8 }, { n: 2, c: 10 }, { n: 3, c: 6 }, { n: 0, c: 2, name: 'Specials' }]
const base = [
  ['The Inheritance', 'Mara returns to the estate for the reading of her father’s will and finds the cellar door painted shut.', 58],
  ['Windfall', 'A storm brings down the oldest trees. The workers ask who will pay them.', 52],
  ['Rootstock', 'Mara searches the ledgers and finds a name she does not know.', 55],
  ['The Pressing', 'Harvest begins early. Someone is selling fruit under the estate’s label.', 54],
  ['Lees', 'A visit from the bank, and an old friend who stays too long.', 49],
  ['Graft', 'Two orchards, one boundary, and a map that was never filed.', 57],
  ['Cold Store', 'The cellar is finally opened.', 61],
  ['Last of the Year', 'The first frost, and the first honest conversation in the house.', 63],
  ['Cider Week', 'The festival arrives, and so does the buyer.', 52],
  ['Season Press', 'Everything that was buried gets pressed.', 66],
]
// Season 2 is the one being watched: 1-2 watched, 3 part-watched, 4 current.
const epsOf = (s) => base.slice(0, seasons.find((x) => x.n === s).c).map(([title, d, min], i) => {
  const p = s === 1 ? 1 : s === 2 ? [1, 1, 0.6, 0.42][i] ?? 0 : 0
  return { s, n: i + 1, title, d, min, p, cur: s === 2 && i === 3 }
})
const cur = epsOf(2)[3]
const code = (e) => `S${e.s}·E${e.n}`
const left = (e) => `${Math.round(e.min * (1 - e.p))} min left`
const bar = (p) => (p > 0 && p < 1 ? `<i class="bar"><i style="width:${p * 100}%"></i></i>` : '')
const hue = (e) => 128 + e.n * 9 + e.s * 20
const facts = `<div class="facts"><span>${series.year}</span><i>·</i><span class="cr">${series.rating}</span><i>·</i><span>${series.genres.join(', ')}</span><i>·</i><span>3 seasons</span><i>·</i><span>${series.status}</span><i>·</i><span>★ ${series.score}</span></div>`

const resumeBtn = `<button class="btn primary">${play}Resume ${code(cur)}</button>`
const heroActs = (primary) => `<div class="actions">${primary}<button class="btn round quiet" data-material="control" aria-label="Mark watched">${ico.check}</button><button class="btn round quiet" data-material="control" data-menu="show" aria-haspopup="menu" aria-expanded="false" aria-label="More about the show">${ico.dots}</button></div>`
const nowCard = (v) => `<div class="now"><div class="th art" style="--h:${hue(cur)}">${bar(cur.p)}</div>
  <div><p class="tag">Continue watching · ${code(cur)}</p><b>${cur.title}</b><p class="d">${cur.d}</p><p class="left">${left(cur)}</p></div>
  <div class="acts">${resumeBtn}${v === 2 ? '' : `<button class="btn round quiet" data-material="control" data-menu="ep:2:4" aria-haspopup="menu" aria-expanded="false" aria-label="More for this episode">${ico.dots}</button>`}</div></div>`
const chip = `<button class="chip"><span class="th art" style="--h:${hue(cur)}">${bar(cur.p)}</span><span style="color:inherit"><b>Resume ${code(cur)} · ${cur.title}</b><span>${left(cur)}</span></span>${play}</button>`

const artBg = (h) => `linear-gradient(160deg, hsl(${h} 45% 34%), hsl(${h + 40} 40% 14%))`
const key = (e) => `${e.s}:${e.n}`
const playLabel = (e) => (e.p === 1 ? 'Play again' : e.p > 0 ? 'Continue' : 'Play')
const SUBS = { English: 'EN', French: 'FR', Spanish: 'ES', Off: 'Off' }
const ibtn = (icon, tip, attrs = '') => `<button class="ibtn quiet" data-material="control" data-tip="${tip}" aria-label="${tip}" ${attrs}>${icon}</button>`
const subsBtn = () => `<button class="ibtn subs quiet" data-material="control" data-tip="Subtitles: ${state.subs}" aria-label="Subtitles: ${state.subs}" data-menu="subs" aria-haspopup="menu" aria-expanded="false">${ico.cc}<span>${SUBS[state.subs]}</span></button>`
const tools = (e, which) => {
  const k = key(e), part = e.p > 0 && e.p < 1
  const t = {
    restart: part || e.p === 1 ? ibtn(ico.restart, 'Play from beginning', `data-play="${k}" data-from="0"`) : '',
    watched: ibtn(e.p === 1 ? ico.restart : ico.check, e.p === 1 ? 'Mark as unwatched' : 'Mark as watched', 'data-watch'),
    subs: subsBtn(),
    file: ibtn(ico.file, 'File info', `data-act="file" data-s="${e.s}" data-n="${e.n}"`),
  }
  return which.map((w) => t[w]).join('')
}
const AIRED = (e) => `Aired Mar ${10 + e.n}, 2024 · ${e.min} min · ${series.rating}`
const SPECS = '1080p · H.264 · AC-3 5.1'
const playBtn = (e) => `<button class="btn primary sm" data-play="${key(e)}">${play}${playLabel(e)}${e.p > 0 && e.p < 1 ? `<span class="left">${left(e)}</span>` : ''}</button>`
// Each style says where the one copy of each fact goes. Time left lives with the play button; progress lives on the image.
const CARDS = {
  1: { name: '1 · Toolbar', note: 'Play, then four icons in one line, then the playback line. The plainest: everything you can do sits together, the specs close the card.',
    more: (e) => `<div class="acts"><span class="grp">${playBtn(e)}</span><span class="grp">${tools(e, ['restart', 'watched', 'subs', 'file'])}</span></div><p class="specs">${SPECS}</p>` },
  2: { name: '2 · Icons by the title', note: 'The icons move up beside the title, so the card’s lower half is just Play and the specs. Quietest at rest; the icons are away from the primary action.',
    tools: (e) => tools(e, ['restart', 'watched', 'subs', 'file']),
    more: (e) => `<div class="acts">${playBtn(e)}</div><p class="specs">${SPECS}</p>` },
  3: { name: '3 · Footer strip', note: 'Play with restart, mark watched and subtitles beside it; a hairline footer carries the playback line. File info lives only in the episode’s ⋯ menu.',
    more: (e) => `<div class="acts"><span class="grp">${playBtn(e)}</span><span class="grp">${tools(e, ['restart', 'watched', 'subs'])}</span></div><div class="foot"><p class="specs">${SPECS}</p></div>` },
  4: { name: '4 · Play under the image', note: 'The labelled Play button sits under the thumbnail, so the picture column is the “watch” column and the text column is only about the episode. Icons sit by the title; specs close the text.',
    under: (e) => playBtn(e),
    tools: (e) => tools(e, ['restart', 'watched', 'subs', 'file']),
    more: () => `<p class="specs">${SPECS}</p>` },
}
const row = (e) => {
  const sel = state.sel === key(e), part = e.p > 0 && e.p < 1, C = CARDS[state.card]
  return `<li class="er c${state.card}${e.p === 1 ? ' watched' : ''}${sel ? ' sel' : ''}" data-ep="${key(e)}" ${e.cur ? 'id="cur"' : ''}>
  <span class="n">${e.n}</span>
  <div class="thc"><button class="th" data-material="tile" data-play="${key(e)}" style="background:${artBg(hue(e))}" aria-label="Play ${e.title}">${bar(e.p)}<span class="glass-play" data-material="control" aria-hidden="true">${play}</span></button>${C.under ? `<div class="under">${C.under(e)}</div>` : ''}</div>
  <div class="txt">${C.tools ? `<div class="tools" role="group" aria-label="Episode actions">${C.tools(e)}</div>` : ''}<button class="pick" aria-expanded="${sel}"><span class="eyebrow">${AIRED(e)}</span><b>${e.title}</b><span class="d">${e.d}</span></button>
    <div class="more"><div class="more-in">${C.more(e)}</div></div></div>
  <span class="m">${e.min} min${part ? `<em>${left(e)}</em>` : ''}</span>
  <button class="kebab quiet" data-material="control" data-menu="ep:${e.s}:${e.n}" aria-haspopup="menu" aria-expanded="false" aria-label="Actions for episode ${e.n}">${ico.dots}</button></li>`
}

const state = { v: 1, season: 2, sel: null, card: 3, prim: 0, subs: 'English' }
const list = () => `<div class="lhead"><div class="chips" role="group" aria-label="Season">${seasons.map((s) => `<button class="quiet" data-material="control" data-season="${s.n}" aria-pressed="${s.n === state.season}">${s.name || 'Season ' + s.n}</button>`).join('')}</div><span class="meta">${seasons.find((s) => s.n === state.season).c} episodes</span></div>
  <ul class="eps scroll" id="scroll">${epsOf(state.season).map(row).join('')}</ul>`

const variants = {
  1: { name: '1 · Beside', note: 'The card sits inside the hero, to the right of the show copy: the first screen answers both “what is this” and “where was I”. Thumbnail with resume bar, episode summary, Resume, and a ⋯ for that episode. Strong first screen; the hero gets busy on narrow windows, where the card drops under the copy.',
    html: () => `<section class="hero"><div class="art" style="--h:${series.h}"></div><div class="hero-in"><div class="hero-copy"><p class="tagline">${series.tagline}</p><h1>${series.title}</h1>${facts}<p class="lede">${series.overview}</p>${heroActs(`<button class="btn">${ico.plus}My list</button>`)}</div>${nowCard(1)}</div></section><div class="body">${list()}</div>` },
  2: { name: '2 · Strip', note: 'A wide card that overlaps the bottom of the hero, as in C. The hero stays about the show; the strip is the one obvious thing to click. Most room for the episode summary, and the clearest hierarchy; it costs about 120px of height before the list starts.',
    html: () => `<section class="hero"><div class="art" style="--h:${series.h}"></div><div class="hero-in"><div class="hero-copy"><p class="tagline">${series.tagline}</p><h1>${series.title}</h1>${facts}<p class="lede">${series.overview}</p>${heroActs(`<button class="btn">${ico.plus}My list</button>`)}</div></div></section>${nowCard(2)}<div class="body" style="padding-top:26px">${list()}</div>` },
  3: { name: '3 · Resume chip', note: 'No separate card: the primary button carries the episode, with a thumbnail, its code and title, and time left. The list below highlights nothing special. Lightest option, keeps the hero clean; the episode’s summary is only in the list.',
    html: () => `<section class="hero"><div class="art" style="--h:${series.h}"></div><div class="hero-in"><div class="hero-copy"><p class="tagline">${series.tagline}</p><h1>${series.title}</h1>${facts}<p class="lede">${series.overview}</p>${heroActs(chip)}</div></div></section><div class="body">${list()}</div>` },
  4: { name: '4 · In the list', note: 'The current episode is the list’s expanded row: bigger thumbnail, full summary, Resume. Nothing is repeated, and the list opens scrolled so that row sits near the top. The hero stays purely about the show. Fewest parts; the answer to “where was I” depends on the list, below the hero.',
    html: () => `<section class="hero"><div class="art" style="--h:${series.h}"></div><div class="hero-in"><div class="hero-copy"><p class="tagline">${series.tagline}</p><h1>${series.title}</h1>${facts}<p class="lede">${series.overview}</p>${heroActs(resumeBtn)}</div></div></section><div class="body" style="padding-top:26px">${list()}</div>` },
}

/* ---- scroller fades and the on-load position ---- */
function fades() {
  const el = document.getElementById('scroll')
  if (!el) return
  const set = () => {
    el.toggleAttribute('data-top', el.scrollTop > 4)
    el.toggleAttribute('data-end', el.scrollTop + el.clientHeight < el.scrollHeight - 4)
  }
  el.addEventListener('scroll', set, { passive: true })
  const at = el.querySelector('#cur')
  // Current episode a little under the top edge, so the fade above it shows there is more above.
  const pick = state.sel ? el.querySelector(`[data-ep="${state.sel}"]`) : at
  el.scrollTop = pick ? Math.max(0, pick.offsetTop - 44) : 0
  set()
}

/* ---- menus ---- */
const menu = document.getElementById('menu')
const items = (kind, e) => kind === 'subs'
  ? [...Object.keys(SUBS).filter((k) => k !== 'Off'), 'Off'].map((k) => [k === state.subs ? 'check' : 'blank', k, `sub:${k}`])
  : kind === 'show'
  ? [['list', 'Show details and files…', 'info'], ['plus', 'Add to My list'], ['check', 'Mark series watched'], '-', ['down', 'Download season 2', 'soon']]
  : [['play', e.p > 0 && e.p < 1 ? 'Continue' : 'Play'], ['restart', 'Play from beginning'], [e.p === 1 ? 'restart' : 'check', e.p === 1 ? 'Mark as unwatched' : 'Mark as watched'], '-', ['down', 'Download', 'soon'], '-', ['info', 'Episode info', 'info'], ['file', 'File info…', 'file']]
function openMenu(btn) {
  const [kind, s, n] = btn.dataset.menu.split(':')
  const e = kind === 'ep' ? epsOf(+s)[+n - 1] : null
  menu.innerHTML = items(kind, e).map((it) => it === '-' ? '<hr>' : `<button role="menuitem" data-act="${it[2] || ''}" data-s="${s || ''}" data-n="${n || ''}">${ico[it[0]]}${it[1]}${it[2] === 'soon' ? '<small>Soon</small>' : ''}</button>`).join('')
  menu.hidden = false
  const r = btn.getBoundingClientRect(), w = menu.offsetWidth, h = menu.offsetHeight
  menu.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, r.right - w))}px`
  menu.style.top = `${r.bottom + h + 12 > innerHeight ? Math.max(8, r.top - h - 6) : r.bottom + 6}px`
  document.querySelectorAll('[aria-expanded=true]').forEach((b) => b.setAttribute('aria-expanded', 'false'))
  btn.setAttribute('aria-expanded', 'true')
  menu.querySelector('button')?.focus()
}
const closeMenu = () => { menu.hidden = true; document.querySelectorAll('[data-menu][aria-expanded=true]').forEach((b) => b.setAttribute('aria-expanded', 'false')) }
function setSubs(name) {
  state.subs = name
  document.querySelectorAll('.ibtn.subs').forEach((b) => { b.dataset.tip = b.ariaLabel = `Subtitles: ${name}`; b.querySelector('span').textContent = SUBS[name] })
  toast(name === 'Off' ? 'Subtitles off' : `Subtitles: ${name}`)
}
const dlg = document.getElementById('info')
function showInfo(act, s, n) {
  const e = s ? epsOf(+s)[+n - 1] : null
  dlg.innerHTML = act === 'file'
    ? `<h3>File info</h3><p class="sub">${series.title} · ${code(e)} · ${e.title}</p><dl class="kv"><dt>File</dt><dd>Orchard.Cycle.S0${e.s}E0${e.n}.1080p.mkv</dd><dt>Container</dt><dd>Matroska</dd><dt>Video</dt><dd>1080p · H.264 · 8 Mbps</dd><dt>Audio</dt><dd>English 5.1 (AC-3) · French 2.0 (AAC)</dd><dt>Subtitles</dt><dd>English, French, Spanish</dd><dt>Size</dt><dd>2.9 GB</dd><dt>Playback</dt><dd>Direct play in this browser: no</dd></dl>`
    : act === 'info' && e
      ? `<h3>${e.title}</h3><p class="sub">${series.title} · ${code(e)} · ${e.min} min</p><p style="margin-bottom:18px">${e.d}</p>`
      : `<h3>${series.title}</h3><p class="sub">Show details</p><dl class="kv"><dt>Network</dt><dd>${series.network}</dd><dt>Status</dt><dd>${series.status}</dd><dt>First aired</dt><dd>2023-03-02</dd><dt>Library</dt><dd>Shows</dd><dt>Files</dt><dd>26 episodes · 71 GB</dd><dt>Match</dt><dd>Matched · TMDB</dd></dl>`
  dlg.insertAdjacentHTML('beforeend', '<form method="dialog"><button class="btn sm">Close</button></form>')
  dlg.showModal()
}
document.addEventListener('click', (ev) => {
  const t = ev.target.closest('button')
  if (!t) { if (!ev.target.closest('#menu')) closeMenu(); return }
  if (t.dataset.menu) { !menu.hidden && t.getAttribute('aria-expanded') === 'true' ? closeMenu() : openMenu(t); return }
  if (t.closest('#menu')) { const { act, s, n } = t.dataset; closeMenu(); if (act === 'info' || act === 'file') showInfo(act, s, n); else if (act?.startsWith('sub:')) setSubs(act.slice(4)); return }
  closeMenu()
  if (t.dataset.season) { state.season = +t.dataset.season; state.sel = state.v === 4 && state.season === 2 ? '2:4' : null; draw(false) }
})
document.addEventListener('keydown', (e) => { if (e.key === 'Escape') closeMenu() })

/* ---- hover tip: one fixed element, so the scroller's clipping never cuts it ---- */
const tip = document.getElementById('tip')
const showTip = (el) => {
  tip.textContent = el.dataset.tip; tip.hidden = false
  const r = el.getBoundingClientRect(), w = tip.offsetWidth, h = tip.offsetHeight
  tip.style.left = `${Math.max(8, Math.min(innerWidth - w - 8, r.left + r.width / 2 - w / 2))}px`
  tip.style.top = `${r.top - h - 8 < 8 ? r.bottom + 8 : r.top - h - 8}px`
}
document.addEventListener('pointerover', (e) => { const b = e.target.closest('[data-tip]'); if (b && e.pointerType !== 'touch' && b.getAttribute('aria-expanded') !== 'true') showTip(b) })
document.addEventListener('pointerout', (e) => { if (e.target.closest('[data-tip]')) tip.hidden = true })
document.addEventListener('focusin', (e) => { const b = e.target.closest('[data-tip]'); if (b && e.target.matches(':focus-visible')) showTip(b) })
document.addEventListener('focusout', () => { tip.hidden = true })
document.addEventListener('pointerdown', () => { tip.hidden = true })

/* ---- play (mock), selecting an episode ---- */
const toastEl = document.getElementById('toast')
let toastTimer = 0
function toast(msg) {
  toastEl.textContent = msg; toastEl.hidden = false
  clearTimeout(toastTimer); toastTimer = setTimeout(() => { toastEl.hidden = true }, 2200)
}
function select(id) {
  if (state.sel === id) return
  state.sel = id
  document.querySelectorAll('.er').forEach((li) => {
    const on = li.dataset.ep === id
    li.classList.toggle('sel', on)
    li.querySelector('.pick').setAttribute('aria-expanded', String(on))
  })
  // keep the opened row in view once it has grown
  const li = document.querySelector(`.er[data-ep="${id}"]`), sc = document.getElementById('scroll')
  setTimeout(() => {
    const top = li.offsetTop - sc.scrollTop
    if (top < 24) sc.scrollTo({ top: li.offsetTop - 24, behavior: 'smooth' })
    else if (top + li.offsetHeight > sc.clientHeight - 24) sc.scrollTo({ top: li.offsetTop + li.offsetHeight - sc.clientHeight + 24, behavior: 'smooth' })
  }, 260)
}
document.addEventListener('click', (ev) => {
  const p = ev.target.closest('[data-play]')
  if (p) { const [s, n] = p.dataset.play.split(':'); const e = epsOf(+s)[+n - 1]; toast(`${p.dataset.from === '0' ? 'Playing from the beginning' : e.p > 0 && e.p < 1 ? 'Continuing' : 'Playing'} ${code(e)} · ${e.title}`); return }
  const li = ev.target.closest('.er')
  if (ev.target.closest('[data-watch]')) { toast('Marked (mock)'); return }
  if (li && !ev.target.closest('.kebab, .ibtn, .under, .more button, #menu')) select(li.dataset.ep)
})
addEventListener('scroll', closeMenu, true)

function draw(full = true) {
  const v = variants[state.v]
  const PRIMS = ['Solid (now)', '1 · Tinted glass', '2 · Frosted white', '3 · Clear glass', '4 · Frosted clear']
  document.getElementById('prim').innerHTML = '<span class="seglab">Primary</span>' + PRIMS.map((n, i) => `<button aria-pressed="${i === state.prim}" data-prim="${i}">${n}</button>`).join('')
  document.documentElement.dataset.prim = state.prim
  document.getElementById('card').innerHTML = '<span class="seglab">Card</span>' + Object.entries(CARDS).map(([k, x]) => `<button aria-pressed="${+k === state.card}" data-card="${k}">${x.name}</button>`).join('')
  document.getElementById('note').textContent = v.note + ' Card style ' + CARDS[state.card].name + ': ' + CARDS[state.card].note
  if (full) {
    const seg = document.getElementById('variant')
    seg.innerHTML = Object.entries(variants).map(([k, x]) => `<button aria-pressed="${+k === state.v}" data-v="${k}">${x.name}</button>`).join('')
    document.getElementById('stage').className = `stage v${state.v}`
    document.getElementById('stage').innerHTML = `<header class="nav" data-material="bar"><span class="brand">KOW</span><nav class="navlinks"><a href="#">Home</a><a href="#" aria-current="page">Shows</a><a href="#">Movies</a></nav></header><div class="herotop"><a class="back quiet" href="#" data-material="control">← Back</a><span class="crumb">Shows › ${series.title}</span></div>${v.html()}`
    history.replaceState(null, '', `#${state.v}`)
  } else {
    document.getElementById('scroll').closest('.body').innerHTML = list()
  }
  fades()
}
document.getElementById('prim').addEventListener('click', (e) => { const k = e.target.dataset?.prim; if (k) { state.prim = +k; draw(false) } })
document.getElementById('card').addEventListener('click', (e) => { const k = e.target.dataset?.card; if (k) { state.card = +k; draw(false) } })
document.getElementById('variant').addEventListener('click', (e) => { const k = e.target.dataset?.v; if (k) { state.v = +k; state.season = 2; state.sel = state.v === 4 ? '2:4' : null; draw() } })
if (/^#[1-4]$/.test(location.hash)) state.v = +location.hash.slice(1)
{ const m = /prim=(\d)/.exec(location.search); if (m) state.prim = +m[1] }
state.sel = state.v === 4 ? '2:4' : null
document.documentElement.setAttribute('data-sheen', '')
/* the pointer's light, as materials/sheen.ts does it for the real pages */
{ let x = -1, y = -1, f = 0
  const paint = () => { f = 0; document.querySelectorAll('[data-material=tile]').forEach((el) => { const r = el.getBoundingClientRect(); const inside = x >= r.left && x <= r.right && y >= r.top && y <= r.bottom; el.toggleAttribute('data-sheen-in', inside); const near = Math.hypot(Math.max(r.left - x, 0, x - r.right), Math.max(r.top - y, 0, y - r.bottom)) < 520; if (near) { el.style.setProperty('--sheen-x', `${Math.round(x - r.left)}px`); el.style.setProperty('--sheen-y', `${Math.round(y - r.top)}px`) } el.style.setProperty('--sheen-o', near ? '1' : '0') }) }
  document.addEventListener('pointermove', (e) => { x = e.clientX; y = e.clientY; f ||= requestAnimationFrame(paint) }, { passive: true })
  addEventListener('scroll', () => { f ||= requestAnimationFrame(paint) }, { passive: true, capture: true }) }
draw()
