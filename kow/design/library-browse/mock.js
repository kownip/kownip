/* Library browse page mocks. Sample data only, shaped like moss's Library and Job. Mock only: nothing ships.
   One script renders the chrome and all three views (list and preview, shelves, table). Role, pins, scope,
   view and rail state are kept in localStorage. */
(() => {
  const ICON = {
    pin: '<path d="M7 3.5h6M8 3.5v4.2L5.5 11h9L12 7.7V3.5M10 11v5.5"/>',
    dots: '<circle cx="4.5" cy="10" r="1.1"/><circle cx="10" cy="10" r="1.1"/><circle cx="15.5" cy="10" r="1.1"/>',
    table: '<path d="M3.5 4.5h13v11h-13zM3.5 8.5h13M3.5 12h13M8 4.5v11"/>',
    cards: '<path d="M3.5 3.5h5v5h-5zM11.5 3.5h5v5h-5zM3.5 11.5h5v5h-5zM11.5 11.5h5v5h-5z"/>',
    shelves: '<path d="M3.5 4h3v4h-3zM8.5 4h3v4h-3zM13.5 4h3v4h-3zM3.5 12h3v4h-3zM8.5 12h3v4h-3zM13.5 12h3v4h-3z"/>',
    split: '<path d="M3.5 4.5h13v11h-13zM8 4.5v11"/>',
    tiles: '<path d="M3.5 4h8v5.5h-8zM13 4h3.5v5.5H13zM3.5 11h3.5v5H3.5zM8.5 11h8v5h-8z"/>',
    plus: '<path d="M10 4v12M4 10h12"/>',
    search: '<circle cx="9" cy="9" r="5.5"/><path d="m13.2 13.2 3.3 3.3"/>',
    scan: '<path d="M16 10a6 6 0 1 1-1.8-4.3M16 3.5v3h-3"/>',
    refresh: '<path d="M4 10a6 6 0 0 1 10.2-4.3M16 3.5v3h-3M16 10a6 6 0 0 1-10.2 4.3M4 16.5v-3h3"/>',
    info: '<circle cx="10" cy="10" r="7"/><path d="M10 9v4.5M10 6.6v.1"/>',
    open: '<path d="M4 10h11M11 6l4 4-4 4"/>',
    edit: '<path d="M4 16l.8-3.2L13 4.6a1.4 1.4 0 0 1 2 0l.4.4a1.4 1.4 0 0 1 0 2L7.2 15.2z"/>',
    trash: '<path d="M4.5 6h11M8 6V4h4v2M6 6l.7 10h6.6L14 6"/>',
    jobs: '<path d="M4 5h12M4 10h12M4 15h7"/>',
    home: '<path d="M3.5 9.5 10 4l6.5 5.5V16h-4v-4.5h-5V16h-4z"/>',
    browse: '<path d="M4 4.5h3v11H4zM8.5 4.5h3v11h-3zM13 5l3 .8-2.4 10-3-.8z"/>',
    settings: '<path d="M4 6h12M4 14h12M7 4v4M13 12v4"/>',
    chev: '<path d="m6 8 4 4 4-4"/>',
    chevr: '<path d="m8 6 4 4-4 4"/>',
    check: '<path d="m5 10.5 3.2 3.2L15 6.8"/>',
    server: '<path d="M3.5 4.5h13v4.5h-13zM3.5 11h13v4.5h-13zM6.5 6.8v.1M6.5 13.3v.1"/>',
    back: '<path d="M16 10H5M9 6l-4 4 4 4"/>',
    close: '<path d="m5 5 10 10M15 5 5 15"/>',
  };
  const svg = (n, cls = '') => `<svg class="i ${cls}" viewBox="0 0 20 20" aria-hidden="true">${ICON[n]}</svg>`;

  /* Sample servers and libraries. Real fields from moss: name, kind, root_path, scan_interval_hours, last scan,
     scan result, title count. "Updated" is the newest added title; the poster titles are sample. */
  const SERVERS = [
    { id: 's_nas', name: 'Basement NAS', host: 'nas.home.lan', ver: 'moss 1.4.2', online: true },
    { id: 's_studio', name: 'Studio', host: 'studio.example.com', ver: 'moss 1.4.2', online: true },
    { id: 's_parents', name: "Parents' house", host: 'media.parents.example.com', ver: 'moss 1.3.9', online: false },
  ];
  const LIBS = [
    { id: 'lib_movies', server: 's_nas', name: 'Movies', kind: 'Movies', unit: 'movies', items: 412, updated: '2 hours ago', path: '/srv/media/movies', every: '6 h', lastScan: '03:12', added: 2, failed: 0, state: 'ok',
      recent: ['Arrival', 'Heat', 'Paprika', 'Stalker', 'Drive', 'Alien', 'Ran', 'Solaris'] },
    { id: 'lib_tv', server: 's_nas', name: 'TV shows', kind: 'Series', unit: 'series', items: 86, updated: '25 minutes ago', path: '/srv/media/tv', every: '6 h', lastScan: '09:04', added: 14, failed: 0, state: 'run',
      recent: ['Severance', 'The Wire', 'Chernobyl', 'Mad Men', 'Fargo', 'Succession', 'Dark', 'Lost'] },
    { id: 'lib_anime', server: 's_nas', name: 'Anime', kind: 'Series', unit: 'series', items: 53, updated: 'Today, 06:02', path: '/srv/media/anime', every: '12 h', lastScan: '06:02', added: 6, failed: 3, state: 'fail',
      recent: ['Mushishi', 'Cowboy Bebop', 'Trigun', 'Monster', 'Planetes', 'Paranoia Agent', 'Ergo Proxy', 'Haibane'] },
    { id: 'lib_docs', server: 's_nas', name: 'Documentaries', kind: 'Movies', unit: 'films', items: 128, updated: 'Yesterday', path: '/srv/media/documentaries', every: '24 h', lastScan: '04:00', added: 0, failed: 0, state: 'ok',
      recent: ['Free Solo', 'Planet Earth', 'Man on Wire', 'Senna', 'Icarus', 'Samsara', 'Koyaanisqatsi', 'Baraka'] },
    { id: 'lib_screen', server: 's_studio', name: 'Screeners', kind: 'Movies', unit: 'films', items: 61, updated: '5 hours ago', path: '/mnt/studio/screeners', every: '12 h', lastScan: '08:30', added: 4, failed: 0, state: 'ok',
      recent: ['Oppenheimer', 'Past Lives', 'Anatomy of a Fall', 'Poor Things', 'Perfect Days', 'May December', 'Aftersun', 'Tár'] },
    { id: 'lib_ref', server: 's_studio', name: 'Reference reels', kind: 'Movies', unit: 'reels', items: 240, updated: 'Last week', path: '/mnt/studio/reels', every: '24 h', lastScan: 'Mon 02:00', added: 0, failed: 0, state: 'ok',
      recent: ['Showreel 2024', 'Title sequences', 'Colour tests', 'Sound design', 'Motion study', 'Lens tests', 'Grade A', 'Grade B'] },
    { id: 'lib_kids', server: 's_parents', name: 'Kids', kind: 'Movies', unit: 'movies', items: 74, updated: '3 days ago', path: '/srv/media/kids', every: '24 h', lastScan: 'Mon 04:30', added: 0, failed: 0, state: 'ok',
      recent: ['Totoro', 'Coco', 'Up', 'Ponyo', 'Moana', 'Luca', 'Wall-E', 'Soul'] },
    { id: 'lib_home', server: 's_parents', name: 'Home videos', kind: 'Movies', unit: 'videos', items: 37, updated: 'Last week', path: '/srv/media/home', every: '24 h', lastScan: null, added: 0, failed: 0, state: 'never',
      recent: ['Summer trip', 'Birthday', 'Garden', 'Move day', 'Hike', 'Holiday', 'Recital', 'Beach'] },
  ];
  const STATE = { ok: ['Scanned', 'pos'], run: ['Scanning', 'run'], fail: ['3 files failed', 'neg'], never: ['Never scanned', ''] };

  const store = {
    get(k, d) { try { return JSON.parse(localStorage.getItem('kowmock2.' + k)) ?? d; } catch { return d; } },
    set(k, v) { localStorage.setItem('kowmock2.' + k, JSON.stringify(v)); },
  };
  const q = new URLSearchParams(location.search);
  let role = q.get('role') || store.get('role', 'user');
  let pins = store.get('pins', ['lib_movies', 'lib_tv']);
  let view = q.get('view') || store.get('view', 'split');
  let scope = q.get('scope') || store.get('scope', 'all');           /* 'all' | 'pinned' | a server id */
  let folded = q.get('fold') ? q.get('fold').split(',') : store.get('fold', []);
  let openSrv = store.get('open', ['s_nas']);
  let selected = store.get('sel', 'lib_movies');
  const isPinned = (id) => pins.includes(id);
  const fmt = (n) => n.toLocaleString('en-US');
  const countText = (l) => `${fmt(l.items)} ${l.unit}`;
  const lib = (id) => LIBS.find((l) => l.id === id);
  const srv = (id) => SERVERS.find((s) => s.id === id);
  const byName = (a, b) => a.name.localeCompare(b.name);
  const posters = (l, n = 4) => l.recent.slice(0, n).map((t, i) => `<div class="po t${(i % 4) + 1}"><b>${t[0]}</b></div>`).join('');
  const offline = (l) => !srv(l.server).online;
  const statePill = (l) => { if (offline(l)) return '<span class="pill neg">Offline</span>'; const [t, c] = STATE[l.state]; return `<span class="pill ${c}">${l.state === 'fail' ? l.failed + ' files failed' : t}</span>`; };

  const VIEWS = {
    split: ['List and preview', 'Pick a library, see what is in it.', 'split'],
    shelves: ['Shelves', 'Recent titles from every library.', 'shelves'],
    table: ['Table', 'Every column at once, built for managing.', 'table'],
  };
  if (!VIEWS[view]) view = 'split';

  /* What the page shows for the current rail choice, as groups of libraries. "All" groups by server; the
     others are one flat group. */
  function scopeInfo() {
    if (scope === 'pinned') return { title: 'Pinned', groups: [{ libs: LIBS.filter((l) => isPinned(l.id)).sort(byName) }], flat: true };
    if (scope === 'all' || !srv(scope)) return { title: 'All libraries', groups: SERVERS.map((s) => ({ server: s, libs: LIBS.filter((l) => l.server === s.id).sort(byName) })), flat: false };
    const s = srv(scope);
    return { title: s.name, server: s, groups: [{ libs: LIBS.filter((l) => l.server === s.id).sort(byName) }], flat: true };
  }
  const scopeLibs = () => scopeInfo().groups.flatMap((g) => g.libs);
  const isFolded = (g) => !!g.server && folded.includes(g.server.id);
  const shownLibs = () => scopeInfo().groups.filter((g) => !isFolded(g)).flatMap((g) => g.libs);
  const foldBtn = (g, inner, cls) => `<button class="${cls}" type="button" data-fold="${g.server.id}" aria-expanded="${!isFolded(g)}" aria-label="${isFolded(g) ? 'Show' : 'Hide'} libraries on ${g.server.name}">${svg('chev', 'fc')}${inner}<span class="sub2 cnt">${isFolded(g) ? (cls === 'gh' ? g.libs.length : g.libs.length + (g.libs.length === 1 ? ' library' : ' libraries')) : ''}</span></button>`;

  /* ---------- chrome ---------- */
  document.body.insertAdjacentHTML('afterbegin', `<div class="backdrop" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="app" id="app">
    <header class="topbar">
      <a class="brand" href="index.html" aria-label="KOW home"><svg viewBox="0 0 24 24" aria-hidden="true" stroke-linecap="square"><path d="M6 4v16M18 4 8.5 12.5M11.5 10.5 18 20"/></svg>KOW</a>
      <form class="hsearch" role="search" data-searchform><label>${svg('search')}<span class="sr">Search</span><input type="search" placeholder="Search titles and libraries"></label></form>
      <button class="avatar" type="button" aria-label="Account menu">QV</button>
    </header>
    <nav class="rail" aria-label="Main"><ul id="rail"></ul></nav>
    <main class="canvas" id="canvas"></main>
  </div>
  <div class="mockbar glass" role="group" aria-label="Mock controls">Mock: view as
    <span class="seg"><button type="button" data-role="user">User</button><button type="button" data-role="admin">Admin</button></span></div>`);

  const OFFM = '<em class="off" title="Offline"><span class="sr">Offline</span></em>';
  const cur = (on) => (on ? ' aria-current="true"' : '');
  function renderRail() {
    const pinned = LIBS.filter((l) => isPinned(l.id)).sort(byName);
    const kid = (l) => `<a class="lib" href="#" data-open="${l.id}">${l.name}${offline(l) ? OFFM : ''}</a>`;
    document.getElementById('rail').innerHTML = `
      <li><a href="#" data-act="Opens #/">${svg('back')}<span>Back to app</span></a></li>
      <li class="rdiv" role="separator"></li>
      <li><a href="#" data-act="Opens #/search">${svg('search')}<span>Search</span></a></li>
      <li class="rdiv" role="separator"></li>
      <li><a href="#" aria-current="page">${svg('browse')}<span>Browse</span></a>
        <div class="sub tree">
          <a class="sc" href="#" data-scope="pinned"${cur(scope === 'pinned')}>${svg('pin')}<span>Pinned</span><em>${pinned.length}</em></a>
          ${pinned.length ? `<div class="kids">${pinned.map(kid).join('')}</div>` : ''}
          <a class="sc" href="#" data-scope="all"${cur(scope === 'all')}>${svg('browse')}<span>All libraries</span><em>${LIBS.length}</em></a>
          <p class="glabel">Servers</p>
          ${SERVERS.map((s) => { const open = openSrv.includes(s.id); return `<div class="srv">
            <div class="srow"><button class="tw" type="button" data-tw="${s.id}" aria-expanded="${open}" aria-label="${open ? 'Collapse' : 'Expand'} ${s.name}">${svg('chevr')}</button>
              <a class="sc" href="#" data-scope="${s.id}"${cur(scope === s.id)}>${svg('server')}<span>${s.name}</span>${s.online ? '' : OFFM}</a></div>
            <div class="kids" ${open ? '' : 'hidden'}>${LIBS.filter((l) => l.server === s.id).sort(byName).map(kid).join('')}</div></div>`; }).join('')}
        </div></li>
      <li class="rdiv admin-only blk" role="separator"></li>
      <li class="admin-only blk"><a href="#">${svg('settings')}<span>Settings</span></a></li>`;
  }

  /* ---------- page shell ---------- */
  function renderPage() {
    const info = scopeInfo(), libs = scopeLibs();
    const total = libs.reduce((n, l) => n + l.items, 0);
    const srvLine = info.server ? ` · <span class="mono">${info.server.host}</span><span class="admin-only"> · ${info.server.ver}</span>${info.server.online ? '' : ' · <span class="pill neg">Offline</span>'}` : '';
    const lead = scope === 'all' ? `<b>${SERVERS.length}</b> servers · <b>${libs.length}</b> libraries · <b>${fmt(total)}</b> titles` : `<b>${libs.length}</b> ${libs.length === 1 ? 'library' : 'libraries'} · <b>${fmt(total)}</b> titles${srvLine}`;
    document.title = `${info.title} · Libraries · KOW mock`;
    document.getElementById('canvas').innerHTML = `
      <div class="title-row"><h1>${info.title}</h1><p class="lead">${lead}</p></div>
      <div class="toolbar" role="toolbar" aria-label="Library tools">
        <label class="scopesel"><span class="sr">Show</span><select data-scopesel>
          <option value="all">All libraries</option><option value="pinned">Pinned</option>${SERVERS.map((s) => `<option value="${s.id}">${s.name}</option>`).join('')}</select></label>
        <span class="grow"></span>
        <div class="tg admin-only">
          <button class="ibtn" type="button" data-act="Add library" aria-label="Add library">${svg('plus')}<span class="tip">Add library</span></button>
          <button class="ibtn" type="button" data-act="Scan all libraries" aria-label="Scan all libraries">${svg('scan')}<span class="tip">Scan all libraries</span></button>
          <a class="ibtn" href="#" data-act="Opens #/admin/jobs" aria-label="Jobs">${svg('jobs')}<span class="tip">Jobs</span></a>
        </div>
        <span class="tdiv admin-only"></span>
        <button class="vbtn" type="button" data-viewmenu aria-haspopup="menu" aria-label="View: ${VIEWS[view][0]}">${svg(VIEWS[view][2])}<span>View</span>${svg('chev')}</button>
      </div>
      <section id="view" aria-label="Libraries, ${VIEWS[view][0]} view"></section>`;
    document.querySelector('[data-scopesel]').value = srv(scope) || scope === 'pinned' ? scope : 'all';
  }

  /* ---------- views ---------- */
  const actions = (l) => `<span class="acts">
      <button class="pin" type="button" data-pin="${l.id}" aria-pressed="${isPinned(l.id)}" aria-label="${isPinned(l.id) ? 'Unpin' : 'Pin'} ${l.name} ${isPinned(l.id) ? 'from' : 'to'} Browse">${svg('pin')}</button>
      <button class="more" type="button" data-menu="${l.id}" aria-haspopup="menu" aria-label="${l.name} actions">${svg('dots')}</button></span>`;
  const sOff = (s) => (s.online ? '' : '<span class="pill neg">Offline</span>');
  const ghead = (g) => `<div class="ghead">${foldBtn(g, `<span class="srvic">${svg('server')}</span><h2>${g.server.name}</h2><span class="sub2 mono">${g.server.host}</span>${sOff(g.server)}`, 'fold')}<span class="grow"></span><span class="sub2 admin-only">${g.server.ver}</span></div>`;
  const empty = () => `<div class="empty surface"><p>Nothing pinned yet.</p><p class="sub2">Pin a library with the pin button and it will live here and under Browse.</p></div>`;
  const strip = (l) => l.recent.map((t, i) => `<div class="it"><div class="po t${(i % 4) + 1}"><b>${t[0]}</b></div><p class="t">${t}</p></div>`).join('');

  const views = {
    split() {
      const libs = shownLibs();
      if (!scopeLibs().length) return empty();
      const l = libs.find((x) => x.id === selected) || libs[0];
      const sub = (x) => (scope === 'pinned' ? `${countText(x)} · ${srv(x.server).name}` : countText(x));
      const list = scopeInfo().groups.map((g) => (g.server ? foldBtn(g, `<span class="srvic">${svg('server')}</span><span class="gn">${g.server.name}</span>${sOff(g.server)}`, 'gh') : '') +
        (isFolded(g) ? [] : g.libs).map((x) => `<button class="row" type="button" data-select="${x.id}" aria-selected="${x.id === l.id}">
          <div class="t"><span class="nm">${x.name}</span><p class="sub2">${sub(x)}</p></div>${isPinned(x.id) ? svg('pin') : ''}</button>`).join('')).join('');
      const detail = !l ? `<section class="detail surface"><p class="sub2">Every server is folded. Unfold one to pick a library.</p></section>` : `<section class="detail surface" aria-label="${l.name}">
          <div class="dh"><div class="grow"><h2>${l.name}</h2><p class="lead">${l.kind} · ${countText(l)} · updated ${l.updated.toLowerCase()}</p><p class="sub2 onsrv">${svg('server')}${srv(l.server).name}${sOff(srv(l.server)) ? ' ' + sOff(srv(l.server)) : ''}</p></div>${actions(l)}</div>
          <div class="dbtns"><button class="btn primary" type="button" data-open="${l.id}">${svg('open')}Open library</button><button class="btn" type="button" data-info="${l.id}">${svg('info')}Get info</button></div>
          <div class="facts"><div class="fact"><div class="k">Type</div><div class="v">${l.kind}</div></div><div class="fact"><div class="k">Titles</div><div class="v">${fmt(l.items)}</div></div><div class="fact"><div class="k">Updated</div><div class="v">${l.updated}</div></div>
            <div class="fact admin-only blk"><div class="k">Root path</div><div class="v mono">${l.path}</div></div><div class="fact admin-only blk"><div class="k">Scan every</div><div class="v">${l.every}</div></div><div class="fact admin-only blk"><div class="k">State</div><div class="v">${statePill(l)}</div></div></div>
          <div class="recent"><h3>Recently added</h3><div class="strip">${strip(l)}</div></div>
        </section>`;
      return `<div class="split"><div class="list surface" role="listbox" aria-label="Libraries">${list}</div>${detail}</div>`;
    },
    shelves() {
      if (!scopeLibs().length) return empty();
      const shelf = (l) => `<section class="shelf" aria-label="${l.name}">
        <div class="sh"><h2><a href="#" data-open="${l.id}">${l.name}</a></h2><span class="sub2">${countText(l)}${scope === 'pinned' ? ' · ' + srv(l.server).name : ''}</span><span class="admin-only">${statePill(l)}</span><span class="grow"></span>${actions(l)}</div>
        <div class="strip">${strip(l)}<a class="more-tile" href="#" data-open="${l.id}">Open ${l.name}<br>${fmt(l.items - l.recent.length)} more</a></div></section>`;
      return scopeInfo().groups.map((g) => `<div class="group">${g.server ? ghead(g) : ''}${isFolded(g) ? '' : g.libs.map(shelf).join('')}</div>`).join('');
    },
    table() {
      if (!scopeLibs().length) return empty();
      const adm = role === 'admin', span = adm ? 9 : 5;
      const row = (l) => `<tr data-open="${l.id}">
        <td class="namec"><div class="cell"><div class="thumb">${posters(l, 1)}</div><div><span class="nm">${l.name}</span>${scope === 'pinned' ? `<p class="sub2">${srv(l.server).name}</p>` : ''}</div></div></td>
        <td class="dim ph-hide">${l.kind}</td><td class="n ph-hide">${fmt(l.items)}</td><td class="dim ph-hide">${l.updated}</td>
        <td class="mono dim admin-only ph-hide">${l.path}</td><td class="dim admin-only ph-hide">${l.lastScan ?? '<span class="dash">—</span>'}</td>
        <td class="n admin-only ph-hide">${l.failed || '<span class="dash">0</span>'}</td><td class="admin-only ph-hide">${statePill(l)}</td>
        <td class="ph-meta">${l.kind} · ${countText(l)} · ${l.updated}</td><td class="act">${actions(l)}</td></tr>`;
      const body = scopeInfo().groups.map((g) => (g.server ? `<tr class="grow-h"><td colspan="${span}"><div class="ghead sm">${foldBtn(g, `<span class="srvic">${svg('server')}</span><h2>${g.server.name}</h2><span class="sub2 mono">${g.server.host}</span>${sOff(g.server)}`, 'fold')}</div></td></tr>` : '') + (isFolded(g) ? '' : g.libs.map(row).join(''))).join('');
      return `<div class="tscroll"><table class="dt" style="min-width:${adm ? 1120 : 0}px"><colgroup><col style="width:200px"><col style="width:80px"><col style="width:80px"><col style="width:140px"><col class="admin-only" style="width:190px"><col class="admin-only" style="width:120px"><col class="admin-only" style="width:70px"><col class="admin-only" style="width:150px"><col style="width:92px"></colgroup>
        <thead><tr><th>Name</th><th class="ph-hide">Type</th><th class="n">Titles</th><th>Updated</th><th class="admin-only">Root path</th><th class="admin-only">Last scan</th><th class="admin-only n">Failed</th><th class="admin-only">State</th><th><span class="sr">Actions</span></th></tr></thead>
        <tbody>${body}</tbody></table></div>`;
    },
  };

  function renderView() { document.getElementById('view').innerHTML = views[view](); }
  function renderAll() { document.body.dataset.role = role; renderRail(); renderPage(); renderView(); document.querySelectorAll('.mockbar [data-role]').forEach((b) => b.setAttribute('aria-pressed', b.dataset.role === role)); }

  /* ---------- menu, drawer, toast ---------- */
  let toastT;
  function toast(msg) {
    document.querySelector('.toast')?.remove();
    const t = Object.assign(document.createElement('div'), { className: 'toast', role: 'status', textContent: msg });
    document.body.append(t); clearTimeout(toastT); toastT = setTimeout(() => t.remove(), 2800);
  }
  const closeMenu = () => { document.querySelector('.menu')?.remove(); document.querySelectorAll('[data-menu][aria-expanded], [data-viewmenu][aria-expanded]').forEach((b) => b.removeAttribute('aria-expanded')); };
  function openMenu(btn, l) {
    closeMenu(); btn.setAttribute('aria-expanded', 'true');
    const adminItems = role === 'admin' ? `<hr><div class="adm-label">Manage</div>
      <button role="menuitem" data-do="Scan ${l.name}">${svg('scan')}Scan library</button>
      <button role="menuitem" data-do="Refresh metadata for ${l.name}">${svg('refresh')}Refresh metadata</button>
      <button role="menuitem" data-do="Edit ${l.name}">${svg('edit')}Edit library…</button>
      <button role="menuitem" class="danger" data-do="Remove ${l.name}">${svg('trash')}Remove library…</button>` : '';
    const m = Object.assign(document.createElement('div'), { className: 'menu', role: 'menu' });
    m.setAttribute('aria-label', `${l.name} actions`);
    m.innerHTML = `<button role="menuitem" data-open="${l.id}">${svg('open')}Open library</button>
      <button role="menuitem" data-info="${l.id}">${svg('info')}Get info…</button>
      <button role="menuitem" data-pin="${l.id}">${svg('pin')}${isPinned(l.id) ? 'Unpin from Browse' : 'Pin to Browse'}</button>${adminItems}`;
    place(m, btn, 250);
  }
  function place(m, btn, w) {
    document.body.append(m);
    const r = btn.getBoundingClientRect(), h = m.offsetHeight;
    m.style.width = w + 'px';
    m.style.left = Math.max(8, Math.min(innerWidth - w - 8, r.right - w)) + 'px';
    m.style.top = (r.bottom + 6 + h > innerHeight ? Math.max(8, r.top - 6 - h) : r.bottom + 6) + 'px';
    m.querySelector('button').focus();
  }
  function openViewMenu(btn) {
    closeMenu(); btn.setAttribute('aria-expanded', 'true');
    const m = Object.assign(document.createElement('div'), { className: 'menu', role: 'menu' });
    m.setAttribute('aria-label', 'View');
    m.innerHTML = Object.entries(VIEWS).map(([id, [label, desc, icon]]) => `<button role="menuitemradio" class="vi" aria-checked="${id === view}" data-setview="${id}">${svg(icon)}<span class="vt"><b>${label}</b><small>${id === 'table' && role !== 'admin' ? 'Every column in a grid.' : desc}</small></span>${id === view ? svg('check', 'ck') : ''}</button>`).join('');
    place(m, btn, 300);
  }
  function openInfo(l) {
    closeMenu();
    const adm = role === 'admin' ? `<dt>Root path</dt><dd class="mono">${l.path}</dd><dt>Scan every</dt><dd>${l.every}</dd><dt>Last scan</dt><dd>${l.lastScan ?? 'Never'}</dd><dt>Added last scan</dt><dd>${l.added}</dd><dt>Failed files</dt><dd>${l.failed}</dd><dt>State</dt><dd>${statePill(l)}</dd>` : '';
    document.body.insertAdjacentHTML('beforeend', `<div class="scrim" data-close></div><aside class="drawer" role="dialog" aria-modal="true" aria-label="${l.name} info">
      <header><h2>${l.name}</h2><button class="ibtn" type="button" data-close aria-label="Close">${svg('close')}</button></header>
      <div class="body"><div class="collage">${posters(l)}</div>
        <dl><dt>Server</dt><dd>${srv(l.server).name}</dd><dt>Type</dt><dd>${l.kind}</dd><dt>Titles</dt><dd>${fmt(l.items)}</dd><dt>Updated</dt><dd>${l.updated}</dd>${adm}</dl>
        <div class="dbtns"><button class="btn primary" type="button" data-open="${l.id}">${svg('open')}Open library</button></div></div></aside>`);
    document.querySelector('.drawer .ibtn').focus();
  }
  const closeInfo = () => document.querySelectorAll('.scrim, .drawer').forEach((n) => n.remove());

  function togglePin(id) {
    const l = lib(id);
    pins = isPinned(id) ? pins.filter((p) => p !== id) : [...pins, id];
    store.set('pins', pins); closeMenu(); renderAll();
    toast(isPinned(id) ? `Pinned ${l.name} to Browse` : `Unpinned ${l.name} from Browse`);
  }

  function setScope(s) { scope = s; store.set('scope', s); renderAll(); }
  document.addEventListener('change', (e) => { if (e.target.matches('[data-scopesel]')) setScope(e.target.value); });
  document.addEventListener('click', (e) => {
    const t = e.target;
    const pinB = t.closest('[data-pin]'); if (pinB) { e.stopPropagation(); return togglePin(pinB.dataset.pin); }
    const menuB = t.closest('[data-menu]'); if (menuB) { e.stopPropagation(); return openMenu(menuB, lib(menuB.dataset.menu)); }
    const infoB = t.closest('[data-info]'); if (infoB) return openInfo(lib(infoB.dataset.info));
    if (t.closest('[data-close]')) return closeInfo();
    const doB = t.closest('[data-do]'); if (doB) { closeMenu(); return toast(`${doB.dataset.do}: mock, nothing happens`); }
    const roleB = t.closest('[data-role]'); if (roleB && roleB.closest('.mockbar')) { role = roleB.dataset.role; store.set('role', role); return renderAll(); }
    const act = t.closest('[data-act]'); if (act) { e.preventDefault(); return toast(`${act.dataset.act}: mock, nothing happens`); }
    const vm = t.closest('[data-viewmenu]'); if (vm) { e.stopPropagation(); return openViewMenu(vm); }
    const sv = t.closest('[data-setview]'); if (sv) { view = sv.dataset.setview; store.set('view', view); closeMenu(); return renderAll(); }
    const tw = t.closest('[data-tw]'); if (tw) { const id = tw.dataset.tw; openSrv = openSrv.includes(id) ? openSrv.filter((x) => x !== id) : [...openSrv, id]; store.set('open', openSrv); return renderRail(); }
    const fd = t.closest('[data-fold]'); if (fd) { const id = fd.dataset.fold; folded = folded.includes(id) ? folded.filter((x) => x !== id) : [...folded, id]; store.set('fold', folded); return renderView(); }
    const sc = t.closest('[data-scope]'); if (sc) { e.preventDefault(); setScope(sc.dataset.scope); return; }
    const sel = t.closest('[data-select]'); if (sel) { selected = sel.dataset.select; store.set('sel', selected); return renderView(); }
    const open = t.closest('[data-open]'); if (open) { e.preventDefault(); closeMenu(); closeInfo(); return toast(`Opens #/libraries/${open.dataset.open}`); }
    if (!t.closest('.menu')) closeMenu();
  });
  document.addEventListener('submit', (e) => { if (e.target.matches('[data-searchform]')) { e.preventDefault(); toast('Opens #/search?q=' + encodeURIComponent(e.target.querySelector('input').value) + ': mock, nothing happens'); } });
  document.addEventListener('keydown', (e) => { if (e.key === 'Escape') { closeMenu(); closeInfo(); } });

  renderAll();
})();
