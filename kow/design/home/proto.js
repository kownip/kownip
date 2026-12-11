/* Prototype controls only: keep the query when switching skin or layout; toggle the data-gap outlines. */
(() => {
  const q = new URLSearchParams(location.search)
  const layout = q.get('layout') || 'a'
  const keep = (over) => { const p = new URLSearchParams(location.search); for (const [k, v] of Object.entries(over)) v == null ? p.delete(k) : p.set(k, v); return p.toString() }
  document.querySelectorAll('.proto [data-layout]').forEach(a => { a.href = '?' + keep({ layout: a.dataset.layout }) })

  const gaps = document.getElementById('gaps')
  if (q.get('gaps') === '1') gaps.classList.add('on')
  gaps.addEventListener('click', e => { e.preventDefault(); location.search = keep({ gaps: q.get('gaps') === '1' ? null : '1' }) })
})()
