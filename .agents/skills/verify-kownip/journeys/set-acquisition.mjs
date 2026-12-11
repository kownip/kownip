// Feature map: features/acquisition-hidden.md. Not a check: sets acquisition for the Bombadil control, then restarts
// moss so that it applies. ACQUISITION=on, off, or default (no choice stored; a fresh install is then off).
// Run: ACQUISITION=on node <skill>/bin/verify-kownip.mjs drive set-acquisition
const SETTING = 'KOWNIP_ACQUISITION_ENABLED'

export default async function setAcquisition({ step, api, restartMoss, expect, state }) {
  const want = process.env.ACQUISITION
  const value = { on: 'true', off: 'false', default: null }[want]
  if (value === undefined) throw new Error('set ACQUISITION to on, off or default')
  step(`set ${SETTING} to ${value ?? 'its default'} and restart moss`)
  await (await api()).patch('/api/v1/admin/config', { [SETTING]: value })
  await restartMoss()
  const on = (await (await fetch(`${state.mossUrl}/api/v1/server`)).json()).acquisition
  expect(on, 'acquisition after the restart').toBe(want === 'on')
  step(`acquisition is ${on ? 'on' : 'off'}`)
}
