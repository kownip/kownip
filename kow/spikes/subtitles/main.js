import JASSUB from 'jassub';
import workerUrl from 'jassub/dist/worker/worker.js?worker&url';
import wasmUrl from 'jassub/dist/wasm/jassub-worker.wasm?url';
import modernWasmUrl from 'jassub/dist/wasm/jassub-worker-modern.wasm?url';
import defaultFontUrl from 'jassub/dist/default.woff2?url';
import { PgsRenderer } from 'libpgs';
import pgsWorkerUrl from 'libpgs/dist/libpgs.worker.js?url';

const v = document.getElementById('v');
const logEl = document.getElementById('log');
const log = (m) => { logEl.textContent += m + '\n'; console.log(m); };
let current = null;

async function clear() {
  if (current) { try { await current.destroy?.(); current.dispose?.(); } catch (e) { log('cleanup: ' + e); } }
  current = null;
}

async function set(kind) {
  await clear();
  const base = kind === 'anime' ? 'media/anime/' : 'media/';
  v.src = base + 'clip.mp4';
  const t0 = performance.now();
  if (kind === 'pgs') {
    current = new PgsRenderer({ video: v, subUrl: 'media/clip.sup', workerUrl: pgsWorkerUrl });
    log('pgs renderer created');
  } else {
    const subContent = await (await fetch(base + 'clip.ass')).text();
    const fonts = [];
    if (kind === 'anime') for (const f of ['f1.ttf', 'f2.ttf']) fonts.push(new Uint8Array(await (await fetch(base + f)).arrayBuffer()));
    current = new JASSUB({ video: v, subContent, fonts, workerUrl, wasmUrl, modernWasmUrl,
      availableFonts: { 'liberation sans': defaultFontUrl } });
    await current.ready;
    log(kind + ' jassub ready in ' + Math.round(performance.now() - t0) + 'ms');
  }
}
document.querySelectorAll('[data-set]').forEach((b) => b.addEventListener('click', () => set(b.dataset.set)));
document.getElementById('seek').addEventListener('click', () => { v.currentTime += 37; });
window.spike = { v, set, get r() { return current; } };
