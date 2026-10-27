/* Sample data shaped like the moss admin API (API.md): Library, Library scan result, Job.
   Everything here is invented for the prototype. Item counts, version and uptime are left out on
   purpose: API.md marks them missing. Times are local; NOW stands in for the response time. */
window.KOW_DATA = (() => {
  const NOW = '2026-10-26T09:41:12';
  const libraries = [
    { id: 'lib_anime', name: 'Anime', kind: 'series', root_path: '/srv/media/anime', scan_interval_hours: 12,
      last_scan_at: '2026-10-26T06:02:30',
      scan: { added: 6, removed: 0, failed: [
        { path: '/srv/media/anime/Mushishi/S02/Mushishi - S02E04.mkv', message: 'Probe failed: EBML header parsing failed' },
        { path: '/srv/media/anime/Cowboy Bebop (1998)/S01/Cowboy Bebop - S01E11.mp4', message: 'Probe failed: moov atom not found' },
        { path: '/srv/media/anime/Trigun/S01/Trigun - S01E07.mkv', message: 'Permission denied' } ] } },
    { id: 'lib_docs', name: 'Documentaries', kind: 'movies', root_path: '/srv/media/documentaries', scan_interval_hours: 24,
      last_scan_at: '2026-10-26T04:00:58', scan: { added: 0, removed: 0, failed: [] } },
    { id: 'lib_home', name: 'Home videos', kind: 'movies', root_path: '/srv/media/home', scan_interval_hours: 24 },
    { id: 'lib_movies', name: 'Movies', kind: 'movies', root_path: '/srv/media/movies', scan_interval_hours: 6,
      last_scan_at: '2026-10-26T03:12:44', scan: { added: 2, removed: 0, failed: [] } },
    { id: 'lib_tv', name: 'TV shows', kind: 'series', root_path: '/srv/media/tv', scan_interval_hours: 6,
      last_scan_at: '2026-10-26T09:04:51', scan: { added: 14, removed: 1, failed: [] } },
  ];
  const jobs = [
    { kind: 'scan', library: 'lib_movies', status: 'running', started_at: '2026-10-26T09:00:02', progress: { phase: 'Walking files', seen: 1204 } },
    { kind: 'metadata', library: 'lib_tv', status: 'running', started_at: '2026-10-26T09:04:52', progress: { phase: 'Matching metadata', done: 312, total: 480 } },
    { kind: 'scan', library: 'lib_tv', status: 'done', started_at: '2026-10-26T09:00:00', finished_at: '2026-10-26T09:04:51', result: { added: 14, removed: 1, failed: 0 } },
    { kind: 'scan', library: 'lib_anime', status: 'done', started_at: '2026-10-26T06:00:00', finished_at: '2026-10-26T06:02:30', result: { added: 6, removed: 0, failed: 3 } },
    { kind: 'scan', library: 'lib_docs', status: 'done', started_at: '2026-10-26T04:00:00', finished_at: '2026-10-26T04:00:58', result: { added: 0, removed: 0, failed: 0 } },
    { kind: 'scan', library: 'lib_movies', status: 'done', started_at: '2026-10-26T03:00:01', finished_at: '2026-10-26T03:12:44', result: { added: 2, removed: 0, failed: 0 } },
  ];
  // the figures that must agree
  libraries.forEach(l => { if (l.scan) {
    const j = jobs.find(j => j.kind === 'scan' && j.library === l.id && j.status === 'done' && j.finished_at === l.last_scan_at);
    console.assert(j, l.name + ': last_scan_at has a finished scan job');
    console.assert(j.result.failed === l.scan.failed.length, l.name + ': failed count equals the failed list');
    console.assert(j.result.added === l.scan.added && j.result.removed === l.scan.removed, l.name + ': job result equals scan result');
  } });
  const tv = jobs.find(j => j.kind === 'metadata');
  console.assert(Math.round(tv.progress.done / tv.progress.total * 1000) / 10 === 65, 'metadata progress is 65.0%');
  return { NOW, libraries, jobs, mossAddress: 'localhost:8080', lastGood: '2026-10-26T09:36:40' };
})();
