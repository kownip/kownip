/* Client Home, three layouts, two skins. One renderer: the layout is ?layout=a|b|c, the skin is
   <html data-skin="tokens|glass">. Chrome comes from helpers that branch on the skin; content (art,
   posters, rows) is identical in both. */
(() => {
  const D = window.KOW_HOME
  const G = document.documentElement.dataset.skin === 'glass'
  const Q = new URLSearchParams(location.search)
  const layout = ['a', 'b', 'c'].includes(Q.get('layout')) ? Q.get('layout') : 'a'
  document.documentElement.dataset.layout = layout
  if (Q.get('gaps') === '1') document.body.classList.add('gaps')
  const app = document.getElementById('app')
  const layer = document.getElementById('layer')
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]))

  const P = {
    globe: '<circle cx="10" cy="10" r="7"/><path d="M3 10h14M10 3c2.5 2.2 2.5 11.8 0 14M10 3c-2.5 2.2-2.5 11.8 0 14"/>',
    search: '<circle cx="9" cy="9" r="5.5"/><path d="M13.2 13.2 17 17"/>',
    plus: '<path d="M10 4.5v11M4.5 10h11"/>',
    play: '<path d="M6.5 4.5v11l9-5.5z" fill="currentColor"/>',
    info: '<circle cx="10" cy="10" r="7"/><path d="M10 9v4.5M10 6.6v.1"/>',
    more: '<circle cx="4.5" cy="10" r=".9" fill="currentColor"/><circle cx="10" cy="10" r=".9" fill="currentColor"/><circle cx="15.5" cy="10" r=".9" fill="currentColor"/>',
    users: '<circle cx="7.5" cy="7.5" r="2.8"/><path d="M2.5 16c.4-2.6 2.5-4 5-4s4.6 1.4 5 4"/><path d="M13 5.2a2.6 2.6 0 0 1 0 4.8M14.5 12.3c1.8.4 2.8 1.7 3 3.7"/>',
    user: '<circle cx="10" cy="7" r="3"/><path d="M4 16.5c.5-3 3-4.5 6-4.5s5.5 1.5 6 4.5"/>',
    home: '<path d="M3.5 9 10 3.5 16.5 9v7a.5.5 0 0 1-.5.5h-3.5v-4.5h-5v4.5H4a.5.5 0 0 1-.5-.5z"/>',
    library: '<rect x="3" y="4" width="4" height="12" rx="1"/><rect x="8.5" y="4" width="3.5" height="12" rx="1"/><path d="m14 5.4 2.4-.7 2 9.8-2.4.7z"/>',
    check: '<path d="m4.5 10.5 3.5 3.5 7.5-8"/>',
    x: '<path d="M5 5l10 10M15 5 5 15"/>',
    server: '<rect x="3.5" y="4" width="13" height="4.5" rx="1.5"/><rect x="3.5" y="11.5" width="13" height="4.5" rx="1.5"/><path d="M6.5 6.2v.1M6.5 13.7v.1"/>',
    list: '<path d="M5.5 3.5h9v13L10 13l-4.5 3.5z"/>',
    admin: '<path d="M10 3 4 5.5v4.2c0 3.4 2.4 6 6 7.3 3.6-1.300 6-3.900 6-7.300V5.5z"/>',
    out: '<path d="M8 4H5a1 1 0 0 0-1 1v10a1 1 0 0 0 1 1h3M12.500 6.500 16 10l-3.500 3.500M16 10H8"/>',
    clock: '<circle cx="10" cy="10" r="6.5"/><path d="M10 6.5V10l2.500 1.500"/>',
    down: '<path d="M10 4v8.500M6.500 9l3.500 3.500L13.500 9M5 16h10"/>',
    cog: '<circle cx="10" cy="10" r="2.600"/><path d="M10 3.500v2M10 14.500v2M3.500 10h2M14.500 10h2M5.400 5.400l1.400 1.400M13.200 13.200l1.400 1.400M14.600 5.400l-1.400 1.400M6.800 13.200l-1.400 1.400"/>',
    alert: '<circle cx="10" cy="10" r="6.500"/><path d="M10 6.800v4M10 13.300v.1"/>',
    sliders: '<path d="M4 6h7M15 6h1M4 14h1M9 14h7"/><circle cx="13" cy="6" r="1.600"/><circle cx="7" cy="14" r="1.600"/>',
    chev: '<path d="m6 8 4 4 4-4"/>',
    pin: '<path d="M7.500 3.500h5l-.8 4.200L14.500 11h-9l2.800-3.300zM10 11v5.500"/>',
    plus2: '<path d="M10 5v10M5 10h10"/>',
    right: '<path d="m8 5 5 5-5 5"/>',
  }
  const ic = n => `<svg class="ic" viewBox="0 0 20 20" aria-hidden="true">${P[n]}</svg>`
  const mark = '<svg class="mark" viewBox="0 0 24 24" aria-hidden="true"><rect x="2" y="2" width="20" height="20" rx="6" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M8.500 7v10M8.500 12l5.500-5M10.500 11l4 6" fill="none" stroke="currentColor" stroke-width="1.500" stroke-linecap="round"/><circle cx="17.500" cy="7.500" r="1.600" fill="var(--accent)"/></svg>'

  /* ---------- chrome helpers (the only place the skins differ) ---------- */
  const iconBtn = (act, label, icon, o = {}) => G
    ? `<button class="gl ${o.cls || ''}" data-glass="circle" data-d="${o.d || 45}" data-act="${act}" ${o.id ? `data-id="${o.id}"` : ''} aria-label="${label}">${ic(icon)}</button>`
    : `<button class="icon-btn ${o.cls || ''}" data-act="${act}" ${o.id ? `data-id="${o.id}"` : ''} aria-label="${label}" title="${label}">${ic(icon)}${o.dot ? '<i class="pdot"></i>' : ''}</button>`
  const pillBtn = (act, label, icon, o = {}) => G
    ? `<button class="gl pill ${o.lg ? 'lg' : ''} ${o.primary ? 'is-primary' : ''} ${o.cls || ''}" data-glass="pill" data-d="${o.lg ? 56 : 45}" ${o.primary ? 'data-tint="0.34"' : ''} data-act="${act}" ${o.id ? `data-id="${o.id}"` : ''}>${icon ? ic(icon) : ''}<span class="lbl">${label}</span></button>`
    : `<button class="btn ${o.lg ? 'lg' : ''} ${o.primary ? 'primary' : ''} ${o.cls || ''}" data-act="${act}" ${o.id ? `data-id="${o.id}"` : ''}>${icon ? ic(icon) : ''}<span class="lbl">${label}</span></button>`
  /* a plain button for use inside a pane (menus, the sheet): never glass on glass */
  const plainBtn = (act, label, icon, o = {}) =>
    `<button class="btn ${o.primary ? 'primary' : ''} ${o.cls || ''}" data-act="${act}" ${o.id ? `data-id="${o.id}"` : ''} ${o.disabled ? 'disabled' : ''}>${icon ? ic(icon) : ''}<span class="lbl">${label}</span></button>`
  const paneAttrs = (kind, mat, r) => G ? `data-glass="${kind}" data-r="${r || 24}"` : `data-material="${mat}"`
  const barAttrs = () => G ? '' : 'data-material="bar"'

  /* ---------- small pieces ---------- */
  const badge = t => t.status === 'offline' ? '<i class="pill warn" data-needs="cluster availability">Offline</i>'
    : t.status === 'requested' ? '<i class="pill">Requested</i>' : ''
  const sub = t => [t.year, D.runtime(t)].filter(Boolean).join(' · ')
  const poster = t => `<button class="card poster ${t.status !== 'available' ? 'dim' : ''}" data-act="open" data-id="${t.id}" aria-label="${esc(t.title)}, ${t.year}">
    <span class="art" style="${D.art(t)}"><b>${esc(t.title)}</b>${badge(t)}</span>
    <span class="cap"><span class="t">${esc(t.title)}</span><span class="d">${sub(t)}</span></span></button>`
  const bar = t => `<span class="bar"><i style="width:${Math.round(t.resume.pos * 100)}%"></i></span>`
  const land = t => `<button class="card land" data-act="open" data-id="${t.id}" aria-label="Resume ${esc(t.title)}">
    <span class="art" style="${D.art(t, true)}"><b>${esc(t.title)}</b>${bar(t)}</span>
    <span class="cap"><span class="t">${esc(t.title)}</span><span class="d">${[D.epLabel(t), D.minLeft(t)].filter(Boolean).join(' · ')}</span></span></button>`
  const MAX_ROW = 8 // max_horizontal_display_count: cards shown before the row ends in a "Browse all" card
  const browseCard = (name, attrs) => `<button class="card poster ask" ${attrs} aria-label="Browse all from ${esc(name)}"><span class="art">${ic('right')}<b>Browse all<br>from ${esc(name)}</b></span><span class="cap"><span class="t">&nbsp;</span><span class="d">&nbsp;</span></span></button>`
  const shelf = (title, items, o = {}) => {
    const end = o.lib ? browseCard(title, `data-act="lib" data-lib="${o.lib}"`) : o.coll ? browseCard(title, `data-act="coll-all" data-name="${esc(title)}"`) : ''
    return `<section class="shelf ${o.land ? 'is-land' : ''}"><header><h2 ${o.coll ? 'data-needs="collections"' : ''}>${title}</h2></header><div class="row">${items.slice(0, MAX_ROW).join('')}${end}</div></section>`
  }

  /* Navigation. Core: Home, Libraries, Search, Watch party. Then the user's pinned hubs (saved filters over tags).
     ?nav=bar shows pinned views inline; ?nav=menu folds them into one "Hubs" menu. */
  const curView = () => S.view && D.views.find(v => v.id === S.view)
  const navBtn = (on, act, attrs, label, extra = '') => `<button class="${on ? 'on' : ''}" data-act="${act}" ${attrs} ${on ? 'aria-current="page"' : ''}>${label}${extra}</button>`
  const navSeg = () => {
    const home = S.lib === 'all' && !S.view
    const core = navBtn(home, 'lib', 'data-lib="all"', 'Home') + navBtn(S.lib !== 'all' && !S.view, 'libmenu', 'aria-haspopup="menu"', 'Browse', ic('chev'))
    const pins = D.views.filter(v => v.pinned).map(v => navBtn(S.view === v.id, 'view', `data-id="${v.id}"`, v.name)).join('')
    return `<nav class="seg" ${paneAttrs('pill-pane', 'control', 999)} aria-label="Main"><div class="seg-in">${core}<i class="sep"></i>${pins}</div></nav>`
  }
  const topbar = () => `<header class="top" ${barAttrs()}>
    <a class="brand" href="#" aria-label="KOW home">${mark}<span class="wm">KOW</span></a>
    ${navSeg()}
    ${iconBtn('search', 'Search', 'search', { cls: 'nav-search' })}
    <div class="tools">
      ${iconBtn('party', 'Watch party', 'users', { dot: D.together.length > 0 })}
      ${iconBtn('avatar', 'Account', 'user', { cls: 'me' })}
    </div></header>`
  const tagChips = v => `<p class="tagrow" data-needs="filters, hubs">${v.kind ? `<span class="tg kind">${v.kind === 'movie' ? 'Movies' : 'TV shows'}</span>` : ''}${v.tags.map(g => `<span class="tg">${esc(g)}</span>`).join('')}<button class="tg add" data-act="addtag">${ic('plus2')}Add filter</button></p>`
  function viewPage(id) {
    const v = D.views.find(x => x.id === id), items = D.matchView(v)
    return `<section class="libpage"><header class="libhead viewhead"><div><h1>${esc(v.name)}</h1><p>${items.length} ${items.length === 1 ? 'title' : 'titles'} <span class="dot">·</span> a hub</p>${tagChips(v)}</div>
      ${plainBtn('pin-toggle', v.pinned ? 'Pinned' : 'Pin to navigation', 'pin', { id: v.id, cls: v.pinned ? 'is-pinned' : '' })}</header>
      ${items.length ? `<div class="grid">${items.map(poster).join('')}</div>` : '<p class="empty">Nothing matches these tags yet.</p>'}</section>`
  }
  const personalNote = () => { const l = D.libraries.find(x => x.id === D.personalNew.lib); return `<p class="quiet" data-needs="per-library new since last visit">${ic('library')}<span>${D.personalNew.n} new clips in <b>${l.name}</b> from ${D.personalNew.who}</span><button class="link" data-act="lib" data-lib="${l.id}">Open</button></p>` }

  /* ---------- state ---------- */
  const S = { view: null, demo: new URLSearchParams(location.search).get('states') === '1', chip: 'all', lib: 'all', focus: D.continueWatching[0].id, tab: 'continue', requested: new Set(['r1']), size: localStorage.getItem('kow-card-size') || 'medium' }
  document.documentElement.dataset.size = S.size // needs moss: per-user preference

  /* ---------- layout A: billboard ---------- */
  function heroTitle() { return D.continueWatching[0] }
  function layoutA() {
    const t = heroTitle(), r = t.resume
    const mine = D.together.find(x => x.title === t.title)
    const home = S.lib === 'all' && !S.view
    const rows = S.view ? viewPage(S.view) : S.lib === 'all'
      ? [shelf('Continue watching', D.continueWatching.map(land), { land: true }),
         shelf('Just added', D.recent.map(poster), {}),
         ...D.collections.map(c => shelf(c.name, c.items.map(poster), { coll: true })),
         ...D.libraries.filter(l => !l.personal).map(l => shelf(l.name, D.inLibrary.filter(x => x.lib === l.id).map(poster), { lib: l.id }))].join('')
      : libGrid(S.lib)
    const hero = home ? `<section class="billboard" aria-label="Resume ${esc(t.title)}">
      <div class="art" style="${D.art(t, true)}"></div><div class="scrim"></div>
      <div class="copy">
        <p class="eyebrow">Continue watching</p>
        <h1>${esc(t.title)}</h1>
        <p class="meta">${D.epLabel(t)} “${esc(r.name)}” <span class="dot">·</span> ${t.year} <span class="dot">·</span> ${t.rating} <span class="dot">·</span> <span data-needs="media at title level">2160p HDR10</span></p>
        <p class="left"><span class="bar wide"><i style="width:${Math.round(r.pos * 100)}%"></i></span><span>${r.left_min} min left</span></p>
        <div class="actions">
          ${pillBtn('play', `Resume<span class="ep"> ${D.epLabel(t)}</span>`, 'play', { primary: true, lg: true, id: t.id })}
          ${pillBtn('open', 'Details', 'info', { lg: true, id: t.id, cls: 'sm-icon' })}
          ${iconBtn('more', 'More actions', 'more', { id: t.id, d: 55 })}
        </div>
        ${mine ? `<p class="together" data-needs="watch together"><span class="live"></span>${mine.who} is watching ${mine.ep} <button class="link" data-act="join">Join</button></p>` : ''}
      </div></section>` : ''
    return `${topbar()}<main class="a ${home ? '' : 'plain'}">${hero}<div class="shelves">${rows}${home ? personalNote() : ''}</div></main>`
  }

  function libGrid(id) {
    const l = D.libraries.find(x => x.id === id)
    const items = D.inLibrary.filter(t => t.lib === id)
    const off = items.filter(t => t.status !== 'available').length
    return `<section class="libpage"><header class="libhead"><h1>${l.name}</h1><p>${items.length} titles <span class="dot">·</span> <span data-needs="cluster per library">stored on ${l.cluster}</span>${off ? ` <span class="dot">·</span> ${off} offline` : ''}</p></header>
      <div class="grid">${items.map(poster).join('')}</div></section>`
  }

  /* ---------- layout B: spaces ---------- */
  function tileLib(l) {
    const items = D.inLibrary.filter(t => t.lib === l.id)
    const off = items.filter(t => t.status !== 'available').length
    const fan = items.slice(0, 3).map((t, i) => `<span class="f f${i}" style="${D.art(t)}"></span>`).join('')
    return `<button class="tile ${S.lib === l.id ? 'on' : ''}" data-act="lib" data-lib="${l.id}" ${G ? '' : 'data-material="tile"'} aria-pressed="${S.lib === l.id}">
      <span class="fan">${fan}</span>
      <span class="plate" ${G ? 'data-glass="pane" data-r="18"' : ''}><b>${l.name}</b><span>${items.length} ${items.length === 1 ? 'title' : 'titles'} <span class="dot">·</span> <span data-needs="cluster per library">${l.cluster}</span>${off ? ` <i class="pill warn">${off} offline</i>` : ''}</span></span></button>`
  }
  function layoutB() {
    const resume = D.continueWatching.map(t => `<button class="rrow" data-act="open" data-id="${t.id}">
      <span class="thumb" style="${D.art(t, true)}">${bar(t)}</span>
      <span class="rt"><b>${esc(t.title)}</b><span>${[D.epLabel(t), D.minLeft(t)].filter(Boolean).join(' · ')}</span></span>
      <span class="go" aria-hidden="true">${ic('play')}</span></button>`).join('')
    const view = curView()
    const sel = view ? D.matchView(view) : S.lib === 'all' ? D.recent : D.inLibrary.filter(t => t.lib === S.lib)
    const ttl = view ? view.name : S.lib === 'all' ? 'Just added' : D.libraries.find(l => l.id === S.lib).name
    return `${topbar()}<main class="b">
      <section class="tiles" aria-label="Your libraries">${D.libraries.filter(l => !l.personal).map(tileLib).join('')}</section>
      <div class="cols">
        <section class="resume"><header><h2>Pick up where you left off</h2></header>
          <div class="rlist" ${G ? '' : 'data-material="panel"'}>${resume}</div>
          <p class="together" data-needs="watch together"><span class="live"></span>Mika is watching Ashfall Tapes S2 E3 <button class="link" data-act="join">Join</button></p>
        </section>
        <section class="wall"><header><h2>${ttl}</h2>${view ? tagChips(view) : ''}${S.lib !== 'all' || view ? `<button class="more" data-act="lib" data-lib="all">Show recent</button>` : ''}</header>
          <div class="grid">${sel.map(poster).join('')}</div>${S.lib === 'all' && !view ? personalNote() : ''}</section>
      </div></main>`
  }

  /* ---------- layout C: lean back (TV) ---------- */
  const tabs = { continue: ['Continue', () => D.continueWatching], new: ['New', () => D.recent] }
  D.views.filter(v => v.pinned).forEach(v => { tabs[v.id] = [v.name, () => D.matchView(v)] })
  const chips = t => `<p class="chips" data-needs="media at title level">${[t.media.video.replace('HEVC ', '').replace('H.264 ', ''), t.media.audio[0].split(' ').slice(0, 2).join(' '), t.media.subs.length ? `${t.media.subs.length} subtitle${t.media.subs.length > 1 ? 's' : ''}` : 'No subtitles'].map(c => `<span>${esc(c)}</span>`).join('')}</p>`
  function tvInfo(t) {
    const r = t.resume
    return `<p class="eyebrow">${t.resume ? 'Continue watching' : 'Recently added'}</p>
      <h1>${esc(t.title)}</h1>
      <p class="meta">${[t.kind === 'series' ? 'Series' : 'Movie', t.year, t.rating, t.genres.slice(0, 2).join(', ')].filter(Boolean).join(' · ')}</p>
      ${chips(t)}
      <p class="ov">${esc(t.overview)}</p>
      <div class="actions">
        ${pillBtn('play', r ? `Resume<span class="ep"> ${D.epLabel(t)}</span>` : 'Play', 'play', { primary: true, lg: true, id: t.id })}
        ${pillBtn('open', 'Details', 'info', { lg: true, id: t.id, cls: 'sm-icon' })}
        ${iconBtn('together', 'Watch together', 'users', { id: t.id, d: 55 })}
      </div>`
  }
  function layoutC() {
    const t = D.byId[S.focus]
    const items = tabs[S.tab][1]()
    const dock = items.map(x => `<button class="card poster ${x.id === S.focus ? 'on' : ''}" data-act="focus" data-id="${x.id}" aria-label="${esc(x.title)}"><span class="art" style="${D.art(x)}"><b>${esc(x.title)}</b>${x.resume ? bar(x) : ''}${badge(x)}</span></button>`).join('')
    const rail = [['home', 'home', 'Home', true], ['library', 'lib', 'Libraries'], ['search', 'search', 'Search'], ['users', 'together', 'Together'], ['user', 'avatar', 'Account']]
      .map(([i, a, l, on]) => `<button class="${on ? 'on' : ''}" data-act="${a}" aria-label="${l}" title="${l}">${ic(i)}</button>`).join('')
    return `<main class="c">
      <div class="art" style="${D.art(t, true)}"></div><div class="scrim"></div>
      <nav class="rail" ${paneAttrs('pane', 'rail', 30)} data-r="30" aria-label="Main">${mark}${rail}</nav>
      <section class="info" aria-live="polite">${tvInfo(t)}</section>
      <section class="dock">
        <nav class="seg" ${paneAttrs('pill-pane', 'control', 999)} aria-label="Shelves"><div class="seg-in">${Object.entries(tabs).map(([k, [n]]) => `<button class="${k === S.tab ? 'on' : ''}" data-act="tab" data-tab="${k}">${n}</button>`).join('')}</div></nav>
        <div class="row" role="listbox" aria-label="${tabs[S.tab][0]}">${dock}</div>
      </section></main>`
  }

  /* ---------- sheet, menu, finder, toast ---------- */
  function sheetHTML(t) {
    const m = t.media
    const off = t.status === 'offline', req = t.status === 'requested'
    const cl = off ? `<span class="pill warn">Offline</span> <b>${t.cluster}</b> is not reachable` : req ? '<span class="pill">Requested</span> by you, 2 days ago' : `<span class="pill ok">Available</span> stored on <b>${t.cluster}</b>`
    const play = req ? plainBtn('cancelreq', 'Cancel request', 'x', {}) : off ? plainBtn('notify', 'Tell me when it is back', 'check', {}) : plainBtn('play', t.resume ? `Resume ${D.epLabel(t)} · ${t.resume.left_min} min left`.replace('  ', ' ') : 'Play', 'play', { primary: true, id: t.id })
    return `<div class="sh-head"><span class="mini" style="${D.art(t)}"></span><div><h2>${esc(t.title)}</h2><p class="meta">${[t.kind === 'series' ? 'Series' : 'Movie', t.year, t.rating, D.runtime(t)].filter(Boolean).join(' · ')}</p></div>
        <button class="icon-btn" data-act="close" aria-label="Close">${ic('x')}</button></div>
      ${t.overview ? `<p class="ov">${esc(t.overview)}</p>` : ''}
      <div class="sh-actions">${play}${req ? '' : plainBtn('together', 'Watch together', 'users', { id: t.id })}</div>
      <dl class="facts">
        <div data-needs="cluster, availability"><dt>Availability</dt><dd>${cl}</dd></div>
        ${req ? '' : `<div data-needs="playback decision"><dt>On this device</dt><dd>${m.direct ? '<span class="pill ok">Direct play</span> no conversion' : `<span class="pill warn">Will transcode</span> ${esc(m.why)}`}</dd></div>
        <div data-needs="media at title level"><dt>Video</dt><dd class="mono">${esc(m.video)}</dd></div>
        <div data-needs="media at title level"><dt>Audio</dt><dd class="mono">${m.audio.map(esc).join('<br>')}</dd></div>
        <div data-needs="media at title level"><dt>Subtitles</dt><dd>${m.subs.length ? m.subs.map(s => `<span class="lang">${s}</span>`).join('') : '<span class="faint">None</span>'}</dd></div>
        <div data-needs="media at title level"><dt>File</dt><dd class="mono">${m.container} · ${m.size_gb.toFixed(1)} GB</dd></div>`}
      </dl>`
  }
  let sheetEl = null
  function openSheet(id) {
    closeAll()
    const t = D.byId[id]
    sheetEl = document.createElement('aside')
    sheetEl.className = 'sheet'
    sheetEl.setAttribute('role', 'dialog'); sheetEl.setAttribute('aria-label', t.title)
    if (G) { sheetEl.dataset.glass = 'pane'; sheetEl.dataset.r = '28' } else sheetEl.dataset.material = 'sheet'
    sheetEl.innerHTML = `<div class="sh-in">${sheetHTML(t)}</div>`
    const scrim = document.createElement('div'); scrim.className = 'scrim-modal'; scrim.dataset.act = 'close'
    layer.append(scrim, sheetEl)
    mountLayer(sheetEl)
  }
  async function mountLayer(el) {
    if (!G) return
    await GLASS.mount(layer)
    const live = layer.querySelector('.sheet, .menu, .finder')
    if (live) live.classList.add('in')
  }
  function openMenu(anchor, items, o = {}) {
    closeAll()
    const el = document.createElement('div')
    el.className = 'menu'; el.setAttribute('role', 'menu')
    if (G) { el.dataset.glass = 'pane'; el.dataset.r = '18' } else el.dataset.material = 'menu'
    if (o.wide) el.classList.add('wide')
    el.innerHTML = o.raw || items.map(([act, label, icon, id]) => act === '-' ? '<hr>' : `<button role="menuitem" data-act="${act}" ${id ? `data-id="${id}"` : ''}>${ic(icon)}<span>${label}</span></button>`).join('')
    const catcher = document.createElement('div'); catcher.className = 'catcher'; catcher.dataset.act = 'close'
    layer.append(catcher, el)
    const r = anchor.getBoundingClientRect()
    el.style.top = Math.min(innerHeight - 20, r.bottom + 10) + 'px'
    const w = o.wide ? 320 : 240
    el.style.left = o.left ? Math.max(10, Math.min(innerWidth - w - 10, r.left)) + 'px' : Math.max(10, Math.min(innerWidth - w - 10, r.right - w)) + 'px'
    if (r.top > innerHeight * 0.6) { el.style.top = 'auto'; el.style.bottom = innerHeight - r.top + 10 + 'px' }
    mountLayer(el)
  }
  const libMenuHTML = (all) => {
    const row = l => { const off = D.inLibrary.some(t => t.lib === l.id && t.status !== 'available'), n = D.count(l.id)
      const body = `<span class="mt"><b>${l.name}</b><small>${n} ${n === 1 ? 'title' : 'titles'} · <span data-needs="cluster per library">${l.cluster}</span></small></span>${off ? '<i class="pill warn">Offline</i>' : ''}`
      return all
        ? `<div class="vrow"><button role="menuitem" class="two" data-act="lib" data-lib="${l.id}">${ic(l.personal ? 'user' : 'library')}${body}</button><button class="pinb ${l.pinned ? 'on' : ''}" data-act="libpin" data-id="${l.id}" aria-pressed="${!!l.pinned}" aria-label="${l.pinned ? 'Unpin' : 'Pin'} ${l.name}" title="${l.pinned ? 'Unpin from Browse' : 'Pin to Browse'}">${ic('pin')}</button></div>`
        : `<button role="menuitem" class="two" data-act="lib" data-lib="${l.id}">${ic(l.personal ? 'user' : 'library')}${body}</button>` }
    const list = D.libraries.filter(l => all || l.pinned)
    const shared = list.filter(l => !l.personal), mine = list.filter(l => l.personal)
    return (shared.map(row).join('') || '<p class="mlab">Nothing pinned</p>') + (mine.length ? `<hr><p class="mlab" data-needs="personal library flag">Personal</p>` + mine.map(row).join('') : '')
      + `<hr><button role="menuitem" data-act="${all ? 'libmenu-pinned' : 'libmenu-all'}"><span>${all ? 'Show pinned only' : `Show all (${D.libraries.length})`}</span></button>`
  }
  function closeAll() {
    GLASS.unmount(layer)
    layer.innerHTML = ''
    sheetEl = null
  }

  /* Search: one list of everything you can act on. Titles that exist, titles that do not, libraries and settings
     are all rows with the same anatomy: art, name, an inline status line, a status icon, a quick-actions menu.
     Filter chips narrow by kind. What a title is doing (in library / offline / requested...) is carried by the row, not by section headings. */
  const STATE = {
    ready: ['play', 'ok'], offline: ['server', 'warn'], missing: ['plus', ''], queued: ['clock', ''],
    searching: ['search', ''], downloading: ['down', ''], processing: ['cog', ''], failed: ['alert', 'warn'],
  }
  const stateOf = t => t.status === 'available' ? 'ready' : t.status === 'offline' ? 'offline' : t.status === 'missing' ? 'missing'
    : t.req && t.req.failed ? 'failed' : ({ 1: 'queued', 2: 'searching', 3: 'downloading', 4: 'processing' })[t.req.stage]
  const ring = (st, t) => {
    const c = 2 * Math.PI * 14
    const dash = { queued: `2 5`, searching: `${c * 0.25} ${c}`, processing: `${c * 0.7} ${c}`, downloading: `${c * (t.req?.pct || 0) / 100} ${c}` }[st]
    return dash ? `<svg class="ring ${st === 'searching' ? 'spin' : st === 'processing' ? 'spin slow' : ''}" viewBox="0 0 36 36" aria-hidden="true"><circle cx="18" cy="18" r="14" class="tk"/><circle cx="18" cy="18" r="14" class="fg" stroke-dasharray="${dash}"/></svg>` : ''
  }
  const NAME = { ready: 'In your library', offline: 'Offline', missing: 'Not in your library', queued: 'Requested', searching: 'Searching for a source', downloading: 'Downloading', processing: 'Preparing', failed: 'No source found' }
  const stIcon = t => {
    const st = stateOf(t), [i, cls] = STATE[st], lab = st === 'downloading' ? `Downloading ${t.req?.pct}%` : NAME[st]
    if (st === 'missing') return `<button class="st act" data-act="req-row" data-id="${t.id}" aria-label="Request ${esc(t.title)}" title="Request" data-needs="request action">${ic(i)}</button>`
    if (st === 'ready') return `<button class="st ${cls} act" data-act="play" data-id="${t.id}" aria-label="Play ${esc(t.title)}" title="Play">${ic(i)}</button>`
    return `<span class="st ${cls} a-${st}" role="img" aria-label="${lab}" title="${lab}" ${st !== 'offline' ? 'data-needs="request status"' : 'data-needs="cluster availability"'}>${ring(st, t)}${ic(i)}</span>`
  }
  const sline = t => {
    const st = stateOf(t), lib = t.lib ? D.libraries.find(l => l.id === t.lib).short : (t.kind === 'series' ? 'Series' : 'Movie')
    const txt = { ready: `In library · ${t.cluster}`, offline: `Offline · ${t.cluster} not reachable`, missing: 'Not in your library', queued: 'Requested · in the queue',
      searching: `Searching · ${t.req?.eta || ''}`, downloading: `Downloading ${t.req?.pct}% · ${t.req?.eta}`, processing: `Preparing · ${t.req?.eta}`, failed: `No source found · ${t.req?.eta || 'will retry'}` }[st]
    const dot = { ready: 'ok', offline: 'warn', failed: 'warn', missing: '' }[st] ?? 'mid'
    return `${[t.year, lib].join(' · ')}<br><span class="sl"><i class="sd ${dot}"></i>${txt}</span>`
  }
  const moreBtn = (kind, id) => `<button class="st more" data-act="rowmenu" data-kind="${kind}" data-id="${id}" aria-label="More actions" aria-haspopup="menu">${ic('more')}</button>`
  const titleRow = t => `<div class="hit s-${stateOf(t)}"><button class="hit-main" data-act="open" data-id="${t.id}"><span class="mini" style="${D.art(t)}"></span><span class="ht"><b>${esc(t.title)}</b><span>${sline(t)}</span></span></button><span class="sg">${stIcon(t)}${moreBtn('title', t.id)}</span></div>`
  const libRow = l => { const n = D.count(l.id); return `<div class="hit"><button class="hit-main" data-act="lib" data-lib="${l.id}"><span class="mini glyph">${ic('library')}</span><span class="ht"><b>${l.name}</b><span>${n} ${n === 1 ? 'title' : 'titles'} · <span data-needs="cluster per library">${l.cluster}</span></span></span></button><span class="sg">${moreBtn('lib', l.id)}</span></div>` }
  const SETTINGS = [['Subtitle language', 'Playback', 'subtitles captions language'], ['Playback quality', 'Playback', 'direct play transcoding bitrate'], ['Skip intros and recaps', 'Playback', 'skip intro recap'],
    ['Notifications', 'Account', 'requests ready alerts'], ['Profile and avatar', 'Account', 'name picture'], ['Appearance', 'Account', 'theme text size']]
  const setRow = ([n, g]) => `<div class="hit"><button class="hit-main" data-act="setting" data-name="${n}"><span class="mini glyph">${ic('sliders')}</span><span class="ht"><b>${n}</b><span>Settings · ${g}</span></span></button><span class="sg"><span class="go" aria-hidden="true">${ic('right')}</span></span></div>`
  const CHIPS = [['all', 'All'], ['titles', 'Titles'], ['libraries', 'Libraries'], ['requests', 'My requests'], ['settings', 'Settings']]
  const isReq = t => ['queued', 'searching', 'downloading', 'processing', 'failed'].includes(stateOf(t))
  const DEMO = ['t12', 't8', 'r2', 'r5', 'r1', 'r6', 'r7', 'r3']

  function openFinder() {
    closeAll()
    const el = document.createElement('div')
    el.className = 'finder'; el.setAttribute('role', 'dialog'); el.setAttribute('aria-label', 'Search')
    if (G) { el.dataset.glass = 'pane'; el.dataset.r = '26' } else el.dataset.material = 'menu'
    el.innerHTML = `<label class="field">${ic('search')}<input id="q" type="search" autocomplete="off" placeholder="Search titles, libraries, settings" aria-label="Search"></label>
      <div class="chips" role="group" aria-label="Filter results">${CHIPS.map(([k, n]) => `<button data-act="chip" data-chip="${k}" class="${S.chip === k ? 'on' : ''}">${n}</button>`).join('')}</div>
      <div class="results" id="results"></div>
      <div class="fvar" role="group" aria-label="Prototype options"><span>Prototype</span><button data-act="demo" class="${S.demo ? 'on' : ''}">Show every title status</button></div>`
    const catcher = document.createElement('div'); catcher.className = 'catcher'; catcher.dataset.act = 'close'
    layer.append(catcher, el)
    mountLayer(el).then(() => { const i = document.getElementById('q'); if (i) { i.focus(); i.addEventListener('input', () => results(i.value)) } })
    results('')
  }
  function results(q) {
    const el = document.getElementById('results'); if (!el) return
    q = q.trim().toLowerCase(); el.classList.toggle('demo', S.demo)
    document.querySelectorAll('.chips button').forEach(c => c.classList.toggle('on', c.dataset.chip === S.chip))
    document.querySelector('.chips')?.classList.toggle('off', S.demo)
    if (S.demo) { el.innerHTML = `<p class="lab">Every title status, for review</p>` + DEMO.map(id => titleRow(D.byId[id])).join(''); return }
    const rank = t => ({ ready: 0, offline: 1, missing: 3 })[stateOf(t)] ?? 2
    const m = s => !q || s.toLowerCase().includes(q)
    let titles = (q ? D.titles.filter(t => m(t.title) || t.genres.some(m)) : D.recent.slice(0, 4)).sort((a, b) => rank(a) - rank(b))
    const libs = D.libraries.filter(l => m(l.name) || m(l.short)), sets = SETTINGS.filter(x => m(x[0]) || x[2].includes(q))
    const sec = (name, rows, n) => rows.length ? `<p class="lab">${name}${n != null ? ` <span>${n}</span>` : ''}</p>${rows.join('')}` : ''
    let html
    if (S.chip === 'titles') html = sec('Titles', titles.map(titleRow))
    else if (S.chip === 'libraries') html = sec('Libraries', libs.map(libRow))
    else if (S.chip === 'settings') html = sec('Settings', sets.map(setRow))
    else if (S.chip === 'requests') html = sec('My requests', D.titles.filter(t => isReq(t) && (m(t.title))).map(titleRow))
    else html = sec('Titles', titles.slice(0, 5).map(titleRow), titles.length) + sec('Libraries', libs.slice(0, q ? 3 : 2).map(libRow), libs.length) + sec('Settings', sets.slice(0, 2).map(setRow), sets.length)
    const exact = titles.some(t => t.title.toLowerCase() === q)
    const online = q && !exact && ['all', 'titles', 'requests'].includes(S.chip)
      ? `<div class="hit online"><button class="hit-main" data-act="online" data-q="${esc(q)}" data-needs="online metadata search"><span class="mini glyph">${ic('globe')}</span><span class="ht"><b>Search online for “${esc(q)}”</b><span>Not in your libraries · look it up and request it</span></span></button><span class="sg"><span class="go" aria-hidden="true">${ic('right')}</span></span></div>` : ''
    if (online) html = html.includes('<p class="lab">Titles') ? html.replace(/(<p class="lab">Titles[\s\S]*?)(<p class="lab">(?!Titles)|$)/, (m, a, b) => a + online + b) : online + html
    el.innerHTML = html || '<p class="lab">Nothing here yet</p>'
  }
  /* quick actions per result; a plain solid panel (not glass) because it sits on top of the glass search pane */
  const rowActions = (kind, id) => {
    if (kind === 'lib') return [['open-lib', 'Open library', 'library'], ['pin', 'Pin to navigation', 'list']]
    const st = stateOf(D.byId[id])
    return ({
      ready: [['play', 'Play', 'play'], ['together', 'Watch together', 'users'], ['list', 'Add to my list', 'list'], ['seen', 'Mark as watched', 'check'], ['-'], ['open', 'Details', 'info']],
      offline: [['notify', 'Tell me when it is back', 'check'], ['list', 'Add to my list', 'list'], ['-'], ['open', 'Details', 'info']],
      missing: [['req-row', 'Request', 'plus'], ['open', 'Details', 'info']],
      failed: [['retry', 'Try again', 'plus'], ['cancel', 'Cancel request', 'x'], ['-'], ['open', 'Details', 'info']],
    })[st] || [['open', 'View progress', 'info'], ['cancel', 'Cancel request', 'x']]
  }
  function rowMenu(btn) {
    layer.querySelector('.rmenu')?.remove()
    const el = document.createElement('div'); el.className = 'rmenu'; el.setAttribute('role', 'menu')
    el.innerHTML = rowActions(btn.dataset.kind, btn.dataset.id).map(([act, label, icon]) => act === '-' ? '<hr>' : `<button role="menuitem" data-act="${act}" data-id="${btn.dataset.id}" data-lib="${btn.dataset.id}">${ic(icon)}<span>${label}</span></button>`).join('')
    layer.append(el)
    const r = btn.getBoundingClientRect(), h = el.offsetHeight
    el.style.left = Math.max(10, Math.min(innerWidth - 250, r.right - 240)) + 'px'
    el.style.top = (r.bottom + 6 + h > innerHeight - 10 ? Math.max(10, r.top - 6 - h) : r.bottom + 6) + 'px'
  }
  let toastT
  function toast(msg) {
    document.querySelectorAll('.toast').forEach(x => { GLASS.unmount(x.parentElement || x); x.remove() })
    const el = document.createElement('div'); el.className = 'toast'; el.setAttribute('role', 'status')
    if (G) { el.dataset.glass = 'pane'; el.dataset.r = '18' } else el.dataset.material = 'toast'
    el.innerHTML = `<span>${msg}</span>`
    document.getElementById('toasts').append(el)
    if (G) GLASS.mount(document.getElementById('toasts'))
    clearTimeout(toastT); toastT = setTimeout(() => { GLASS.unmount(document.getElementById('toasts')); document.getElementById('toasts').innerHTML = '' }, 3200)
  }

  /* ---------- events ---------- */
  document.addEventListener('click', e => {
    if (!e.target.closest('.rmenu, [data-act=rowmenu]')) layer.querySelector('.rmenu')?.remove()
    const b = e.target.closest('[data-act]'); if (!b) return
    const act = b.dataset.act, id = b.dataset.id
    if (act === 'list' || act === 'seen' || act === 'notify') layer.querySelector('.rmenu')?.remove()
    if (act === 'open') openSheet(id)
    else if (act === 'close') closeAll()
    else if (act === 'coll-all') toast(`Opens the full “${b.dataset.name}” collection page`)
    else if (act === 'lib') { closeAll(); S.view = null; S.lib = b.dataset.lib; render(); scrollTo({ top: 0 }) }
    else if (act === 'libmenu') openMenu(b, [], { raw: libMenuHTML(), wide: true, left: true })
    else if (act === 'libmenu-all' || act === 'libmenu-pinned') { const m = layer.querySelector('.menu'); if (m) { GLASS.unmount(m); m.innerHTML = libMenuHTML(act === 'libmenu-all'); if (G) GLASS.refresh() } e.stopPropagation(); return }
    else if (act === 'libpin') { const l = D.libraries.find(x => x.id === id); l.pinned = !l.pinned; b.classList.toggle('on', l.pinned); b.setAttribute('aria-pressed', l.pinned); toast(l.pinned ? `Pinned ${esc(l.name)} to Browse` : `Unpinned ${esc(l.name)}`) }
    else if (act === 'party') openMenu(b, [['join', `Join ${D.together[0].who}: ${D.together[0].title} ${D.together[0].ep}`, 'users'], ['partynew', 'Start a watch party', 'plus2'], ['partycode', 'Join with a code', 'right']])
    else if (act === 'view') { closeAll(); S.lib = 'all'; S.view = id; render(); scrollTo({ top: 0 }) }
    else if (act === 'pin-toggle') { const v = D.views.find(x => x.id === id); v.pinned = !v.pinned; b.classList.toggle('is-pinned', v.pinned); b.querySelector('.lbl').textContent = v.pinned ? 'Pinned' : 'Pin to navigation'; render(); toast(v.pinned ? `Pinned “${esc(v.name)}” to your navigation` : `Unpinned “${esc(v.name)}”`) }
    else if (act === 'hubsettings') { closeAll(); toast('Opens Settings: Hubs and pins') }
    else if (act === 'addtag') toast('Opens a filter picker for this hub')
    else if (act === 'partynew') { closeAll(); toast('Invite link copied. Anyone with it can join.') }
    else if (act === 'partycode') { closeAll(); toast('Enter the 6-letter code') }
    else if (act === 'search') openFinder()
    else if (act === 'request') openFinder()
    else if (act === 'demo') { S.demo = !S.demo; b.classList.toggle('on', S.demo); results(document.getElementById('q').value) }
    else if (act === 'chip') { S.chip = b.dataset.chip; results(document.getElementById('q').value) }
    else if (act === 'rowmenu') { rowMenu(b); e.stopPropagation(); return }
    else if (act === 'req-row') { const t = D.byId[id]; t.status = 'requested'; t.req = { stage: 1 }; layer.querySelector('.rmenu')?.remove(); results(document.getElementById('q').value); toast(`Requested “${esc(t.title)}”. We will tell you when it is ready.`) }
    else if (act === 'retry') { const t = D.byId[id]; t.req = { stage: 2, eta: 'checking sources' }; layer.querySelector('.rmenu')?.remove(); results(document.getElementById('q').value); toast('Searching again') }
    else if (act === 'cancel') { const t = D.byId[id]; t.status = 'missing'; delete t.req; layer.querySelector('.rmenu')?.remove(); results(document.getElementById('q').value); toast('Request cancelled') }
    else if (act === 'open-lib') { closeAll(); S.view = null; S.lib = id; render(); scrollTo({ top: 0 }) }
    else if (act === 'pin') { layer.querySelector('.rmenu')?.remove(); toast('Pinned to your navigation') }
    else if (act === 'setting') { closeAll(); toast(`Opens settings: ${esc(b.dataset.name)}`) }
    else if (act === 'online') { closeAll(); toast(`Opens the online search page for “${esc(b.dataset.q)}”. Requests start there.`) }
    else if (act === 'avatar') {
      const mi = ([a, l, i, id]) => a === '-' ? '<hr>' : `<button role="menuitem" data-act="${a}" ${id ? `data-id="${id}"` : ''}>${ic(i)}<span>${l}</span></button>`
      const sizes = ['compact', 'medium', 'large'].map(z => `<button data-act="size" data-size="${z}" aria-pressed="${S.size === z}">${z[0].toUpperCase() + z.slice(1)}</button>`).join('')
      openMenu(b, [], { raw: [['prefs', 'Preferences', 'user'], ['hubsettings', 'Hubs and pins', 'list']].map(mi).join('') + `<div class="sizeset" data-needs="per-user preference"><span>Card size</span><div class="opts" role="group" aria-label="Card size">${sizes}</div></div>` + [...(D.user.is_admin ? [['admin', 'Open admin', 'admin']] : []), ['-'], ['out', 'Sign out', 'out']].map(mi).join('') })
    }
    else if (act === 'size') { S.size = b.dataset.size; localStorage.setItem('kow-card-size', S.size); document.documentElement.dataset.size = S.size; b.parentElement.querySelectorAll('button').forEach(x => x.setAttribute('aria-pressed', x === b)); e.stopPropagation() }
    else if (act === 'more') openMenu(b, [['together', 'Watch together', 'users', id], ['list', 'Add to my list', 'list', id], ['seen', 'Mark as watched', 'check', id], ['-'], ['open', 'Details', 'info', id]])
    else if (act === 'play') { closeAll(); toast(`Playing ${esc(D.byId[id].title)}`) }
    else if (act === 'together') { closeAll(); toast('Invite link copied. Anyone with it can join this viewing.') }
    else if (act === 'join') toast('Joining Mika at S2 E3')
    else if (act === 'list') { closeAll(); toast('Added to your list') }
    else if (act === 'seen') { closeAll(); toast('Marked as watched') }
    else if (act === 'notify') { closeAll(); toast('We will tell you when attic is back') }
    else if (act === 'cancelreq') { closeAll(); toast('Request cancelled') }
    else if (act === 'focus') { setFocus(id) }
    else if (act === 'tab') { S.tab = b.dataset.tab; S.focus = tabs[S.tab][1]()[0].id; render() }
    else if (act === 'admin') { closeAll(); toast('Opens the admin portal') }
    else if (act === 'out' || act === 'prefs') { closeAll(); toast(act === 'out' ? 'Signed out' : 'Opens preferences') }
  })
  document.addEventListener('keydown', e => {
    if (e.key === 'Escape') closeAll()
    if (e.key === '/' && !/INPUT/.test(document.activeElement.tagName)) { e.preventDefault(); openFinder() }
    if (layout === 'c' && !/INPUT/.test(document.activeElement.tagName) && !layer.children.length) {
      const items = tabs[S.tab][1](), i = items.findIndex(x => x.id === S.focus)
      if (e.key === 'ArrowRight') { e.preventDefault(); setFocus(items[Math.min(items.length - 1, i + 1)].id) }
      if (e.key === 'ArrowLeft') { e.preventDefault(); setFocus(items[Math.max(0, i - 1)].id) }
      if (e.key === 'i') openSheet(S.focus)
    }
  })
  function setFocus(id) {
    if (S.focus === id) return
    S.focus = id
    const t = D.byId[id]
    document.querySelectorAll('.c .dock .card').forEach(c => c.classList.toggle('on', c.dataset.id === id))
    const art = document.querySelector('.c > .art'); art.style.cssText = D.art(t, true)
    const info = document.querySelector('.c .info')
    GLASS.unmount(info)
    info.innerHTML = tvInfo(t)
    GLASS.mount(info)
    document.querySelector(`.c .dock .card[data-id="${id}"]`)?.scrollIntoView({ inline: 'center', block: 'nearest', behavior: 'smooth' })
    GLASS.refresh()
  }

  /* ---------- render ---------- */
  async function render() {
    GLASS.unmount(app)
    app.innerHTML = { a: layoutA, b: layoutB, c: layoutC }[layout]()
    await GLASS.mount(app)
    if (G) GLASS.refresh()
  }
  document.querySelectorAll('.proto [data-layout]').forEach(a => { if (a.dataset.layout === layout) a.classList.add('on') })
  matchMedia('(max-width: 860px)').addEventListener('change', () => { if (G) location.reload() })
  render()
})()
