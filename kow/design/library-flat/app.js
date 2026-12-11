/* Renders the library screen from KOW_DATA. ?state= loading | empty | error | offline | jobs-error
   shows the defined states. Counts, the finding, the strips and the totals are computed from the rows. */
(() => {
  const D = window.KOW_DATA;
  const NOW = new Date(D.NOW);
  const state = new URLSearchParams(location.search).get('state') || 'ready';
  const $ = id => document.getElementById(id);
  const esc = s => String(s).replace(/[&<>"]/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' }[c]));
  const pad = n => String(n).padStart(2, '0');
  const hm = d => pad(d.getHours()) + ':' + pad(d.getMinutes());
  const hms = d => hm(d) + ':' + pad(d.getSeconds());
  const sameDay = (a, b) => a.toDateString() === b.toDateString();
  const when = s => { const d = new Date(s); return (sameDay(d, NOW) ? 'Today' : 'Yesterday') + ' ' + hm(d); };
  const dur = (a, b) => { const s = Math.round((new Date(b) - new Date(a)) / 1000), m = Math.floor(s / 60); return m ? m + ' m ' + pad(s % 60) + ' s' : s + ' s'; };
  const sgn = (n, p) => n === 0 ? '0' : (p === '-' ? '−' : '+') + n.toLocaleString('en-GB');
  const lib = id => D.libraries.find(l => l.id === id);
  const DASH = '<span class="dash" aria-label="none">—</span>';
  const KIND = k => k === 'movies' ? 'Movies' : 'Series';

  const NAV = ['Dashboard', 'Libraries', 'Inspector', 'Request policy', 'Acquisition', 'Users'];
  $('nav').innerHTML = NAV.map(n => `<a href="#" ${n === 'Libraries' ? 'aria-current="page"' : ''}>${n}</a>`).join('');
  $('menu-btn').addEventListener('click', e => { const o = $('nav').classList.toggle('open'); e.currentTarget.setAttribute('aria-expanded', o); });

  const SHAPE = {
    ok: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="4" fill="currentColor"/></svg>',
    run: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" stroke-width="1.5"/><path d="M5 1.5a3.5 3.5 0 0 1 0 7z" fill="currentColor"/></svg>',
    bad: '<svg viewBox="0 0 10 10" aria-hidden="true"><path d="M5 1 9.5 9h-9z" fill="currentColor"/></svg>',
    none: '<svg viewBox="0 0 10 10" aria-hidden="true"><circle cx="5" cy="5" r="3.5" fill="none" stroke="currentColor" stroke-width="1.5"/></svg>',
  };
  const pill = (cls, shape, text) => `<span class="pill ${cls}">${SHAPE[shape]}${text}</span>`;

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
    $('legend').innerHTML = state === 'ready' || state === 'offline' || state === 'jobs-error' ? '<span><i style="background:var(--scan)"></i>Scan</span><span><i style="background:var(--fail)"></i>Scan with failed files</span><span><i style="background:var(--meta)"></i>Metadata</span>' : '';
  }

  function tabsBar() {
    const none = state === 'empty' || state === 'error' || state === 'loading';
    $('tabs').innerHTML = tabs.map(([id, label, fn]) => `<button role="tab" type="button" aria-selected="${tab === id}" data-tab="${id}">${label}<span class="n">${none ? '—' : rows.filter(fn).length}</span></button>`).join('');
  }

  const COLS = '<colgroup><col class="c-name"><col class="c-scans"><col class="c-last"><col class="c-add"><col class="c-rem"><col class="c-fail"><col class="c-strip"><col class="c-state"></colgroup>';
  const HEAD = '<thead><tr><th>Library</th><th>Scans</th><th>Last scan</th><th class="n" style="text-align:right">Added</th><th class="n" style="text-align:right">Removed</th><th class="n" style="text-align:right">Failed</th><th><span class="axis"><span>00:00</span><span>06:00</span><span>12:00</span></span></th><th>State</th></tr></thead>';

  function tableBlock() {
    const el = $('table-block');
    if (state === 'loading') {
      const cls = ['name', 'scans', 'last', 'add', 'rem', 'fail', 'strip-c', 'state'];
      el.innerHTML = `<table>${COLS}${HEAD}<tbody>${rows.map(() => `<tr>${cls.map(c => `<td class="${c}"><span class="sk" style="width:${c === 'strip-c' ? '90%' : '65%'}"></span></td>`).join('')}</tr>`).join('')}</tbody></table>`;
      $('count').textContent = ''; return;
    }
    if (state === 'empty') { el.innerHTML = `<table>${COLS}${HEAD}</table><div class="empty" role="status">moss reports no libraries.<button class="btn" type="button" data-retry>Refresh</button></div>`; $('count').textContent = '0 libraries'; return; }
    if (state === 'error') { el.innerHTML = `<table>${COLS}${HEAD}</table><div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load libraries (<span class="mono">GET /api/v1/libraries</span> returned 503). Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`; $('count').textContent = ''; return; }
    const fn = tabs.find(t => t[0] === tab)[2];
    const shown = rows.filter(fn).filter(r => !q || (r.l.name + ' ' + r.l.root_path).toLowerCase().includes(q));
    $('count').textContent = shown.length + (shown.length === 1 ? ' library' : ' libraries');
    const body = shown.map(({ l, st }) => {
      const sc = l.scan, nf = sc ? sc.failed.length : null;
      const meta = [KIND(l.kind), 'every ' + l.scan_interval_hours + ' h', l.last_scan_at ? when(l.last_scan_at) : 'not scanned'].join(' · ') + (sc ? `<br>${sc.added} added · ${sc.removed} removed · ${nf} failed` : '');
      return `<tr ${l.id === selected ? 'data-selected' : ''}>
        <td class="name"><button type="button" class="nm" data-pick="${l.id}" aria-pressed="${l.id === selected}">${esc(l.name)}</button><span class="p mono" title="${esc(l.root_path)}">${esc(l.root_path)}</span></td>
        <td class="scans dim">${KIND(l.kind)}<span class="sub2">every ${l.scan_interval_hours} h</span></td>
        <td class="last dim" title="${l.last_scan_at ? esc(l.last_scan_at.replace('T', ' ')) : ''}">${l.last_scan_at ? when(l.last_scan_at) : DASH}</td>
        <td class="n add dim" style="text-align:right">${sc ? sgn(sc.added) : DASH}</td>
        <td class="n rem dim" style="text-align:right">${sc ? sgn(sc.removed, '-') : DASH}</td>
        <td class="n fail key" style="text-align:right">${sc ? nf : DASH}</td>
        <td class="strip-c">${strip(l)}</td>
        <td class="state">${st.html}</td>
        <td class="meta2">${meta}<span class="mono">${esc(l.root_path)}</span></td>
      </tr>`;
    }).join('');
    el.innerHTML = `<table>${COLS}${HEAD}<tbody>${body}</tbody></table>` + (shown.length ? '' : `<div class="empty" role="status">No library matches${q ? ` “${esc(q)}”` : ' this view'}.</div>`);
  }

  const bigHead = (id, title, meta) => `<header><h2 id="${id}">${title}</h2><span class="meta">${meta || ''}</span></header>`;
  function failedPanel() {
    const el = $('failed');
    if (state === 'loading') { el.innerHTML = bigHead('failed-h', 'Failed files') + '<div class="nest frow"><span class="sk" style="width:80%"></span><span class="sk" style="width:35%"></span></div>'.repeat(3).replace(/<\/div><div class="nest/g, '</div><div class="nest'); return; }
    if (state === 'empty' || state === 'error') { el.innerHTML = bigHead('failed-h', 'Failed files') + '<div class="empty" role="status">Pick a library to see its failed files.</div>'; return; }
    const l = lib(selected), f = l.scan ? l.scan.failed : [];
    el.innerHTML = bigHead('failed-h', `Failed files in the last ${esc(l.name)} scan`, l.last_scan_at ? `${f.length} ${f.length === 1 ? 'file' : 'files'} · finished ${when(l.last_scan_at)}` : '') +
      (f.length ? f.map(x => `<div class="nest frow"><span class="p mono" title="${esc(x.path)}">${esc(x.path)}</span><span class="m">${esc(x.message)}</span></div>`).join('') + `<p class="note">The scan skipped these files. They are missing from ${esc(l.name)} until a later scan reads them.</p>`
        : `<div class="empty" role="status">${l.last_scan_at ? `The last ${esc(l.name)} scan had no failed files.` : `${esc(l.name)} has not been scanned yet.`}</div>`);
  }

  function jobsPanel() {
    const el = $('jobs');
    if (state === 'loading') { el.innerHTML = bigHead('jobs-h', 'Jobs') + '<div class="nest jrow"><span class="sk" style="width:60%"></span><span class="sk" style="width:50px"></span></div>'.repeat(3); return; }
    if (state === 'jobs-error') { el.innerHTML = bigHead('jobs-h', 'Jobs') + `<div class="err" role="alert"><svg viewBox="0 0 14 14" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.5M7 9.6v.2"/></svg><span>Couldn't load jobs. Last updated ${hms(new Date(D.lastGood))}.</span><button class="btn text" type="button" data-retry>Retry</button></div>`; return; }
    if (state === 'empty') { el.innerHTML = bigHead('jobs-h', 'Jobs') + '<div class="empty" role="status">No jobs since moss started.</div><p class="note">moss keeps jobs in memory, so this list is empty after a restart.</p>'; return; }
    if (state === 'error') { el.innerHTML = bigHead('jobs-h', 'Jobs') + '<div class="empty" role="status">Jobs are not loaded.</div>'; return; }
    const order = [...D.jobs.filter(j => j.status === 'running').sort((a, b) => a.started_at < b.started_at ? -1 : 1), ...D.jobs.filter(j => j.status !== 'running').sort((a, b) => a.finished_at < b.finished_at ? 1 : -1)];
    const CAP = 2, list = order.slice(0, CAP), nm = j => (j.kind === 'scan' ? 'Scan' : 'Metadata') + ' · ' + lib(j.library).name;
    const item = j => {
      if (j.status === 'running') {
        const p = j.progress, sub = `<div class="s">${p.phase} · started ${hm(new Date(j.started_at))}</div>`;
        if (p.total) { const pc = (p.done / p.total * 100).toFixed(1); return `<div class="nest jrow"><div><div class="t">${nm(j)}</div>${sub}</div><span class="muted">Running</span><div class="bar-l"><span>${p.done.toLocaleString('en-GB')} of ${p.total.toLocaleString('en-GB')} matched</span><span>${pc}%</span></div><div class="bar" role="progressbar" aria-label="${nm(j)}" aria-valuenow="${pc}" aria-valuemin="0" aria-valuemax="100"><i style="width:${pc}%"></i></div></div>`; }
        return `<div class="nest jrow"><div><div class="t">${nm(j)}</div>${sub}</div><span class="muted">Running</span><div class="bar-l"><span>${p.seen.toLocaleString('en-GB')} files seen so far</span></div></div>`;
      }
      const r = j.result;
      return `<div class="nest jrow"><div><div class="t">${nm(j)}</div><div class="s">${when(j.finished_at)} · took ${dur(j.started_at, j.finished_at)}</div></div><div><div class="r">${r.added} added · ${r.removed} removed</div><div class="r2">${r.failed} failed</div></div></div>`;
    };
    el.innerHTML = bigHead('jobs-h', 'Jobs', `${order.filter(j => j.status === 'running').length} running`) + list.map(item).join('') +
      `<p class="note">${order.length > CAP ? `Showing ${CAP} of ${order.length}. ` : ''}moss keeps jobs in memory, so this list is empty after a restart.</p>`;
  }

  function render() { header(); tabsBar(); tableBlock(); failedPanel(); jobsPanel(); }
  document.addEventListener('click', e => {
    const t = e.target.closest('[data-tab],[data-pick],[data-retry]');
    if (!t) return;
    if (t.dataset.tab) { tab = t.dataset.tab; render(); }
    else if (t.dataset.pick) { selected = t.dataset.pick; render(); if (t.classList.contains('card-link')) $('failed').scrollIntoView({ block: 'nearest', behavior: 'smooth' }); }
    else location.search = '';
  });
  $('refresh').addEventListener('click', () => { $('stamp').textContent = 'Updated ' + hms(NOW); });
  $('search').addEventListener('input', e => { q = e.target.value.trim().toLowerCase(); tableBlock(); });
  render();
})();
