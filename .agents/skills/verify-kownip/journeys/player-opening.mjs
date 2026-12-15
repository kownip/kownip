// Feature map: features/player-opening.md. The player's opening: the loading ring closes, the Play button rises, and when
// the picture plays the same button turns into Pause. The controls must not leave and come back in between.
// Run after `launch --fresh`: node <skill>/bin/verify-kownip.mjs drive player-opening
const FILM = 'Test Movie'

// Sampled in the page on every animation frame from before the page loads, so a one-frame flicker shows.
const SAMPLER = () => {
  const samples = []
  window.__samples = samples
  const t0 = performance.now()
  const tick = () => {
    const pl = document.querySelector('.pl[data-mode="full"]')
    if (pl) {
      const big = pl.querySelector('.pl-mid > .pl-big')
      const skips = [...pl.querySelectorAll('.pl-mid > :not(.pl-big)')]
      const foot = pl.querySelector('.pl-foot')
      const op = (el) => (el ? Number(getComputedStyle(el).opacity) : null)
      samples.push({
        t: Math.round(performance.now() - t0),
        up: pl.hasAttribute('data-up'),
        opening: pl.getAttribute('data-opening'),
        boot: pl.hasAttribute('data-boot'),
        big: op(big),
        bigW: big ? Math.round(big.getBoundingClientRect().width * 10) / 10 : null,
        label: big?.getAttribute('aria-label') ?? null,
        skip: skips.length ? Math.max(...skips.map(op)) : null,
        foot: op(foot),
      })
    }
    requestAnimationFrame(tick)
  }
  requestAnimationFrame(tick)
}

export default async function playerOpening({ page, open, app, expect, step, evidence, saveJson, api }) {
  const viewer = await api('viewer')
  const films = (await viewer.get('/api/v1/libraries')).items.find((l) => l.name === 'Films')
  const film = films && (await viewer.get(`/api/v1/libraries/${films.id}/titles`)).items.find((t) => t.title === FILM)
  if (!film) throw new Error(`precondition: no movie ${FILM}; use launch --fresh`)

  for (const mouse of ['moving', 'still']) {
    step(`po-${mouse}: open the film with the mouse ${mouse} and sample every frame from the loading ring to the idle hide`)
    const p = mouse === 'moving' ? page : await open('viewer')
    await p.addInitScript(SAMPLER)
    await p.goto(app(`/watch/${film.id}?title=${encodeURIComponent(FILM)}`))
    const player = p.getByLabel('Player', { exact: true }).and(p.locator('[data-mode]'))
    let wiggle = mouse === 'moving'
    const wiggling = (async () => {
      for (let i = 0; wiggle; i++) { await p.mouse.move(300 + (i % 2) * 40, 200 + (i % 3) * 20); await p.waitForTimeout(100) }
    })()
    await expect(player).not.toHaveAttribute('data-boot', /.*/, { timeout: 60_000 })
    await expect(player).not.toHaveAttribute('data-opening', /.*/, { timeout: 30_000 })
    await p.waitForTimeout(1500)
    wiggle = false
    await wiggling
    await evidence(p, `po-${mouse}-playing`)
    // Without more mouse moves the controls idle out; wait for it, then a little longer to see that nothing comes back.
    await expect(player).not.toHaveAttribute('data-up', /.*/, { timeout: 30_000 })
    await p.waitForTimeout(1500)
    const samples = await p.evaluate(() => window.__samples)
    saveJson(`po-${mouse}-samples`, samples)

    const risen = samples.findIndex((s) => !s.boot && s.big >= 0.95)
    expect(risen, 'the Play button rose').toBeGreaterThan(-1)
    const hidden = samples.findIndex((s, i) => i > risen && !s.up)
    expect(hidden, 'the controls idled out').toBeGreaterThan(risen)
    const shown = samples.slice(risen, hidden)

    // The opening has one step and never the old bounce-out.
    const phases = [...new Set(samples.map((s) => s.opening))]
    expect(phases.filter((x) => x !== null && x !== 'true'), 'no bounce-out phase').toEqual([])
    // Between the button's rise and the idle hide the button never dims: no spin-away, no flash.
    const dim = shown.filter((s) => s.big < 0.95)
    expect(dim, `the button never leaves between rising and the idle hide (${dim.length} dim frames)`).toEqual([])
    const widths = shown.map((s) => s.bigW)
    expect(Math.min(...widths) / Math.max(...widths), 'the button keeps its size (no shrink and re-grow)').toBeGreaterThan(0.85)
    // The icon changes once: Play, then Pause.
    const labels = shown.map((s) => s.label).filter((l, i, a) => i === 0 || l !== a[i - 1])
    expect(labels, 'Play turns into Pause once').toEqual(['Play', 'Pause'])
    // The skip buttons and the seek bar fade in once the opening ends and then stay until the idle hide.
    const after = shown.filter((s) => s.opening === null)
    const skipIn = after.findIndex((s) => s.skip >= 0.95)
    expect(skipIn, 'the skip buttons came in').toBeGreaterThan(-1)
    const skipDips = after.slice(skipIn).filter((s) => s.skip < 0.95 || s.foot < 0.95)
    expect(skipDips, 'skip buttons and seek bar do not drop out once they are in').toEqual([])
    // After the idle hide nothing comes back without a mouse move.
    const tail = samples.slice(hidden)
    let low = 1
    for (const s of tail) { expect(s.big, 'the button stays gone after the idle hide').toBeLessThanOrEqual(low + 0.02); low = Math.min(low, s.big) }
    step(`po-${mouse}: ok, ${samples.length} frames, button up for ${shown.length} frames, ${labels.join(' -> ')}`)
    if (p !== page) await p.context().close()
  }
}
