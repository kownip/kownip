/* Five layout studies using the same invented library and title fixtures as design/home. */
(() => {
  const D = window.KOW_HOME
  const libraries = D.libraries.map(l => ({ ...l }))
  const names = ['Artwork grid', 'Wide rows', 'Compact list', 'Library spaces', 'Pinned first']
  const params = new URLSearchParams(location.search)
  let layout = Math.max(0, Math.min(4, Number(params.get('layout') || 1) - 1))
  const view = document.getElementById('view'), menu = document.getElementById('menu'), browse = document.getElementById('browse')
  const paths = {
    home: '<path d="M3.5 9 10 3.5 16.5 9v7h-4v-4.5h-5V16h-4z"/>',
    browse: '<rect x="3" y="3" width="6" height="6" rx="1"/><rect x="11" y="3" width="6" height="6" rx="1"/><rect x="3" y="11" width="6" height="6" rx="1"/><rect x="11" y="11" width="6" height="6" rx="1"/>',
    search: '<circle cx="9" cy="9" r="5.5"/><path d="m13 13 4 4"/>',
    shortcuts: '<rect x="3" y="3" width="6" height="6" rx="1"/><rect x="11" y="3" width="6" height="6" rx="1"/><rect x="3" y="11" width="6" height="6" rx="1"/><rect x="11" y="11" width="6" height="6" rx="1"/>',
    users: '<circle cx="7" cy="7" r="2.5"/><path d="M2.5 16c.3-2.7 2.1-4 4.5-4s4.3 1.3 4.5 4M13 5c3 0 3 5 0 5m1 2c2 .4 3 1.8 3.5 4"/>',
    user: '<circle cx="10" cy="7" r="3"/><path d="M4 16.5c.5-3 3-4.5 6-4.5s5.5 1.5 6 4.5"/>',
    pin: '<path d="M7.5 3.5h5l-.8 4.2L14.5 11h-9l2.8-3.3zM10 11v5.5"/>',
    library: '<rect x="3" y="4" width="4" height="12" rx="1"/><rect x="8.5" y="4" width="3.5" height="12" rx="1"/><path d="m14 5.4 2.4-.7 2 9.8-2.4.7z"/>',
    right: '<path d="m8 5 5 5-5 5"/>'
  }
  const ic = n => `<svg class="ic" viewBox="0 0 20 20" aria-hidden="true">${paths[n]}</svg>`
  document.querySelectorAll('[data-icon]').forEach(el => { el.innerHTML = ic(el.dataset.icon) })
  const items = l => D.inLibrary.filter(t => t.lib === l.id)
  const count = l => `${items(l).length} ${items(l).length === 1 ? 'title' : 'titles'}`
  const pin = l => `<button class="btn lp-pin ${l.pinned ? 'is-pinned' : ''}" data-pin="${l.id}" aria-pressed="${l.pinned}" aria-label="Pin ${l.name} to Browse">${ic('pin')}<span class="lbl">${l.pinned ? 'Pinned' : 'Pin to Browse'}</span></button>`
  const artwork = l => { const list = items(l).slice(0, 3); return list.length ? `<div class="lp-art" style="--covers:${list.length}" aria-hidden="true">${list.map(t => `<span class="cover" style="${D.art(t)}"><b>${t.title}</b></span>`).join('')}</div>` : '<div class="lp-art empty">No artwork</div>' }
  const card = l => `<article class="lp-library">${artwork(l)}<div class="lp-info"><div class="lp-name"><a href="#/library/${l.id}">${l.name}</a><p>${count(l)}</p></div>${pin(l)}</div></article>`
  const fan = l => `<article class="lp-library"><a class="tile" data-material="tile" href="#/library/${l.id}" aria-label="Open ${l.name}"><span class="fan">${items(l).slice(0, 3).map((t, i) => `<span class="f f${i}" style="${D.art(t)}"></span>`).join('')}</span><span class="plate"><b>${l.name}</b><span>${count(l)}</span></span></a>${pin(l)}</article>`
  function render() {
    document.getElementById('choices').innerHTML = names.map((n,i) => `<a href="?layout=${i+1}" data-layout="${i}" class="${layout===i?'on':''}"><span class="short">${String.fromCharCode(65+i)}</span><span class="long">${String.fromCharCode(65+i)} · ${n}</span></a>`).join('')
    if (layout === 0) view.innerHTML = `<div class="lp-grid">${libraries.map(card).join('')}</div>`
    if (layout === 1) view.innerHTML = `<div class="lp-list">${libraries.map(card).join('')}</div>`
    if (layout === 2) view.innerHTML = `<div class="lp-split"><div class="lp-aside"><h2>Your libraries</h2><p>All libraries available to you, together in one list.</p></div><div class="lp-list lp-compact">${libraries.map(card).join('')}</div></div>`
    if (layout === 3) view.innerHTML = `<div class="lp-fan"><div class="tiles">${libraries.map(fan).join('')}</div></div>`
    if (layout === 4) view.innerHTML = [['Pinned to Browse', libraries.filter(l => l.pinned)], ['Other libraries', libraries.filter(l => !l.pinned)]].map(([title,list]) => `<section class="lp-group"><h2>${title}</h2>${list.length ? `<div class="lp-grid">${list.map(card).join('')}</div>` : '<p class="lp-blank">No libraries here.</p>'}</section>`).join('')
    const pinned = libraries.filter(l => l.pinned)
    menu.innerHTML = `<div class="hm-pane" data-material="menu"><h2 class="hm-pane-title">Browse libraries</h2><ul class="hm-list" role="menu" aria-label="Browse libraries">${pinned.map(l => `<li role="none"><a class="hm-item" role="menuitem" href="#/library/${l.id}">${ic('library')}<span>${l.name}</span></a></li>`).join('')}${pinned.length ? '' : '<li role="none" class="hm-lab">No pinned libraries</li>'}<li role="separator"><hr class="lp-divider"></li><li role="none"><a class="hm-item" role="menuitem" href="#/library/">${ic('right')}<span>View all libraries</span></a></li></ul></div>`
  }
  document.addEventListener('click', e => {
    const choice = e.target.closest('[data-layout]')
    if (choice) { e.preventDefault(); layout = Number(choice.dataset.layout); history.replaceState(null, '', `?layout=${layout+1}`); render(); return }
    const button = e.target.closest('[data-pin]')
    if (button) { const l = libraries.find(x => x.id === button.dataset.pin); l.pinned = !l.pinned; render(); document.querySelector(`[data-pin="${l.id}"]`)?.focus(); return }
    if (e.target.closest('#browse')) { menu.hidden = !menu.hidden; browse.setAttribute('aria-expanded', String(!menu.hidden)); if (!menu.hidden) menu.querySelector('[role=menuitem]')?.focus(); return }
    if (!e.target.closest('#menu')) { menu.hidden = true; browse.setAttribute('aria-expanded', 'false') }
  })
  document.addEventListener('keydown', e => { if (!menu.hidden && (e.key === 'ArrowDown' || e.key === 'ArrowUp')) { const entries = [...menu.querySelectorAll('[role=menuitem]')]; const index = entries.indexOf(document.activeElement); if (index !== -1) { e.preventDefault(); entries[(index + (e.key === 'ArrowDown' ? 1 : -1) + entries.length) % entries.length].focus() } } if (e.key === 'Escape' && !menu.hidden) { menu.hidden = true; browse.setAttribute('aria-expanded', 'false'); browse.focus() } })
  render()
})()
