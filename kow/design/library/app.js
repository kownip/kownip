/* Renders the library screen from KOW_DATA. ?state= loading | empty | error | offline | jobs-error
   shows the defined states; no value here is typed in twice, all of it is computed from the rows. */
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
  const dur = (a, b) => { const s = Math.round((new Date(b) - new Date(a)) / 1000), m = Math.floor(s / 60); return m ? m + ' m ' + pad(s % 60) + ' s' : s + ' s'; };
  const sgn = (n, p) => n === 0 ? '0' : (p === '-' ? '−' : '+') + n.toLocaleString('en-GB');
  const lib = id => D.libraries.find(l => l.id === id);
  const DASH = '<span class="dash" aria-label="none">—</span>';

  const ICONS = {
    dashboard: '<path d="M3 3h5v7H3zM12 3h5v4h-5zM12 10h5v7h-5zM3 13h5v4H3z"/>',
    libraries: '<path d="M3 5.5A1.5 1.5 0 0 1 4.5 4H8l1.5 2H15.5A1.5 1.5 0 0 1 17 7.5v7a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 3 14.5z"/>',
    inspector: '<path d="M5 2.5h6l4 4V16a1.5 1.5 0 0 1-1.5 1.5h-8.5A1.5 1.5 0 0 1 3.5 16V4A1.5 1.5 0 0 1 5 2.5z"/><path d="M10.5 2.5V7H15"/>',
    policy: '<path d="M4 6h12M4 14h12"/><circle cx="8" cy="6" r="1.8"/><circle cx="13" cy="14" r="1.8"/>',
    acquisition: '<path d="M10 3v10M6 9.5l4 4 4-4M4 16.5h12"/>',
    users: '<circle cx="10" cy="7" r="3"/><path d="M4 16.5c.7-3 3-4.5 6-4.5s5.3 1.5 6 4.5"/>',
  };
  const NAV = [['dashboard', 'Dashboard'], ['libraries', 'Libraries'], ['inspector', 'Inspector'], null,
               ['policy', 'Policy'], ['acquisition', 'Acquisition'], ['users', 'Users']];
  $('rail').innerHTML = NAV.map(n => n ? `<li class="${n[0]}"><a href="#" ${n[0] === 'libraries' ? 'aria-current="page"' : ''} aria-label="${n[1]}"><svg viewBox="0 0 20 20" aria-hidden="true">${ICONS[n[0]]}</svg><span class="lbl">${n[1]}</span><span class="tip" aria-hidden="true">${n[1]}</span></a></li>` : '<li class="gap" aria-hidden="true"></li>').join('');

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
    if (j) return j.kind === 'scan' ? { k: 'running', html: pill('info', 'run', 'Scanning') } : { k: 'running', html: pill('info', 'run', 'Matching metadata') };
    if (!l.last_scan_at) return { k: 'new', html: pill('', 'none', 'Not scanned yet') };
    if (l.scan.failed.length) return { k: 'failed', html: pill('neg', 'bad', 'Failed files') };
    return { k: 'ok', html: pill('pos', 'ok', 'Scanned') };
  };
  const rows = D.libraries.map(l => ({ l, st: status(l) }));
  const tabs = [['all', 'All', () => true], ['running', 'Running', r => r.st.k === 'running'], ['failed', 'Failed files', r => r.st.k === 'failed'], ['new', 'Not scanned', r => r.st.k === 'new']];
  let tab = 'all', q = '', selected = (rows.find(r => r.st.k === 'failed') || rows[0]).l.id;

  function finding() {
    const f = rows.filter(r => r.st.k === 'failed'), run = rows.filter(r => r.st.k === 'running'), nw = rows.filter(r => r.st.k === 'new');
    const parts = [];
    f.forEach(r => parts.push(`<strong>${r.l.scan.failed.length} files failed</strong> in the last ${esc(r.l.name)} scan, finished ${hm(new Date(r.l.last_scan_at))}.`));
    if (run.length) parts.push(`${run.length} ${run.length === 1 ? 'library is' : 'libraries are'} running a job now.`);
    if (nw.length) parts.push(`${esc(nw.map(r => r.l.name).join(', '))} has not been scanned yet.`);
    const link = f.length ? `<button class="card-link" type="button" data-pick="${f[0].l.id}">View failed files</button>` : '';
    return (parts.join(' ') || 'Every library was scanned without failed files.') + link;
  }

  function header() {
    const stale = state === 'offline';
    $('stamp').className = 'stamp' + (stale ? ' stale' : '');
    $('stamp').textContent = stale ? 'Stale: updated ' + hms(new Date(D.lastGood)) : 'Updated ' + hms(NOW);
    $('banner').innerHTML = stale ? `<div class="banner" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M7 1.5 13 12H1zM7 5.5v3M7 10.3v.2"/></svg><span>Can't reach moss at <span class="mono">${D.mossAddress}</span>. Last success ${hms(new Date(D.lastGood))}. Showing that data, which is now stale.</span><button class="btn" type="button" data-retry>Retry</button></div>` : '';
    $('finding').innerHTML = state === 'loading' ? '<span class="sk" style="width:380px"></span>' : state === 'empty' || state === 'error' ? 'No library data to summarise.' : finding();
  }

  function tabsBar() {
    const empty = state === 'empty' || state === 'error' || state === 'loading';
    $('tabs').innerHTML = tabs.map(([id, label, fn]) => `<button role="tab" type="button" aria-selected="${tab === id}" data-tab="${id}">${label}<span class="n">${empty ? '—' : rows.filter(fn).length}</span></button>`).join('');
  }

  const COLS = '<colgroup><col class="c-name"><col class="c-path"><col class="c-kind"><col class="c-every"><col class="c-last"><col class="c-add"><col class="c-rem"><col class="c-fail"><col class="c-state"><col class="c-act" style="width:150px"></colgroup>';
  const HEAD = '<thead><tr><th>Library</th><th>Path</th><th class="c-kind">Kind</th><th class="n">Scans every</th><th class="n">Last scan</th><th class="n">Added</th><th class="n">Removed</th><th class="n">Failed</th><th>State</th><th><span class="sr">Actions</span></th></tr></thead>';

  function tableBlock() {
    const el = $('table-block');
    if (state === 'loading') {
      el.innerHTML = `<div class="table-wrap"><table>${COLS}${HEAD}<tbody>${rows.map(() => `<tr>${['name','path','c-kind','every','last','add','rem','c-fail-n','state'].map(c => `<td class="${c}"><span class="sk" style="width:70%"></span></td>`).join('')}<td class="act"></td></tr>`).join('')}</tbody></table></div>`;
      $('count').textContent = ''; return;
    }
    if (state === 'empty') {
      el.innerHTML = `<div class="table-wrap"><table>${COLS}${HEAD}</table></div><div class="empty" role="status">moss reports no libraries.<button class="btn" type="button" data-retry>Refresh</button></div>`;
      $('count').textContent = '0 libraries'; return;
    }
    if (state === 'error') {
      el.innerHTML = `<div class="table-wrap"><table>${COLS}${HEAD}</table></div><div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load libraries (<span class="mono">GET /api/v1/libraries</span> returned 503). Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`;
      $('count').textContent = ''; return;
    }
    const fn = tabs.find(t => t[0] === tab)[2];
    const shown = rows.filter(fn).filter(r => !q || (r.l.name + ' ' + r.l.root_path).toLowerCase().includes(q));
    $('count').textContent = shown.length + (shown.length === 1 ? ' library' : ' libraries');
    const body = shown.map(({ l, st }) => {
      const sc = l.scan, nf = sc ? sc.failed.length : null;
      const meta = [l.kind === 'movies' ? 'Movies' : 'Series', 'every ' + l.scan_interval_hours + ' h', l.last_scan_at ? when(l.last_scan_at) : 'not scanned'].join(' · ') + (sc ? `<br>${sc.added} added · ${sc.removed} removed · ${nf} failed` : '');
      return `<tr ${l.id === selected ? 'data-selected' : ''}>
        <td class="name"><button type="button" data-pick="${l.id}" aria-pressed="${l.id === selected}">${esc(l.name)}</button><span class="meta2">${meta}<span class="mono">${esc(l.root_path)}</span></span></td>
        <td class="path mono" title="${esc(l.root_path)}">${esc(l.root_path)}</td>
        <td class="c-kind dim">${l.kind === 'movies' ? 'Movies' : 'Series'}</td>
        <td class="n every dim">${l.scan_interval_hours} h</td>
        <td class="n last dim" title="${l.last_scan_at ? esc(l.last_scan_at.replace('T', ' ')) : ''}">${l.last_scan_at ? when(l.last_scan_at) : DASH}</td>
        <td class="n add dim">${sc ? sgn(sc.added) : DASH}</td>
        <td class="n rem dim">${sc ? sgn(sc.removed, '-') : DASH}</td>
        <td class="n c-fail-n key">${sc ? nf : DASH}</td>
        <td class="state">${st.html}</td>
        <td class="act">${nf ? `<button type="button" data-pick="${l.id}" data-scroll>View failed files</button>` : ''}</td>
      </tr>`;
    }).join('');
    el.innerHTML = `<div class="table-wrap"><table>${COLS}${HEAD}<tbody>${body}</tbody></table></div>` + (shown.length ? '' : `<div class="empty" role="status">No library matches${q ? ` “${esc(q)}”` : ' this view'}.</div>`);
  }

  function failedPanel() {
    const el = $('failed');
    if (state === 'loading') { el.innerHTML = '<header><h2 id="failed-h">Failed files</h2></header>' + '<div class="frow"><span class="sk" style="width:80%"></span><span class="sk" style="width:35%"></span></div>'.repeat(3); return; }
    if (state === 'empty' || state === 'error') { el.innerHTML = '<header><h2 id="failed-h">Failed files</h2></header><div class="empty" role="status">Pick a library to see its failed files.</div>'; return; }
    const l = lib(selected), f = l.scan ? l.scan.failed : [];
    const head = `<header><h2 id="failed-h">Failed files in the last ${esc(l.name)} scan</h2><span class="meta">${l.last_scan_at ? f.length + (f.length === 1 ? ' file' : ' files') + ' · finished ' + when(l.last_scan_at) : ''}</span></header>`;
    el.innerHTML = head + (f.length ? f.map(x => `<div class="frow"><span class="p mono" title="${esc(x.path)}">${esc(x.path)}</span><span class="m">${esc(x.message)}</span></div>`).join('') + `<p class="note">The scan skipped these files. They are missing from ${esc(l.name)} until a later scan reads them.</p>`
      : `<div class="empty" role="status">${l.last_scan_at ? `The last ${esc(l.name)} scan had no failed files.` : `${esc(l.name)} has not been scanned yet.`}</div>`);
  }

  function jobsPanel() {
    const el = $('jobs');
    if (state === 'loading') { el.innerHTML = '<header><h2 id="jobs-h">Jobs</h2></header>' + '<div class="jrow"><span class="sk" style="width:60%"></span><span class="sk" style="width:50px"></span></div>'.repeat(5); return; }
    if (state === 'jobs-error') { el.innerHTML = `<header><h2 id="jobs-h">Jobs</h2></header><div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load jobs. Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`; return; }
    if (state === 'empty') { el.innerHTML = '<header><h2 id="jobs-h">Jobs</h2></header><div class="empty" role="status">No jobs since moss started.</div><p class="note">moss keeps jobs in memory, so this list is empty after a restart.</p>'; return; }
    if (state === 'error') { el.innerHTML = '<header><h2 id="jobs-h">Jobs</h2></header><div class="empty" role="status">Jobs are not loaded.</div>'; return; }
    const order = [...D.jobs.filter(j => j.status === 'running').sort((a, b) => a.started_at < b.started_at ? -1 : 1), ...D.jobs.filter(j => j.status !== 'running').sort((a, b) => a.finished_at < b.finished_at ? 1 : -1)];
    const CAP = 3, list = order.slice(0, CAP);
    const nm = j => (j.kind === 'scan' ? 'Scan' : 'Metadata') + ' · ' + lib(j.library).name;
    const item = j => {
      if (j.status === 'running') {
        const p = j.progress;
        if (p.total) { const pc = (p.done / p.total * 100).toFixed(1); return `<div class="jrow"><div><div class="t">${nm(j)}</div><div class="s">${p.phase} · started ${hm(new Date(j.started_at))}</div></div>${pill('info', 'run', 'Running')}<div class="bar-l"><span>${p.done.toLocaleString('en-GB')} of ${p.total.toLocaleString('en-GB')} matched</span><span>${pc}%</span></div><div class="bar" role="progressbar" aria-label="${nm(j)}" aria-valuenow="${pc}" aria-valuemin="0" aria-valuemax="100"><i style="width:${pc}%"></i></div></div>`; }
        return `<div class="jrow"><div><div class="t">${nm(j)}</div><div class="s">${p.phase} · started ${hm(new Date(j.started_at))}</div></div>${pill('info', 'run', 'Running')}<div class="bar-l"><span>${p.seen.toLocaleString('en-GB')} files seen so far</span></div></div>`;
      }
      const r = j.result;
      return `<div class="jrow"><div><div class="t">${nm(j)}</div><div class="s">${when(j.finished_at)} · took ${dur(j.started_at, j.finished_at)}</div></div><div><div class="r">${r.added} added \u00b7 ${r.removed} removed</div><div class="r2">${r.failed} failed</div></div></div>`;
    };
    el.innerHTML = `<header><h2 id="jobs-h">Jobs</h2><span class="meta">${order.filter(j => j.status === 'running').length} running</span></header>${list.map(item).join('')}` +
      `<p class="note">${order.length > CAP ? `Showing ${CAP} of ${order.length}. ` : ''}moss keeps jobs in memory, so this list is empty after a restart.</p>`;
  }

  function render() { header(); tabsBar(); tableBlock(); failedPanel(); jobsPanel(); }
  document.addEventListener('click', e => {
    const t = e.target.closest('[data-tab],[data-pick],[data-retry]');
    if (!t) return;
    if (t.dataset.tab) { tab = t.dataset.tab; render(); }
    else if (t.dataset.pick) { selected = t.dataset.pick; render(); if ('scroll' in t.dataset || t.classList.contains('card-link')) $('failed').scrollIntoView({ block: 'nearest', behavior: 'smooth' }); }
    else location.search = ''; // retry: reload the live state
  });
  $('refresh').addEventListener('click', () => { $('stamp').textContent = 'Updated ' + hms(NOW); });
  $('search').addEventListener('input', e => { q = e.target.value.trim().toLowerCase(); tableBlock(); });
  render();
})();
