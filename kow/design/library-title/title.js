/* One library's page: header, three tabs, Overview (a mini Home), Titles (sort, filter, A-Z) and Collections
   (movies libraries only). Sample data only. Mock only: nothing ships. State lives in the hash (#overview). */
(() => {
  const ICON = {
    pin: '<path d="M7 3.5h6M8 3.5v4.2L5.5 11h9L12 7.7V3.5M10 11v5.5"/>',
    dots: '<circle cx="4.5" cy="10" r="1.1"/><circle cx="10" cy="10" r="1.1"/><circle cx="15.5" cy="10" r="1.1"/>',
    search: '<circle cx="9" cy="9" r="5.5"/><path d="m13.2 13.2 3.3 3.3"/>',
    home: '<path d="M3.5 9.5 10 4l6.5 5.5V16h-4v-4.5h-5V16h-4z"/>',
    browse: '<path d="M4 4.5h3v11H4zM8.5 4.5h3v11h-3zM13 5l3 .8-2.4 10-3-.8z"/>',
    short: '<path d="M4 4.5h5v5H4zM11 4.5h5v5h-5zM4 11.5h5v5H4z"/><path d="M13.5 11.5v5M11 14h5"/>',
    chev: '<path d="m6 8 4 4 4-4"/>',
    play: '<path d="M7 4.5v11l8.5-5.5z"/>',
    info: '<circle cx="10" cy="10" r="7"/><path d="M10 9v4.5M10 6.6v.1"/>',
    back: '<path d="M16 10H5M9 6l-4 4 4 4"/>',
    server: '<path d="M3.5 4.5h13v4.5h-13zM3.5 11h13v4.5h-13zM6.5 6.8v.1M6.5 13.3v.1"/>',
    scan: '<path d="M16 10a6 6 0 1 1-1.8-4.3M16 3.5v3h-3"/>',
  };
  const svg = (n, c = '') => `<svg class="i ${c}" viewBox="0 0 20 20" aria-hidden="true">${ICON[n]}</svg>`;

  const NAMES = {
    series: ['Mushishi', 'Cowboy Bebop', 'Trigun', 'Monster', 'Planetes', 'Paranoia Agent', 'Ergo Proxy', 'Haibane Renmei', 'Samurai Champloo', 'Death Note', 'Steins;Gate', 'Hunter x Hunter', 'Fullmetal Alchemist', 'Great Teacher Onizuka', 'Bleach', 'Naruto', 'One Piece', 'Texhnolyze', 'Serial Experiments Lain', 'Akira', 'Berserk', 'Vinland Saga', 'Frieren', 'Dandadan', 'Odd Taxi', 'Mob Psycho 100', 'Violet Evergarden', 'Clannad', 'Gintama', 'Kaiji', 'Nana', 'Pluto', 'Ping Pong', 'Gungrave', 'Black Lagoon', 'Baccano', 'Durarara', 'Eureka Seven', 'Toradora', 'Cardcaptor Sakura'],
    movies: ['Arrival', 'Heat', 'Paprika', 'Stalker', 'Drive', 'Alien', 'Ran', 'Solaris', 'Blade Runner', 'Dune', 'Sicario', 'Prisoners', 'Her', 'Parasite', 'Oldboy', 'Akira', 'Tenet', 'Inception', 'Interstellar', 'Casino', 'Zodiac', 'Collateral', 'Aliens', 'Terminator', 'The Thing', 'Ikiru', 'Seven Samurai', 'Yojimbo', 'Roma', 'Amelie', 'Gattaca', 'Moon', 'Ex Machina', 'Annihilation', 'Hero', 'Ghost in the Shell', 'Perfect Blue', 'Millennium Actress', 'Tokyo Godfathers', 'Spirited Away'],
  };
  const GENRES = ['Action', 'Drama', 'Sci-fi', 'Thriller', 'Comedy', 'Mystery', 'Fantasy'];
  const hash = (s) => [...s].reduce((n, ch) => (n * 31 + ch.charCodeAt(0)) >>> 0, 7);
  const LIBS = {
    anime: { id: 'lib_anime', name: 'Anime', kind: 'series', unit: 'series', total: 53, scanned: '2 hours ago', path: '/srv/media/anime' },
    cinema: { id: 'lib_cinema', name: 'Cinema 4K', kind: 'movies', unit: 'movies', total: 412, scanned: '25 minutes ago', path: '/srv/media/cinema' },
  };
  const COLLECTIONS = ['Alien', 'Terminator', 'Blade Runner', 'Dune', 'Akira & friends', 'Kurosawa', 'Nolan', 'Villeneuve', 'Ghibli', 'Heist films', 'Cyberpunk', 'Space'];
  const titles = (lib) => NAMES[lib.kind].map((name, i) => {
    const h = hash(name);
    return { id: name, name, year: 1985 + (h % 40), genre: GENRES[h % GENRES.length], added: i, hue: h % 360, fresh: i % 7 === 0, seen: h % 3 === 0 };
  });

  const store = {
    get(k, d) { try { return JSON.parse(localStorage.getItem('kowmock3.' + k)) ?? d; } catch { return d; } },
    set(k, v) { localStorage.setItem('kowmock3.' + k, JSON.stringify(v)); },
  };
  let libKey = new URLSearchParams(location.search).get('lib') || store.get('lib', 'anime');
  if (!LIBS[libKey]) libKey = 'anime';
  let pinned = store.get('pinned', false);
  let role = store.get('role', 'user');
  const f = { sort: 'name', genre: '', unseen: false, q: '' };
  const lib = () => LIBS[libKey];
  const tabs = () => (lib().kind === 'movies' ? ['overview', 'titles', 'collections'] : ['overview', 'titles']);
  const TAB_NAMES = { overview: 'Overview', titles: 'Titles', collections: 'Collections' };
  const tab = () => { const t = location.hash.slice(1); return tabs().includes(t) ? t : 'overview'; };
  const fmt = (n) => n.toLocaleString('en-US');

  const poster = (t, cls = '') => `<button class="pt ${cls}" type="button" data-act="Opens #/title/${t.id}" style="--h:${t.hue}"><div class="art"><b>${t.name[0]}</b>${t.fresh ? '<span class="dot" title="New"></span>' : ''}${cls === 'wide' ? `<span class="prog"><i style="width:${20 + (t.hue % 60)}%"></i></span>` : ''}</div><p class="t">${t.name}</p><p class="d">${cls === 'wide' ? `${lib().kind === 'movies' ? t.year : 'S1 · E' + (1 + t.hue % 9)} · ${30 + (t.hue % 90)} min left` : t.year}</p></button>`;

  /* ---------- chrome ---------- */
  document.body.insertAdjacentHTML('afterbegin', `<div class="backdrop" aria-hidden="true"><i></i><i></i><i></i></div>
  <div class="app"><header class="topbar">
    <a class="brand" href="#" aria-label="KOW home"><svg viewBox="0 0 24 24" aria-hidden="true" stroke-linecap="square"><path d="M6 4v16M18 4 8.5 12.5M11.5 10.5 18 20"/></svg>KOW</a>
    <nav class="nav" aria-label="Main"><button type="button" aria-label="Home" data-act="Opens #/">${svg('home')}</button><button type="button" aria-label="Browse libraries" aria-current="page">${svg('browse')}</button><button type="button" aria-label="Search" data-act="Opens the search">${svg('search')}</button><span class="sep"></span><button type="button" aria-label="Personal shortcuts" data-act="Shortcuts">${svg('short')}</button></nav>
    <div class="tools"><button class="avatar" type="button" aria-label="Account menu">QV</button></div>
  </header>
  <nav class="rail" aria-label="Side rail"><ul id="rail"></ul></nav>
  <main class="canvas" id="canvas"></main></div>
  <div class="mockbar glass" role="group" aria-label="Mock controls">Library
    <span class="seg"><button type="button" data-lib="anime">Anime (series)</button><button type="button" data-lib="cinema">Cinema 4K (movies)</button></span>
    View as <span class="seg"><button type="button" data-role="user">User</button><button type="button" data-role="admin">Admin</button></span></div>`);

  const rail = () => {
    const kid = (k) => `<a class="lib" href="#" data-lib="${k}"${libKey === k ? ' aria-current="true"' : ''}>${LIBS[k].name}</a>`;
    document.getElementById('rail').innerHTML = `
      <li><a href="#" data-act="Opens #/">${svg('back')}<span>Back to app</span></a></li>
      <li class="rdiv" role="separator"></li>
      <li><a href="#" data-act="Opens #/search">${svg('search')}<span>Search</span></a></li>
      <li class="rdiv" role="separator"></li>
      <li><a href="#" aria-current="page">${svg('browse')}<span>Browse</span></a>
        <div class="sub tree"><a class="sc" href="#" data-act="Pinned">${svg('pin')}<span>Pinned</span><em>${pinned ? 1 : 0}</em></a>
          <a class="sc" href="#" data-act="All libraries"><span>All libraries</span></a>
          <p class="glabel">Servers</p>
          <div class="srv"><div class="srow"><button class="tw" type="button" aria-expanded="true" aria-label="Collapse moss">${svg('chev')}</button><a class="sc" href="#" data-act="moss">${svg('server')}<span>moss</span></a></div>
          <div class="kids">${kid('anime')}${kid('cinema')}</div></div></div></li>`;
  };

  /* ---------- tabs ---------- */
  const place = () => {
    const strip = document.querySelector('.tabs'), on = strip && strip.querySelector('[aria-selected="true"]');
    if (!on) return;
    strip.style.setProperty('--cx', on.offsetLeft + 'px'); strip.style.setProperty('--cw', on.offsetWidth + 'px');
    requestAnimationFrame(() => strip.setAttribute('data-ready', ''));
  };

  const overview = () => {
    const all = titles(lib()), hero = all[3];
    const recent = [...all].sort((a, b) => b.added - a.added).slice(0, 14);
    const cont = all.filter((t) => t.seen).slice(0, 5);
    const byYear = [...all].sort((a, b) => b.year - a.year).slice(0, 14);
    const genre = GENRES[hash(lib().name) % GENRES.length];
    const inGenre = all.filter((t) => t.genre === genre).slice(0, 14);
    const shelf = (name, items, more, cls = '') => `<section class="shelf2" aria-label="${name}"><div class="sh"><h2>${name}</h2>${more ? `<a href="#titles">${more}</a>` : ''}</div><div class="row2 ${cls}">${items.map((t) => poster(t, cls)).join('')}</div></section>`;
    return `<section class="hero" style="--hero:linear-gradient(135deg, hsl(${hero.hue} 45% 32%), hsl(${(hero.hue + 50) % 360} 45% 12%))" aria-label="Featured">
        <span class="kick">Featured in ${lib().name}</span><h2>${hero.name}</h2>
        <p class="meta">${hero.year} · ${hero.genre} · ${lib().kind === 'movies' ? '2 h 4 min' : '3 seasons'}</p>
        <p class="blurb">A slow, quiet story that keeps its secrets. Sample text for the featured title of this library, taken from its metadata.</p>
        <div class="ctas"><button class="btn primary" type="button" data-act="Plays ${hero.name}">${svg('play')}Play</button><button class="btn" type="button" data-act="Opens #/title/${hero.id}">${svg('info')}Details</button></div></section>
      ${shelf('Continue watching', cont, '', 'wide')}
      ${shelf('Recently added', recent, `All ${fmt(lib().total)} ${lib().unit}`)}
      ${shelf(`${genre}`, inGenre, 'See all')}
      ${shelf(lib().kind === 'movies' ? 'Newest releases' : 'Newest series', byYear, '')}`;
  };

  const lettersOf = (list) => new Set(list.map((t) => (/[A-Z]/i.test(t.name[0]) ? t.name[0].toUpperCase() : '#')));
  const filtered = () => {
    let list = titles(lib());
    if (f.genre) list = list.filter((t) => t.genre === f.genre);
    if (f.unseen) list = list.filter((t) => !t.seen);
    if (f.q) list = list.filter((t) => t.name.toLowerCase().includes(f.q.toLowerCase()));
    return list.sort(f.sort === 'name' ? (a, b) => a.name.localeCompare(b.name) : f.sort === 'year' ? (a, b) => b.year - a.year : (a, b) => b.added - a.added);
  };
  const titlesGrid = () => {
    const list = filtered(), have = lettersOf(list);
    const az = ['#', ...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'].map((c) => `<button type="button" data-az="${c}"${have.has(c) ? '' : ' disabled'} aria-label="Jump to ${c}">${c}</button>`).join('');
    document.getElementById('tbody').innerHTML = `<div class="grid2" id="grid">${list.map((t) => `<div data-l="${/[A-Z]/i.test(t.name[0]) ? t.name[0].toUpperCase() : '#'}">${poster(t)}</div>`).join('') || '<p class="note2">No titles match these filters.</p>'}</div>${f.sort === 'name' ? `<div class="az" aria-label="Jump to letter">${az}</div>` : '<span></span>'}`;
    document.getElementById('count').textContent = `${fmt(list.length === titles(lib()).length ? lib().total : list.length)} ${lib().unit}`;
  };
  const titlesTab = () => {
    const sel = (key, label, opts) => `<label class="sel"><span class="sr">${label}</span><select data-f="${key}">${opts.map(([v, n]) => `<option value="${v}"${f[key] === v ? ' selected' : ''}>${n}</option>`).join('')}</select>${svg('chev')}</label>`;
    return `<div class="ttools" role="toolbar" aria-label="Sort and filter">
        <span class="count" id="count" aria-live="polite"></span>
        ${sel('genre', 'Genre', [['', 'All genres'], ...GENRES.map((g) => [g, g])])}
        <button class="chip" type="button" data-unseen aria-pressed="${f.unseen}">Unwatched</button>
        <span class="grow"></span>
        <label class="find">${svg('search')}<span class="sr">Find in ${lib().name}</span><input type="search" data-q placeholder="Find in ${lib().name}" value="${f.q}"></label>
        ${sel('sort', 'Sort by', [['name', 'Title A–Z'], ['year', 'Release year'], ['added', 'Date added']])}</div>
      <div class="tgrid" id="tbody"></div>`;
  };
  const collections = () => `<div class="cgrid">${COLLECTIONS.map((c) => { const h = hash(c) % 360; return `<button class="coll" type="button" data-act="Opens collection ${c}"><div class="stack" aria-hidden="true"><i style="--h:${h}"></i><i style="--h:${(h + 40) % 360}"></i><i style="--h:${(h + 80) % 360}"></i></div><b>${c}</b><span>${3 + (h % 6)} movies</span></button>`; }).join('')}</div>`;

  const render = () => {
    const t = tab(), l = lib();
    document.title = `${l.name} · KOW mock`;
    document.body.dataset.role = role;
    document.querySelectorAll('.mockbar [data-lib]').forEach((b) => b.setAttribute('aria-pressed', b.dataset.lib === libKey));
    document.querySelectorAll('.mockbar [data-role]').forEach((b) => b.setAttribute('aria-pressed', b.dataset.role === role));
    rail();
    document.getElementById('canvas').innerHTML = `
      <p class="crumb"><a href="#" data-act="Opens #/library">Browse</a> › moss</p>
      <div class="lhead"><div><h1>${l.name}</h1><p class="lead"><b>${fmt(l.total)}</b> ${l.unit} · scanned ${l.scanned}${role === 'admin' ? ` · <span class="mono">${l.path}</span>` : ''}</p></div>
        <div class="acts">${role === 'admin' ? `<button class="ibtn" type="button" data-act="Scan ${l.name}" aria-label="Scan library">${svg('scan')}<span class="tip">Scan library</span></button>` : ''}
          <button class="ibtn pin" type="button" data-pin aria-pressed="${pinned}" aria-label="${pinned ? 'Unpin' : 'Pin'} ${l.name}">${svg('pin')}<span class="tip">${pinned ? 'Unpin from Browse' : 'Pin to Browse'}</span></button>
          <button class="ibtn" type="button" data-act="${l.name} actions" aria-label="${l.name} actions">${svg('dots')}</button></div></div>
      <div class="tabbar"><div class="tabs" role="tablist" aria-label="${l.name}"><span class="cap" aria-hidden="true"></span>${tabs().map((n) => `<button role="tab" type="button" data-tab="${n}" aria-selected="${n === t}" tabindex="${n === t ? 0 : -1}">${TAB_NAMES[n]}</button>`).join('')}</div></div>
      <section role="tabpanel" aria-label="${TAB_NAMES[t]}">${t === 'overview' ? overview() : t === 'titles' ? titlesTab() : collections()}</section>`;
    if (t === 'titles') titlesGrid();
    place();
  };

  let timer;
  const toast = (m) => { document.querySelector('.toast2')?.remove(); document.body.insertAdjacentHTML('beforeend', `<div class="toast2" role="status">${m}: mock, nothing happens</div>`); clearTimeout(timer); timer = setTimeout(() => document.querySelector('.toast2')?.remove(), 1800); };
  document.addEventListener('click', (e) => {
    const t = e.target;
    const tb = t.closest('[data-tab]'); if (tb) { location.hash = tb.dataset.tab; return; }
    const lb = t.closest('[data-lib]'); if (lb) { e.preventDefault(); libKey = lb.dataset.lib; store.set('lib', libKey); pinned = false; return render(); }
    const rb = t.closest('[data-role]'); if (rb) { role = rb.dataset.role; store.set('role', role); return render(); }
    if (t.closest('[data-pin]')) { pinned = !pinned; store.set('pinned', pinned); return render(); }
    if (t.closest('[data-unseen]')) { f.unseen = !f.unseen; return render(); }
    const az = t.closest('[data-az]'); if (az) { document.querySelector(`#grid [data-l="${az.dataset.az}"]`)?.scrollIntoView({ behavior: 'smooth', block: 'start' }); return; }
    const act = t.closest('[data-act]'); if (act) { e.preventDefault(); toast(act.dataset.act); }
  });
  document.addEventListener('change', (e) => { const k = e.target.dataset.f; if (k) { f[k] = e.target.value; render(); } });
  document.addEventListener('input', (e) => { if (e.target.matches('[data-q]')) { f.q = e.target.value; titlesGrid(); } });
  document.addEventListener('keydown', (e) => {
    const cur = e.target.closest?.('[role="tab"]'); if (!cur || !['ArrowLeft', 'ArrowRight'].includes(e.key)) return;
    const all = tabs(), i = all.indexOf(cur.dataset.tab), n = all[(i + (e.key === 'ArrowRight' ? 1 : -1) + all.length) % all.length];
    e.preventDefault(); location.hash = n; requestAnimationFrame(() => document.querySelector(`[data-tab="${n}"]`)?.focus());
  });
  window.addEventListener('hashchange', render);
  window.addEventListener('resize', place);
  render();
})();
