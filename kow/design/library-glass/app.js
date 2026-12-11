/* Renders the library screen from KOW_DATA. ?state= loading | empty | error | offline | jobs-error
   shows the defined states. No value here is typed in twice: counts, the finding, the strips and the
   totals are all computed from the rows. */
(() => {
  const D = window.KOW_DATA;
  const NOW = new Date(D.NOW);
  const params = new URLSearchParams(location.search);
  const state = params.get('state') || 'ready';
  const $ = id => document.getElementById(id);
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const pad = n => String(n).padStart(2, '0');
  const hm = d => pad(d.getHours()) + ':' + pad(d.getMinutes());
  const hms = d => hm(d) + ':' + pad(d.getSeconds());
  const sameDay = (a, b) => a.toDateString() === b.toDateString();
  const dayWord = d => sameDay(d, NOW) ? 'Today' : sameDay(d, new Date(NOW - 864e5)) ? 'Yesterday' : d.toISOString().slice(0, 10);
  const when = s => { const d = new Date(s); return dayWord(d) + ' ' + hm(d); };
  const dur = (a, b) => { const s = Math.round((new Date(b) - new Date(a)) / 1000), m = Math.floor(s / 60); return m ? m + ' m ' + pad(s % 60) + ' s' : s + ' s'; };
  const sgn = (n, p) => n === 0 ? '0' : (p === '-' ? '−' : '+') + n.toLocaleString('en-GB');
  const lib = id => D.libraries.find(l => l.id === id);
  const KIND = k => k === 'movies' ? 'Movies' : 'Series';
  const DASH = '<span class="dash" aria-label="none">—</span>';

  const ICONS = {
    dashboard: '<path d="M3 3h5v7H3zM12 3h5v4h-5zM12 10h5v7h-5zM3 13h5v4H3z"/>',
    libraries: '<path d="M3 5.5A1.5 1.5 0 0 1 4.5 4H8l1.5 2H15.5A1.5 1.5 0 0 1 17 7.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/>',
    inspector: '<path d="M5 2.5h6l4 4V16a1.5 1.5 0 0 1-1.5 1.5h-8.5A1.5 1.5 0 0 1 3.5 16V4A1.5 1.5 0 0 1 5 2.5z"/><path d="M10.5 2.5V7H15"/>',
    policy: '<path d="M4 6h12M4 14h12"/><circle cx="8" cy="6" r="1.8"/><circle cx="13" cy="14" r="1.8"/>',
    acquisition: '<path d="M10 3v10M6 9.5l4 4 4-4M4 16.5h12"/>',
    logs: '<path d="M4 5h12M4 9h12M4 13h7"/><path d="m13 14.5 1.5 1.5 3-3.5"/>',
    apidocs: '<path d="m7.5 6.5-4 3.5 4 3.5M12.5 6.5l4 3.5-4 3.5M11 4.5 9 15.5"/>',
    users: '<circle cx="10" cy="7" r="3"/><path d="M4 16.5c.7-3 3-4.5 6-4.5s5.3 1.5 6 4.5"/>',
  };
  const NAV = [['dashboard', 'Dashboard'], ['libraries', 'Libraries'], ['inspector', 'Inspector'], null,
               ['policy', 'Policy'], ['acquisition', 'Acquisition'], ['users', 'Users'], null,
               ['logs', 'Logs'], ['apidocs', 'API docs']];
  $('rail').innerHTML = NAV.map(n => n ? `<li class="${n[0]}"><a href="#" ${n[0] === 'libraries' ? 'aria-current="page"' : ''} aria-label="${n[1]}"><svg viewBox="0 0 20 20" aria-hidden="true">${ICONS[n[0]]}</svg><span class="lbl">${n[1]}</span><span class="tip" aria-hidden="true">${n[1]}</span></a></li>` : '<li class="gap" aria-hidden="true"></li>').join('');

  // ---- shell: rail toggle, header search, menus. State is local; nothing here calls moss. ----
  const app = $('app'), toggle = $('nav-toggle'), phone = matchMedia('(max-width: 860px)');
  const KEY = 'kow.rail';
  const setRail = (open, save) => {
    app.dataset.rail = open ? 'open' : 'closed';
    toggle.setAttribute('aria-expanded', String(open));
    toggle.setAttribute('aria-label', open ? 'Collapse navigation' : 'Expand navigation');
    toggle.title = open ? 'Collapse navigation' : 'Expand navigation';
    if (save) { try { localStorage.setItem(KEY, open ? 'open' : 'closed'); } catch (e) { /* storage blocked: the choice lasts for this visit */ } }
  };
  let saved = null; try { saved = localStorage.getItem(KEY); } catch (e) { /* storage blocked */ }
  setRail(saved === 'open', false);
  requestAnimationFrame(() => requestAnimationFrame(() => app.classList.add('anim')));
  toggle.addEventListener('click', () => setRail(app.dataset.rail !== 'open', true));
  $('who-addr').textContent = D.mossAddress;

  // the toast says what a mock action would have done; no request is sent
  let toastTimer;
  const toast = msg => { const t = $('toast'); t.textContent = msg; t.hidden = false; clearTimeout(toastTimer); toastTimer = setTimeout(() => { t.hidden = true; }, 3800); };

  // dropdown menus: click or ArrowDown opens, arrows move, Escape / outside click / choosing closes and returns focus
  const menus = [['actions-btn', 'actions-menu'], ['user-btn', 'user-menu']].map(([b, m]) => ({ btn: $(b), menu: $(m) }));
  const items = m => [...m.menu.querySelectorAll('[role="menuitem"]')];
  function closeMenu(m, focusBtn) { if (m.menu.hidden) return; m.menu.hidden = true; m.btn.setAttribute('aria-expanded', 'false'); if (focusBtn) m.btn.focus(); }
  function openMenu(m, focusItem) {
    menus.forEach(o => o !== m && closeMenu(o));
    m.menu.hidden = false; m.btn.setAttribute('aria-expanded', 'true');
    if (focusItem !== undefined) { const it = items(m); (focusItem === 'last' ? it[it.length - 1] : it[0]).focus(); }
  }
  menus.forEach(m => {
    m.btn.addEventListener('click', () => m.menu.hidden ? openMenu(m) : closeMenu(m, true));
    m.btn.addEventListener('keydown', e => {
      if (e.key === 'ArrowDown') { e.preventDefault(); openMenu(m, 'first'); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); openMenu(m, 'last'); }
    });
    m.menu.addEventListener('keydown', e => {
      const it = items(m), i = it.indexOf(document.activeElement);
      if (e.key === 'ArrowDown') { e.preventDefault(); it[(i + 1) % it.length].focus(); }
      else if (e.key === 'ArrowUp') { e.preventDefault(); it[(i - 1 + it.length) % it.length].focus(); }
      else if (e.key === 'Home') { e.preventDefault(); it[0].focus(); }
      else if (e.key === 'End') { e.preventDefault(); it[it.length - 1].focus(); }
      else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); closeMenu(m, true); }
      else if (e.key === 'Tab') closeMenu(m);
    });
    m.menu.addEventListener('click', e => {
      const it = e.target.closest('[role="menuitem"]'); if (!it) return;
      closeMenu(m, true);
      toast(it.dataset.real || it.dataset.act + ': mock action in this prototype, nothing was sent to moss.');
    });
  });
  document.addEventListener('click', e => { menus.forEach(m => { if (!m.menu.hidden && !m.menu.contains(e.target) && !m.btn.contains(e.target)) closeMenu(m); }); });

  // the header search filters the library table by name and path, and does nothing else
  const topbar = $('topbar'), sInput = $('search'), sToggle = $('search-toggle');
  const openSearch = () => { if (phone.matches) topbar.classList.add('searching'); sInput.focus(); };
  sToggle.addEventListener('click', openSearch);
  sInput.addEventListener('blur', () => { if (!sInput.value) topbar.classList.remove('searching'); });
  sInput.addEventListener('keydown', e => { if (e.key === 'Escape') { sInput.blur(); } });
  document.addEventListener('keydown', e => {
    if (e.key !== '/' || e.ctrlKey || e.metaKey || e.altKey) return;
    const t = e.target, tag = t && t.tagName;
    if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || (t && t.isContentEditable)) return;
    e.preventDefault(); openSearch();
  });
  document.addEventListener('keydown', e => { if (e.key === 'Escape') menus.forEach(m => closeMenu(m, !m.menu.hidden)); });

  // one shape per state, so status never rests on colour alone
  const SHAPE = {
    ok: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor"/></svg>',
    run: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor"/></svg>',
    bad: '<svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor"/></svg>',
    none: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" stroke-width="1.5"/></svg>',
  };
  const pill = (cls, shape, text) => `<span class="pill ${cls}">${SHAPE[shape]}${text}</span>`;

  // derived from the rows
  const running = id => D.jobs.find(j => j.library === id && j.status === 'running');
  const status = l => {
    const j = running(l.id);
    if (j) return { k: 'running', html: pill('', 'run', j.kind === 'scan' ? 'Scanning' : 'Matching metadata') };
    if (!l.last_scan_at) return { k: 'new', html: pill('', 'none', 'Not scanned yet') };
    if (l.scan.failed.length) return { k: 'failed', html: pill('neg', 'bad', 'Failed files') };
    return { k: 'ok', html: pill('', 'ok', 'Scanned') };
  };
  const rows = D.libraries.map(l => ({ l, st: status(l) }));
  const tabs = [['all', 'All', () => true], ['running', 'Running', r => r.st.k === 'running'], ['failed', 'Failed files', r => r.st.k === 'failed'], ['new', 'Not scanned', r => r.st.k === 'new']];
  let tab = 'all', q = '', selected = (rows.find(r => r.st.k === 'failed') || rows[0]).l.id;

  // scans today: 12 hours from 00:00, one bar per job, a line at now
  const WIN = 12 * 36e5, DAY0 = new Date(NOW); DAY0.setHours(0, 0, 0, 0);
  const frac = t => Math.min(1, Math.max(0, (new Date(t) - DAY0) / WIN)) * 100;
  const strip = l => {
    const bars = D.jobs.filter(j => j.library === l.id).map(j => {
      const end = j.finished_at || D.NOW, left = frac(j.started_at), w = frac(end) - left;
      const cls = j.kind === 'metadata' ? 'meta' : j.result && j.result.failed ? 'fail' : '';
      const label = `${j.kind === 'scan' ? 'Scan' : 'Metadata'} ${hm(new Date(j.started_at))} to ${j.finished_at ? hm(new Date(j.finished_at)) : 'now'}`;
      return `<b class="${cls}" style="left:${left.toFixed(2)}%;width:${w.toFixed(2)}%" title="${label}"></b>`;
    }).join('');
    return `<span class="strip" role="img" aria-label="Jobs today for ${esc(l.name)}">${bars}<u style="left:${frac(D.NOW).toFixed(2)}%" title="Now ${hm(NOW)}"></u></span>`;
  };

  function header() {
    const stale = state === 'offline';
    $('banner').innerHTML = stale ? `<div class="banner" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M7 1.5 13 12H1zM7 5.5v3M7 10.3v.2"/></svg><span>Can't reach moss at <span class="mono">${D.mossAddress}</span>. Last success ${hms(new Date(D.lastGood))}. Showing that data, which is now stale.</span><button class="btn" type="button" data-retry>Retry</button></div>` : '';
    $('legend').innerHTML = state === 'ready' || state === 'offline' || state === 'jobs-error' ? '<span><i style="background:var(--scan)"></i>Scan</span><span><i style="background:var(--fail)"></i>Scan with failed files</span><span><i style="background:var(--meta)"></i>Metadata</span>' : '';
  }

  function tabsBar() {
    const none = state === 'empty' || state === 'error' || state === 'loading';
    $('tabs').innerHTML = tabs.map(([id, label, fn]) => `<button role="tab" type="button" aria-selected="${tab === id}" data-tab="${id}">${label}<span class="n">${none ? '—' : rows.filter(fn).length}</span></button>`).join('');
  }

  const COLS = '<colgroup><col class="c-name"><col class="c-every"><col class="c-last"><col class="c-add"><col class="c-rem"><col class="c-fail"><col class="c-strip"><col class="c-state"><col class="c-act"></colgroup>';
  const HEAD = '<thead><tr><th>Library</th><th class="c-every">Every</th><th>Last scan</th><th class="n">Added</th><th class="n c-rem">Removed</th><th class="n">Failed</th><th><span class="axis"><span>00:00</span><span>06:00</span><span>12:00</span></span></th><th>State</th><th><span class="sr">Actions</span></th></tr></thead>';

  function tableBlock() {
    const el = $('table-block');
    if (state === 'loading') {
      const cls = ['name', 'every', 'last', 'add', 'rem', 'c-fail-n', 'strip-c', 'state'];
      el.innerHTML = `<table>${COLS}${HEAD}<tbody>${rows.map(() => `<tr>${cls.map(c => `<td class="${c}"><span class="sk" style="width:${c === 'strip-c' ? '90%' : '65%'}"></span></td>`).join('')}<td class="act"></td></tr>`).join('')}</tbody></table>`;
      $('count').textContent = ''; return;
    }
    if (state === 'empty') { el.innerHTML = `<table>${COLS}${HEAD}</table><div class="empty" role="status">moss reports no libraries.<button class="btn" type="button" data-retry>Refresh</button></div>`; $('count').textContent = '0 libraries'; return; }
    if (state === 'error') { el.innerHTML = `<table>${COLS}${HEAD}</table><div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load libraries (<span class="mono">GET /api/v1/libraries</span> returned 503). Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`; $('count').textContent = ''; return; }
    const fn = tabs.find(t => t[0] === tab)[2];
    const shown = rows.filter(fn).filter(r => !q || (r.l.name + ' ' + r.l.root_path).toLowerCase().includes(q));
    $('count').textContent = shown.length + (shown.length === 1 ? ' library' : ' libraries');
    const body = shown.map(({ l, st }) => {
      const sc = l.scan, nf = sc ? sc.failed.length : null;
      const NB = '\u00a0', meta = [KIND(l.kind), 'every' + NB + l.scan_interval_hours + NB + 'h', l.last_scan_at ? when(l.last_scan_at).replace(' ', NB) : 'not' + NB + 'scanned'].join(' · ') + (sc ? `<br>${sc.added} added · ${sc.removed} removed · ${nf} failed` : '');
      return `<tr ${l.id === selected ? 'data-selected' : ''}>
        <td class="name"><button type="button" class="nm" data-pick="${l.id}" aria-pressed="${l.id === selected}">${esc(l.name)}</button><span class="p mono" title="${esc(l.root_path)}">${esc(l.root_path)}</span><span class="meta2">${meta}<span class="mono">${esc(l.root_path)}</span></span></td>
        <td class="every dim">${l.scan_interval_hours} h</td>
        <td class="last dim" title="${l.last_scan_at ? esc(l.last_scan_at.replace('T', ' ')) : ''}">${l.last_scan_at ? when(l.last_scan_at) : DASH}</td>
        <td class="n add dim">${sc ? sgn(sc.added) : DASH}</td>
        <td class="n rem c-rem dim">${sc ? sgn(sc.removed, '-') : DASH}</td>
        <td class="n c-fail-n key">${sc ? nf : DASH}</td>
        <td class="strip-c">${strip(l)}</td>
        <td class="state">${st.html}</td>
        <td class="act">${nf ? `<button type="button" data-pick="${l.id}" data-scroll>View failed files</button>` : ''}</td>
      </tr>`;
    }).join('');
    el.innerHTML = `<table>${COLS}${HEAD}<tbody>${body}</tbody></table>` + (shown.length ? '' : `<div class="empty" role="status">No library matches${q ? ` “${esc(q)}”` : ' this view'}.</div>`);
  }

  const bigHead = (id, title, meta) => `<header><h2 id="${id}">${title}</h2><span class="meta">${meta || ''}</span></header>`;
  function failedPanel() {
    const el = $('failed');
    if (state === 'loading') { el.innerHTML = bigHead('failed-h', 'Failed files') + Array(3).fill('<div class="nest frow"><span class="sk" style="width:80%"></span><span class="sk" style="width:35%"></span></div>').join(''); return; }
    if (state === 'empty' || state === 'error') { el.innerHTML = bigHead('failed-h', 'Failed files') + '<div class="empty" role="status">Pick a library to see its failed files.</div>'; return; }
    const l = lib(selected), f = l.scan ? l.scan.failed : [];
    el.innerHTML = bigHead('failed-h', `Failed files in the last ${esc(l.name)} scan`, l.last_scan_at ? `${f.length} ${f.length === 1 ? 'file' : 'files'} · finished ${when(l.last_scan_at)}` : '') +
      (f.length ? f.map(x => `<div class="nest frow"><span class="p mono" title="${esc(x.path)}">${esc(x.path)}</span><span class="m">${esc(x.message)}</span></div>`).join('') + `<p class="note">The scan skipped these files. They are missing from ${esc(l.name)} until a later scan reads them.</p>`
        : `<div class="empty" role="status">${l.last_scan_at ? `The last ${esc(l.name)} scan had no failed files.` : `${esc(l.name)} has not been scanned yet.`}</div>`);
  }

  function jobsPanel() {
    const el = $('jobs');
    if (state === 'loading') { el.innerHTML = bigHead('jobs-h', 'Jobs') + Array(3).fill('<div class="nest jrow"><span class="sk" style="width:60%"></span><span class="sk" style="width:50px"></span></div>').join(''); return; }
    if (state === 'jobs-error') { el.innerHTML = bigHead('jobs-h', 'Jobs') + `<div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load jobs. Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`; return; }
    if (state === 'empty') { el.innerHTML = bigHead('jobs-h', 'Jobs') + '<div class="empty" role="status">No jobs since moss started.</div><p class="note">moss keeps jobs in memory, so this list is empty after a restart.</p>'; return; }
    if (state === 'error') { el.innerHTML = bigHead('jobs-h', 'Jobs') + '<div class="empty" role="status">Jobs are not loaded.</div>'; return; }
    const order = [...D.jobs.filter(j => j.status === 'running').sort((a, b) => a.started_at < b.started_at ? -1 : 1), ...D.jobs.filter(j => j.status !== 'running').sort((a, b) => a.finished_at < b.finished_at ? 1 : -1)];
    const CAP = 2, list = order.slice(0, CAP);
    const nm = j => (j.kind === 'scan' ? 'Scan' : 'Metadata') + ' · ' + lib(j.library).name;
    const item = j => {
      if (j.status === 'running') {
        const p = j.progress, sub = `<div class="s">${p.phase} · started ${hm(new Date(j.started_at))}</div>`;
        if (p.total) { const pc = (p.done / p.total * 100).toFixed(1); return `<div class="nest jrow"><div><div class="t">${nm(j)}</div>${sub}</div>${pill('', 'run', 'Running')}<div class="bar-l"><span>${p.done.toLocaleString('en-GB')} of ${p.total.toLocaleString('en-GB')} matched</span><span>${pc}%</span></div><div class="bar" role="progressbar" aria-label="${nm(j)}" aria-valuenow="${pc}" aria-valuemin="0" aria-valuemax="100"><i style="width:${pc}%"></i></div></div>`; }
        return `<div class="nest jrow"><div><div class="t">${nm(j)}</div>${sub}</div>${pill('', 'run', 'Running')}<div class="bar-l"><span>${p.seen.toLocaleString('en-GB')} files seen so far</span></div></div>`;
      }
      const r = j.result;
      return `<div class="nest jrow"><div><div class="t">${nm(j)}</div><div class="s">${when(j.finished_at)} · took ${dur(j.started_at, j.finished_at)}</div></div><div><div class="r">${r.added} added · ${r.removed} removed</div><div class="r2">${r.failed} failed</div></div></div>`;
    };
    el.innerHTML = bigHead('jobs-h', 'Jobs', `${order.filter(j => j.status === 'running').length} running`) + list.map(item).join('') +
      `<p class="note">${order.length > CAP ? `Showing ${CAP} of ${order.length}. ` : ''}moss keeps jobs in memory, so this list is empty after a restart.</p>`;
  }

  function render() {
    header(); tabsBar(); tableBlock(); failedPanel(); jobsPanel();
    // the main screen stretches both panels to the taller one; in the other states a panel keeps its own height
    $('lower').classList.toggle('ragged', state !== 'ready' && state !== 'offline');
  }
  document.addEventListener('click', e => {
    const t = e.target.closest('[data-tab],[data-pick],[data-retry]');
    if (!t) return;
    if (t.dataset.tab) { tab = t.dataset.tab; render(); }
    else if (t.dataset.pick) { selected = t.dataset.pick; render(); if ('scroll' in t.dataset || t.classList.contains('card-link')) $('failed').scrollIntoView({ block: 'nearest', behavior: 'smooth' }); }
    else location.search = ''; // retry: reload the live state
  });
  $('search').addEventListener('input', e => { q = e.target.value.trim().toLowerCase(); tableBlock(); });
  render();
})();
