// Shared implementation of `globalThis.smPlatform`, the interface the Rust/wasm code
// uses to talk to the browser (see src/platform.rs). Each browser folder provides a
// `platform.js` that calls `installPlatform` with its API object and any overrides.

/** First byte of what's kept on the sync hub: format 1 = AES-GCM iv (12 bytes) + encrypted gzip. */
const SYNC_FORMAT = 1;
const SYNC_TIMEOUT_MS = 20000;
let syncKeyCache = null;

/** From the sync code: the encryption key, and the name and password of its place on the hub. */
async function syncKeys(code) {
  if (syncKeyCache?.code === code) return syncKeyCache;
  const text = (s) => new TextEncoder().encode(s);
  const secret = await crypto.subtle.importKey('raw', text(code), 'HKDF', false, ['deriveKey', 'deriveBits']);
  const derive = (info) => ({ name: 'HKDF', hash: 'SHA-256', salt: text('session-manager-sync-v1'), info: text(info) });
  const hex = async (info) =>
    [...new Uint8Array(await crypto.subtle.deriveBits(derive(info), secret, 256))].map((b) => b.toString(16).padStart(2, '0')).join('');
  const key = await crypto.subtle.deriveKey(derive('key'), secret, { name: 'AES-GCM', length: 256 }, false, ['encrypt', 'decrypt']);
  syncKeyCache = { code, key, vault: await hex('vault'), token: await hex('token') };
  return syncKeyCache;
}

async function throughStream(bytes, stream) {
  return new Uint8Array(await new Response(new Blob([bytes]).stream().pipeThrough(stream)).arrayBuffer());
}

/** Normalizes a tabs.Tab into the shape Rust expects (model::BrowserTab). */
export function tabOut(t) {
  return {
    id: t.id,
    windowId: t.windowId,
    index: t.index,
    url: t.url || t.pendingUrl || '',
    title: t.title || '',
    pinned: !!t.pinned,
    active: !!t.active,
    discarded: !!t.discarded,
    audible: !!t.audible,
    lastAccessed: t.lastAccessed || 0,
    groupTitle: null,
    groupId: t.groupId != null && t.groupId >= 0 ? t.groupId : null,
    hidden: !!t.hidden,
    openerTabId: t.openerTabId ?? null,
  };
}

/**
 * Turns `debugger` statements in script source bytes (UTF-8 or any ASCII compatible
 * encoding) into empty statements (`;` and spaces), keeping the length. The word is left
 * alone as a property or method name (`a.debugger`, `{ debugger: 1 }`, `debugger() {}`),
 * in a longer name, and right next to a quote (`"debugger"`); same rules as the
 * anti-debugger page guard. Returns the same array when there is nothing to change.
 */
export function stripDebuggerBytes(bytes) {
  return stripScan(bytes, undefined, undefined, true)[0];
}

const DEBUGGER_WORD = [100, 101, 98, 117, 103, 103, 101, 114]; // "debugger"
const identByte = (b) => (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122) || b === 95 || b === 36 || b === 35 || b >= 128;
const quoteByte = (b) => b === 34 || b === 39 || b === 96;
const spaceByte = (b) => b === 32 || b === 9 || b === 10 || b === 13;
const edgeByte = (b) => b !== undefined && (identByte(b) || quoteByte(b));

/**
 * [`stripDebuggerBytes`] on `bytes`, which follow `before` (the byte right before them) and
 * `solid` (the last byte before them that isn't a space). Unless `last` (nothing follows),
 * what's at the end may still change with the bytes that follow: returns [out, done],
 * where only `out` up to `done` is final (and `bytes` from `done` on must be scanned again
 * with what follows).
 */
function stripScan(bytes, before, solid, last) {
  let out = null;
  let done = last ? bytes.length : Math.max(0, bytes.length - 8);
  for (let i = bytes.indexOf(100); i !== -1 && i + 8 <= bytes.length; i = bytes.indexOf(100, i + 1)) {
    // Its next byte isn't known yet.
    if (!last && i + 8 >= bytes.length) {
      done = Math.min(done, i);
      break;
    }
    let k = 0;
    while (k < 8 && bytes[i + k] === DEBUGGER_WORD[k]) k++;
    if (k < 8 || edgeByte(i > 0 ? bytes[i - 1] : before) || edgeByte(bytes[i + 8])) continue;
    let p = i - 1;
    while (p >= 0 && spaceByte(bytes[p])) p--;
    let n = i + 8;
    let newline = false;
    for (; n < bytes.length && spaceByte(bytes[n]); n++) newline ||= bytes[n] === 10 || bytes[n] === 13;
    // Only spaces after it so far, or it reaches into what isn't final: decided later.
    if (!last && (n === bytes.length || i + 8 > done)) {
      done = Math.min(done, i);
      break;
    }
    if ((p >= 0 ? bytes[p] : solid) === 46 || bytes[n] === 58 || (bytes[n] === 40 && !newline)) continue; // "." ":" "("
    out ??= bytes.slice();
    out[i] = 59; // ";"
    out.fill(32, i + 1, i + 8);
    i += 7;
  }
  return [out ?? bytes, done];
}

/**
 * [`stripDebuggerBytes`] for bytes that come in chunks: `push` each one and write what it
 * returns, then write what `end` returns. The output is the same as for all the bytes at
 * once; only the few bytes whose fate depends on the next chunk are held back.
 */
export function debuggerStripper() {
  let held = new Uint8Array(0);
  let before;
  let solid;
  const run = (bytes, last) => {
    const [out, done] = stripScan(bytes, before, solid, last);
    if (done > 0) {
      before = bytes[done - 1];
      for (let p = done - 1; p >= 0; p--) {
        if (!spaceByte(bytes[p])) {
          solid = bytes[p];
          break;
        }
      }
    }
    held = bytes.slice(done);
    return out.subarray(0, done);
  };
  return {
    push(chunk) {
      if (!held.length) return run(chunk, false);
      const bytes = new Uint8Array(held.length + chunk.length);
      bytes.set(held);
      bytes.set(chunk, held.length);
      return run(bytes, false);
    },
    end: () => run(held, true),
  };
}

/**
 * Stopped streams: what counts as media data, held back while a tab's streams are stopped.
 * URLs of stream manifests and segments and of media files (an RE2 / JS regular
 * expression), and the content types of media responses (for URLs that don't say).
 */
export const STREAM_URL = String.raw`\.(m3u8|mpd|ts|m4s|m4v|m4a|mp4|aac|webm|mkv|mp3|ogg|oga|ogv|flac|cmfv|cmfa)([?#]|$)|/videoplayback|/(seg|segment|chunk|frag|fragment)[-_]?[0-9]`;
// Segments are often served as plain binary (octet-stream) with no file extension.
export const STREAM_TYPES = [
  'video/*', 'audio/*', 'application/vnd.apple.mpegurl', 'application/x-mpegurl', 'application/dash+xml', 'video/mp2t',
  'application/vnd.yt-ump', 'application/octet-stream', 'binary/octet-stream',
];
export const STREAM_TYPE = /^(video|audio)\/|mpegurl|dash\+xml|mp2t|vnd\.yt-ump|octet-stream/i;
/** Request types that carry media data (players fetch streams with fetch / XHR). */
export const STREAM_REQUEST_TYPES = ['media', 'xmlhttprequest', 'other'];

/** declarativeNetRequest session rules blocking the media data of `tabIds` (Chromium). */
export function streamBlockRules(tabIds) {
  if (!tabIds.length) return [];
  const base = { priority: 1, action: { type: 'block' } };
  return [
    { id: 1, ...base, condition: { tabIds, resourceTypes: STREAM_REQUEST_TYPES, regexFilter: STREAM_URL, isUrlFilterCaseSensitive: false } },
    { id: 2, ...base, condition: { tabIds, resourceTypes: STREAM_REQUEST_TYPES, responseHeaders: [{ header: 'content-type', values: STREAM_TYPES }] } },
  ];
}

/**
 * Runs in the page's own world, in every frame (scripting.executeScript), right before its
 * site data is cleared and it is reloaded: stops the page from saving what it holds in
 * memory (a counter, say) again in the meantime, e.g. from its unload handlers. Each step
 * is on its own: a page that broke one of these APIs doesn't stop the others.
 */
function lockFrameData(types) {
  const refuse = () => {
    throw new DOMException('Site data is being cleared', 'SecurityError');
  };
  const refuseAsync = () => Promise.reject(new DOMException('Site data is being cleared', 'SecurityError'));
  const steps = [
    () => types.localStorage && (Storage.prototype.setItem = function () {}),
    () => types.localStorage && (window.name = ''),
    () => types.cookies && Object.defineProperty(Document.prototype, 'cookie', { configurable: true, get: () => '', set() {} }),
    () => types.indexedDb && (IDBFactory.prototype.open = refuse),
    () => types.cache && globalThis.CacheStorage && (CacheStorage.prototype.open = refuseAsync),
    () => types.serviceWorkers && globalThis.ServiceWorkerContainer && (ServiceWorkerContainer.prototype.register = refuseAsync),
  ];
  for (const step of steps) {
    try {
      step();
    } catch {}
  }
  return true;
}

/**
 * Runs in every frame of a page (scripting.executeScript, isolated world, so the page's own
 * overrides don't get in the way): clears the frame's storage from inside. This reaches what
 * browsingData can't: sessionStorage, and the storage of frames from other sites, which
 * browsers keep apart per site of the tab. Never throws, and gives up on a step after 3 s.
 */
async function clearFrameData(types) {
  const settle = (job) =>
    Promise.race([Promise.resolve().then(job).catch(() => {}), new Promise((resolve) => setTimeout(resolve, 3000))]);
  const jobs = [];
  if (types.localStorage) {
    jobs.push(settle(() => localStorage.clear()), settle(() => sessionStorage.clear()), settle(() => (window.name = '')));
  }
  if (types.indexedDb) {
    jobs.push(
      settle(async () => {
        const dbs = await indexedDB.databases();
        await Promise.all(
          dbs
            .filter((d) => d && d.name)
            .map(
              (d) =>
                new Promise((resolve) => {
                  // Blocked: the page still has it open; it goes once the page reloads.
                  const req = indexedDB.deleteDatabase(d.name);
                  req.onsuccess = req.onerror = req.onblocked = () => resolve();
                }),
            ),
        );
      }),
    );
  }
  if (types.cache) {
    jobs.push(
      settle(async () => {
        for (const key of await caches.keys()) await caches.delete(key);
      }),
    );
  }
  if (types.serviceWorkers) {
    jobs.push(
      settle(async () => {
        for (const reg of await navigator.serviceWorker.getRegistrations()) await reg.unregister();
      }),
    );
  }
  await Promise.all(jobs);
  return true;
}

/**
 * Runs in every frame of an inspected page (scripting.executeScript): the URLs of its
 * videos, audio, frames, embeds and scripts, and of media requests in its network log.
 */
function collectPageResources() {
  const items = [];
  const add = (kind, url, detail = '') => {
    if (url) items.push({ kind, url: String(url), detail: String(detail || '') });
  };
  for (const m of document.querySelectorAll('video, audio')) {
    add(m.localName, m.currentSrc || m.src, [m.duration > 0 ? `${Math.round(m.duration)} s` : '', m.paused ? 'paused' : 'playing'].filter(Boolean).join(' · '));
    for (const s of m.querySelectorAll('source')) add('source', s.src, s.type);
    for (const t of m.querySelectorAll('track')) add('track', t.src, [t.kind, t.srclang].filter(Boolean).join(' '));
    if (m.poster) add('poster', m.poster);
  }
  for (const f of document.querySelectorAll('iframe, frame')) add(f.localName, f.src || 'about:blank', f.title || f.name);
  for (const e of document.querySelectorAll('embed')) add('embed', e.src, e.type);
  for (const o of document.querySelectorAll('object')) add('object', o.data, o.type);
  for (const s of document.querySelectorAll('script[src]')) add('script', s.src, [s.async && 'async', s.defer && 'defer'].filter(Boolean).join(' '));
  // Streams behind blob: videos show up as requests (HLS / DASH manifests and segments).
  const MEDIA = /\.(m3u8|mpd|mp4|m4v|m4s|m4a|webm|mkv|mov|ts|mp3|aac|ogg|oga|ogv|flac|wav|flv)(\?|#|$)/i;
  for (const r of performance.getEntriesByType('resource')) {
    if (MEDIA.test(r.name) || r.initiatorType === 'video' || r.initiatorType === 'audio') add('network', r.name, r.initiatorType);
  }
  return { frameUrl: location.href, top: window === window.top, items };
}

/**
 * Runs in every frame of an inspected page (scripting.executeScript): what can give away
 * the ads it runs — script and frame URLs, every request, elements matching
 * `slotSelectors` (ad slots, reported as "selector × count"), and the ad code written into
 * the page itself (inline scripts, and payloads kept base64-encoded), where the ad
 * networks are often named even though nothing points at them from a URL.
 */
function collectAdSignals(slotSelectors) {
  const items = [];
  const seen = new Set();
  const add = (kind, url, detail = '') => {
    const key = `${kind}\n${url}\n${detail}`;
    if (seen.has(key)) return;
    seen.add(key);
    items.push({ kind, url: String(url || ''), detail: String(detail || '') });
  };
  for (const s of document.querySelectorAll('script[src]')) {
    const attrs = [...s.attributes].filter((a) => a.name.startsWith('data-') && a.value).map((a) => `${a.name}="${a.value}"`).join(' ');
    add('script', s.src, attrs);
  }
  for (const f of document.querySelectorAll('iframe, frame')) if (/^https?:/.test(f.src)) add('iframe', f.src, f.title || f.name);
  for (const r of performance.getEntriesByType('resource')) add('request', r.name, r.initiatorType);
  for (const sel of slotSelectors) {
    let n = 0;
    try {
      n = document.querySelectorAll(sel).length;
    } catch {
      // Not a selector this browser knows.
    }
    if (n) add('slot', '', `${sel} × ${n}`);
  }

  // Inline code. Only what looks like an ad tag is sent on, cut short: the inspector
  // matches the network names and tag URLs in it (src/ads.rs).
  const AD = /(ads?bygoogle|monetag|adsterra|propeller|hilltopads|popads|popcash|juicyads|exoclick|popmagic|adcash|admaven|ad-maven|onclicka|onclckvd|richads|mgid|taboola|outbrain|prebid|aniview|primis|teads|spotx|adnxs|doubleclick|googlesyndication|data-zone|zone[_ -]?id|popunder|interstitial|tag\.min\.js|animeapp|ag_custom_domain|rzqfd|zgiqd|preroll)/i;
  const CODE = /[<>{}\[\]]|=>|\bfunction\b|\bvar\b|\blet\b|\bconst\b/;
  const MAX = 50000; // characters of inline code per frame
  let sent = 0;
  const inline = (text, keep) => {
    const t = String(text || '');
    if (!t || sent >= MAX || t.length < 16) return;
    const hit = AD.exec(t);
    if (!hit && !keep) return;
    // Keep the part around the ad marker (a long script can hold it in the middle).
    const from = hit ? Math.max(0, hit.index - 600) : 0;
    const part = t.slice(from, from + Math.min(4000, MAX - sent));
    sent += part.length;
    add('inline', location.href, part);
  };
  // Ad tags are often kept encoded (base64 in a config or a script block): decode what
  // decodes into markup or an ad tag, and look inside that too (a couple of levels).
  let attempts = 0;
  const decode = (text, depth) => {
    for (const m of String(text).matchAll(/[A-Za-z0-9+/_-]{60,6000}={0,2}/g)) {
      if (attempts++ > 60) return;
      let d;
      try {
        d = atob(m[0].replace(/-/g, '+').replace(/_/g, '/'));
      } catch {
        continue;
      }
      if (!d || !/[\x20-\x7e]/.test(d)) continue;
      if (!AD.test(d) && !/https?:\/\/|<(iframe|script)\b/i.test(d)) continue;
      inline(d, true);
      if (depth < 2) decode(d, depth + 1);
    }
  };
  for (const s of document.querySelectorAll('script:not([src])')) {
    const t = s.textContent || '';
    if (t.length < 16) continue;
    if (AD.test(t)) inline(t);
    if (t.length >= 64 && t.length < 400000 && CODE.test(t)) decode(t, 0);
  }
  return { frameUrl: location.href, items };
}

/**
 * Chromium: an element's picture from screenshots of the visible tab, scrolling through
 * elements taller than the window (captureVisibleTab allows two captures a second).
 * `m` is where the element is (see shotStart in inspect.js); `scroll(dy)` scrolls the page
 * and resolves to where it is then.
 */
async function captureBySlices(api, tab, m, scroll) {
  const MAX_CSS_HEIGHT = 12000;
  const height = Math.min(m.rect.height, MAX_CSS_HEIGHT);
  let canvas = null;
  let ctx = null;
  let done = 0; // CSS pixels of the element drawn so far
  for (let slice = 0; slice < 40; slice++) {
    const shot = await api.tabs.captureVisibleTab(tab.windowId, { format: 'png' });
    const img = await createImageBitmap(await (await fetch(shot)).blob());
    const scale = img.width / m.viewport.width;
    const left = Math.max(m.rect.x, 0);
    const right = Math.min(m.rect.x + m.rect.width, m.viewport.width);
    if (!canvas) {
      if (right <= left) throw new Error('the element is outside the page');
      canvas = new OffscreenCanvas(Math.round((right - left) * scale), Math.round(height * scale));
      ctx = canvas.getContext('2d');
    }
    const from = Math.max(m.rect.y + done, 0);
    const to = Math.min(m.rect.y + height, m.viewport.height);
    if (to > from) {
      const w = (right - left) * scale;
      ctx.drawImage(img, left * scale, from * scale, w, (to - from) * scale, 0, (from - m.rect.y) * scale, w, (to - from) * scale);
      done = to - m.rect.y;
    }
    img.close();
    if (done >= height - 0.5) break;
    await new Promise((r) => setTimeout(r, 550));
    const before = m.rect.y;
    m = await scroll(Math.max(100, m.viewport.height - 80));
    if (Math.abs(m.rect.y - before) < 1) break; // the page can't scroll further
  }
  return canvas.convertToBlob({ type: 'image/png' });
}

/** `*` wildcards over a whole URL (case-insensitive). */
export function globToRegExp(glob) {
  return new RegExp(`^${glob.split('*').map((p) => p.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('.*')}$`, 'i');
}

/** The host of a URL ('' if none). */
export function hostOf(u) {
  try {
    return new URL(u).hostname.toLowerCase();
  } catch {
    return '';
  }
}

/**
 * The enabled throttle rule (see src/netlog.rs) for a request to `url` made by a page of
 * `pageUrl` in tab `tabId`, or null. Rules belong to a site (and its subdomains), and
 * either to one tab or to every tab.
 */
export function throttleRuleFor(rules, pageUrl, url, method, tabId) {
  const host = hostOf(pageUrl);
  if (!host) return null;
  return (
    rules.find(
      (r) =>
        r.enabled &&
        (r.tab == null || r.tab === tabId) &&
        (host === r.site || host.endsWith(`.${r.site}`)) &&
        (!r.method || r.method.toUpperCase() === String(method || 'GET').toUpperCase()) &&
        globToRegExp(r.pattern || '*').test(url),
    ) || null
  );
}

/** Throttle rules: those of every tab (kept) and those of one tab (this browser session). */
export async function readThrottleRules(api) {
  const kept = (await api.storage.local.get('smThrottle')).smThrottle || [];
  const tabs = api.storage.session ? (await api.storage.session.get('smThrottleTabs')).smThrottleTabs || [] : [];
  return [...kept.map((r) => ({ ...r, tab: null })), ...tabs];
}

/** Saves a blob as a downloaded file (UI pages). */
function saveBlob(filename, blob) {
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  a.style.display = 'none';
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 10000);
}

/** Like tabOut, with the title of the native tab group the tab is in. */
export async function tabOutWithGroup(api, t, titles = new Map()) {
  const out = tabOut(t);
  if (api.tabGroups && t.groupId != null && t.groupId >= 0) {
    if (!titles.has(t.groupId)) {
      titles.set(t.groupId, api.tabGroups.get(t.groupId).then((g) => g.title || null, () => null));
    }
    out.groupTitle = await titles.get(t.groupId);
  }
  return out;
}

// ---- IndexedDB ----
// The extension's database (smPlatform.db* use the 'session-manager' one). Stores: meta
// ('state': the state without tabs or snapshots, as JSON), tabs (key: entry id; { s:
// session id, o: position, a: 1 if open else 0, j: entry JSON }, indexed by session and by
// `a`) and vectors (key: session id; its vector index as JSON). Only the background writes.
// Version 2 added the index of open tabs (the background reads only those of inactive
// sessions); version 3 the snapshots (key: snapshot id; { s: session id, j: snapshot JSON },
// indexed by session).
// tools/idb-conformance.js runs this against real browsers and the test fake.
export const DB_VERSION = 3;

const idbReq = (r) =>
  new Promise((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });

const idbDone = (tx) =>
  new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error || new Error('database write failed'));
    tx.onabort = () => reject(tx.error || new Error('database write aborted'));
  });

/** The database `name`; `factory` gives the IndexedDB to use (read when first opened). */
export function createDb(name, factory = () => globalThis.indexedDB) {
  let opening = null;

  /** Opened once (and again if it was closed or failed to open). */
  function open() {
    if (opening) return opening;
    opening = new Promise((resolve, reject) => {
      let req;
      try {
        const idb = factory();
        if (!idb) throw new Error('IndexedDB is not available');
        req = idb.open(name, DB_VERSION);
      } catch (e) {
        reject(e);
        return;
      }
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains('meta')) db.createObjectStore('meta');
        const tabs = db.objectStoreNames.contains('tabs') ? req.transaction.objectStore('tabs') : db.createObjectStore('tabs');
        if (!tabs.indexNames.contains('session')) tabs.createIndex('session', 's');
        // Records saved before (version 1) have no `a`: the background reads them all once
        // and saves them again (the state says which layout it was saved with).
        if (!tabs.indexNames.contains('open')) tabs.createIndex('open', 'a');
        if (!db.objectStoreNames.contains('vectors')) db.createObjectStore('vectors');
        if (!db.objectStoreNames.contains('snapshots')) db.createObjectStore('snapshots').createIndex('session', 's');
      };
      req.onsuccess = () => {
        const db = req.result;
        // Another version of the extension upgrades it: let go, open again next time.
        db.onversionchange = () => {
          db.close();
          opening = null;
        };
        db.onclose = () => {
          opening = null;
        };
        resolve(db);
      };
      req.onerror = () => reject(req.error || new Error('the database could not be opened'));
      req.onblocked = () => reject(new Error('the database is in use by an older version of the extension'));
    });
    opening.catch(() => {
      opening = null;
    });
    return opening;
  }

  return {
    open,

    /** The saved state and every tab: { header: string|null, tabs: [{ id, s, j }] }. */
    async load() {
      const db = await open();
      const tx = db.transaction(['meta', 'tabs'], 'readonly');
      const tabs = tx.objectStore('tabs');
      const [header, keys, values] = await Promise.all([
        idbReq(tx.objectStore('meta').get('state')),
        idbReq(tabs.getAllKeys()),
        idbReq(tabs.getAll()),
      ]);
      return { header: header ?? null, tabs: values.map((v, i) => ({ id: keys[i], s: v.s, o: v.o ?? 0, a: v.a ?? 0, j: v.j })) };
    },

    /**
     * The state, the active session's tabs and the open tabs of every session, in one
     * transaction: what the background keeps in memory. { header, tabs: [{ id, s, o, a, j }] }
     * (a tab can be listed twice).
     */
    async loadPartial() {
      const db = await open();
      const tx = db.transaction(['meta', 'tabs'], 'readonly');
      const header = await idbReq(tx.objectStore('meta').get('state'));
      if (!header) return { header: null, tabs: [] };
      const active = JSON.parse(header).active_session;
      const tabs = tx.objectStore('tabs');
      const [sk, sv, ok, ov] = await Promise.all([
        idbReq(tabs.index('session').getAllKeys(active)),
        idbReq(tabs.index('session').getAll(active)),
        idbReq(tabs.index('open').getAllKeys(1)),
        idbReq(tabs.index('open').getAll(1)),
      ]);
      const rec = (keys, values) => values.map((v, i) => ({ id: keys[i], s: v.s, o: v.o ?? 0, a: v.a ?? 0, j: v.j }));
      return { header, tabs: rec(sk, sv).concat(rec(ok, ov)) };
    },

    /** Every tab of these sessions: [{ id, s, o, a, j }]. */
    async loadSessions(sessions) {
      const db = await open();
      const index = db.transaction('tabs', 'readonly').objectStore('tabs').index('session');
      const lists = await Promise.all(sessions.map((id) => Promise.all([idbReq(index.getAllKeys(id)), idbReq(index.getAll(id))])));
      return lists.flatMap(([keys, values]) => values.map((v, i) => ({ id: keys[i], s: v.s, o: v.o ?? 0, a: v.a ?? 0, j: v.j })));
    },

    /**
     * One transaction: empties the tabs first if `clear`, deletes every tab of the sessions
     * `delSessions`, puts tabs ([{ id, s, o, a, j }]), deletes tabs (ids) and sets the
     * state. Nothing is written if any part fails.
     */
    async write(header, puts, dels, clear = false, delSessions = [], snapPuts = [], snapDels = []) {
      const db = await open();
      const tx = db.transaction(['meta', 'tabs', 'snapshots'], 'readwrite');
      const done = idbDone(tx);
      const store = tx.objectStore('tabs');
      const snaps = tx.objectStore('snapshots');
      if (clear) store.clear();
      if (delSessions.length) {
        // A deleted session's tabs and snapshots.
        const keys = await Promise.all(delSessions.map((id) => idbReq(store.index('session').getAllKeys(id))));
        for (const k of keys.flat()) store.delete(k);
        const snapKeys = await Promise.all(delSessions.map((id) => idbReq(snaps.index('session').getAllKeys(id))));
        for (const k of snapKeys.flat()) snaps.delete(k);
      }
      for (const p of puts) store.put({ s: p.s, o: p.o ?? 0, a: p.a ?? 0, j: p.j }, p.id);
      for (const id of dels) store.delete(id);
      for (const p of snapPuts) snaps.put({ s: p.s, j: p.j }, p.id);
      for (const id of snapDels) snaps.delete(id);
      tx.objectStore('meta').put(header, 'state');
      await done;
    },

    /** The snapshots (with their tabs) of these sessions: [{ id, s, j }]. */
    async loadSnapshots(sessions) {
      const db = await open();
      const index = db.transaction('snapshots', 'readonly').objectStore('snapshots').index('session');
      const lists = await Promise.all(sessions.map((id) => Promise.all([idbReq(index.getAllKeys(id)), idbReq(index.getAll(id))])));
      return lists.flatMap(([keys, values]) => values.map((v, i) => ({ id: keys[i], s: v.s, j: v.j })));
    },

    /** Empties the state, tabs and snapshots (after the state was saved in storage.local instead). */
    async clear() {
      const db = await open();
      const tx = db.transaction(['meta', 'tabs', 'snapshots'], 'readwrite');
      const done = idbDone(tx);
      tx.objectStore('meta').clear();
      tx.objectStore('tabs').clear();
      tx.objectStore('snapshots').clear();
      await done;
    },

    /**
     * For pages: the saved state, and the tabs of the sessions whose `tabs_revision` isn't
     * the one in `known` ({ sessionId: revision }), read in one transaction.
     * Returns { header, sessions: [{ id, tabs: [{ o, j }] }] } or null if nothing is saved.
     */
    async readState(known) {
      const db = await open();
      const tx = db.transaction(['meta', 'tabs'], 'readonly');
      const header = await idbReq(tx.objectStore('meta').get('state'));
      if (!header) return null;
      const wanted = (JSON.parse(header).sessions || []).filter((s) => known[s.id] !== (s.tabs_revision || 0)).map((s) => s.id);
      const index = tx.objectStore('tabs').index('session');
      const lists = await Promise.all(wanted.map((id) => idbReq(index.getAll(id))));
      return { header, sessions: wanted.map((id, i) => ({ id, tabs: lists[i].map((t) => ({ o: t.o ?? 0, j: t.j })) })) };
    },

    async getVectors(session) {
      const db = await open();
      return (await idbReq(db.transaction('vectors', 'readonly').objectStore('vectors').get(session))) ?? null;
    },

    async putVectors(session, json) {
      const db = await open();
      const tx = db.transaction('vectors', 'readwrite');
      const done = idbDone(tx);
      tx.objectStore('vectors').put(json, session);
      await done;
    },

    async deleteVectors(sessions) {
      if (!sessions.length) return;
      const db = await open();
      const tx = db.transaction('vectors', 'readwrite');
      const done = idbDone(tx);
      for (const id of sessions) tx.objectStore('vectors').delete(id);
      await done;
    },
  };
}

const smDb = createDb('session-manager');

export function cookieOut(c) {
  return {
    name: c.name,
    domain: c.domain,
    path: c.path,
    secure: !!c.secure,
    storeId: c.storeId ?? null,
    partitionKey: c.partitionKey ?? null,
  };
}

/** What pages without the tabs API (see installPlatform) ask the background to do. */
const PROXIED = [
  'getTab', 'queryTabs', 'reloadTab', 'openUrl', 'hasPermission', 'focusTab', 'activateTab', 'openManager', 'currentWindowId',
  'openInspector', 'dockInspector', 'undockInspector', 'moveInspector', 'verifyDock', 'inspectorInject', 'inspect',
  'collectResources', 'collectAdSignals', 'tabInfo', 'captureTabImage',
  'netStart', 'netStop', 'netCommand', 'netReloadAndRecord', 'getThrottle', 'setThrottle', 'sessionGet', 'sessionSet',
  'collectCaptureMedia', 'captureFlash', 'openCapture', 'sessionList',
];

/** How long the worker stays up without jobs: it holds its own copy of the wasm memory. */
const WORKER_IDLE_MS = 60_000;

/**
 * A page's worker thread (web/worker.js), started on first use and stopped when idle.
 * Where workers can't run (the background service worker, tests), jobs just reject.
 */
function workerClient() {
  let w = null;
  let up = false;
  let broken = false; // failed to start: don't keep trying
  let nextId = 1;
  let idle = 0;
  const pending = new Map();

  function stop(reason) {
    w?.terminate();
    w = null;
    up = false;
    for (const { reject } of pending.values()) reject(new Error(reason));
    pending.clear();
  }

  function start() {
    if (w || broken) return w;
    if (typeof Worker !== 'function' || typeof document === 'undefined') {
      broken = true;
      return null;
    }
    try {
      w = new Worker('worker.js', { type: 'module' });
    } catch (e) {
      broken = true;
      console.warn('[session-manager] no worker thread, working on the page', e);
      return null;
    }
    w.onmessage = ({ data }) => {
      if (data.ready) up = true;
      if (data.failed) {
        broken = true;
        console.warn('[session-manager] worker failed to start, working on the page:', data.failed);
        stop('the worker failed to start');
        return;
      }
      const job = pending.get(data.id);
      if (!job) return;
      pending.delete(data.id);
      if ('error' in data) job.reject(new Error(data.error));
      else job.resolve(data.out);
    };
    w.onerror = (e) => {
      e.preventDefault?.();
      // Crashed (or never loaded): later jobs start a new one, unless it never came up.
      if (!up) broken = true;
      stop(`the worker stopped: ${e.message || 'error'}`);
    };
    return w;
  }

  function touch() {
    clearTimeout(idle);
    idle = setTimeout(() => {
      if (pending.size === 0) stop('idle');
      else touch();
    }, WORKER_IDLE_MS);
  }

  return {
    ready() {
      if (start()) touch();
      return up;
    },
    run(op, text, bytes) {
      if (!start()) return Promise.reject(new Error('no worker thread'));
      touch();
      const id = nextId++;
      // `bytes` may be a view into the wasm memory: send a copy, and hand its buffer over.
      const copy = bytes && bytes.length ? bytes.slice() : null;
      return new Promise((resolve, reject) => {
        pending.set(id, { resolve, reject });
        w.postMessage({ id, op, text: text ?? '', bytes: copy }, copy ? [copy.buffer] : []);
      });
    },
  };
}

export function installPlatform(api, overrides = {}) {
  const worker = workerClient();
  // Events that arrive before the wasm module is ready are queued, so a background
  // service worker woken up by an event doesn't lose it.
  const queue = [];
  let handler = null;
  // UI pages: the action to run on the next pointer release (see setGestureAction), and
  // this page's window (for opening the side panel without waiting).
  let gesture = '';
  let pageWindowId = null;

  // How long the background takes per event and per command, and its memory, for the
  // performance tests in real browsers (tools/perf-real-test.mjs asks with { smTimings }).
  // Two clock reads per event and the last 256 times per kind: nothing more.
  const timings = new Map();
  const loadedAt = performance.now();
  let startupMs = null;
  let wasmMemory = null;
  const record = (kind, ms) => {
    let list = timings.get(kind);
    if (!list) timings.set(kind, (list = []));
    list.push(ms);
    if (list.length > 256) list.shift();
  };
  const kindOf = (ev) => (ev.type === 'message' ? `cmd:${(/"cmd":"(\w+)"/.exec(ev.payload) || [])[1] || '?'}` : ev.type);

  function emit(ev) {
    if (handler) {
      const t = performance.now();
      const done = Promise.resolve(handler(ev));
      done.finally(() => record(kindOf(ev), performance.now() - t)).catch(() => {});
      return done;
    }
    return new Promise((resolve, reject) => queue.push({ ev, resolve, reject }));
  }

  function fire(ev) {
    emit(ev).catch((e) => console.error('[session-manager] event failed', ev.type, e));
  }

  // Tab events are fired in the order they happened, even when one has to wait for its
  // tab group title.
  let tabEvents = Promise.resolve();
  function fireInOrder(make) {
    tabEvents = tabEvents.then(make).then(
      (ev) => ev && fire(ev),
      (e) => console.error('[session-manager] could not read tab event', e),
    );
  }

  // Per-tab state for the browser session (storage.session): tabs with a docked inspector
  // (docked again as soon as their page starts loading), and tabs recording their requests
  // (tab -> URL patterns of the site, where the recorder runs from the start of each page).
  const session = async (key, fallback) => (api.storage.session ? (await api.storage.session.get(key))[key] ?? fallback : fallback);
  const dockedTabs = () => session('smDocked', []);
  async function setDocked(tabId, on) {
    if (!api.storage.session) return;
    const list = (await dockedTabs()).filter((id) => id !== tabId);
    if (on) list.push(tabId);
    await api.storage.session.set({ smDocked: list });
    await syncPageScripts();
  }
  async function setRecording(tabId, matches) {
    if (!api.storage.session) return;
    const all = await session('smRecording', {});
    if (matches) all[tabId] = matches;
    else delete all[tabId];
    await api.storage.session.set({ smRecording: all });
    await syncPageScripts();
  }
  // Registers the recorder (page world, document start) for the sites of recording tabs,
  // and the boot script (which re-docks inspectors early) while a tab is docked.
  async function syncPageScripts() {
    if (!api.scripting || !api.scripting.registerContentScripts) return;
    const recording = [...new Set(Object.values(await session('smRecording', {})).flat())];
    const docked = (await dockedTabs()).length > 0;
    const existing = (await api.scripting.getRegisteredContentScripts()).map((r) => r.id).filter((id) => id === 'sm-net-record' || id === 'sm-boot');
    if (existing.length) await api.scripting.unregisterContentScripts({ ids: existing });
    const regs = [];
    if (recording.length) {
      regs.push({ id: 'sm-net-record', js: ['net-recorder.js'], matches: recording, runAt: 'document_start', world: 'MAIN', allFrames: false, persistAcrossSessions: false });
    }
    if (docked) {
      regs.push({ id: 'sm-boot', js: ['boot.js'], matches: ['<all_urls>'], runAt: 'document_start', allFrames: false, persistAcrossSessions: false });
    }
    if (regs.length) await api.scripting.registerContentScripts(regs);
  }
  const throttleRules = () => readThrottleRules(api);

  const platform = {
    info() {
      return {
        browser: 'unknown',
        tabGroups: !!(api.tabs?.group && api.tabGroups),
        perHostCache: false,
        sidebar: !!(api.sidePanel || api.sidebarAction),
        extensionId: api.runtime.id || '',
      };
    },

    // ---- tabs ----
    async queryTabs() {
      const titles = new Map();
      return Promise.all((await api.tabs.query({})).map((t) => tabOutWithGroup(api, t, titles)));
    },

    /** A tab by id, or (id == null) the active tab of the last focused window. */
    async getTab(id) {
      if (id != null) return tabOut(await api.tabs.get(id));
      const [tab] = await api.tabs.query({ active: true, lastFocusedWindow: true });
      if (!tab) throw new Error('no active tab');
      return tabOut(tab);
    },

    async reloadTab(id) {
      await api.tabs.reload(id, { bypassCache: true });
    },

    async createTab(o) {
      const props = { active: !!o.active, pinned: !!o.pinned };
      if (o.url) props.url = o.url; // none: the new tab page
      if (o.windowId != null) props.windowId = o.windowId;
      let tab = await api.tabs.create(props);
      if (o.discarded && !o.active && !o.pinned) {
        try {
          const d = await api.tabs.discard(tab.id);
          if (d) tab = d;
        } catch (e) {
          // Not fatal: the tab is open, just loaded.
          console.warn('[session-manager] could not discard tab', e);
        }
      }
      return tabOut(tab);
    },

    async createWindow() {
      const w = await api.windows.create({ focused: true });
      return { windowId: w.id, tabIds: (w.tabs || []).map((t) => t.id) };
    },

    async removeTabs(ids) {
      if (ids.length) await api.tabs.remove(ids);
    },

    async activateTab(id) {
      await api.tabs.update(id, { active: true });
    },

    async focusTab(id) {
      const t = await api.tabs.update(id, { active: true });
      await api.windows.update(t.windowId, { focused: true });
    },

    async moveTabs(ids, windowId, index) {
      if (ids.length) await api.tabs.move(ids, { windowId, index });
    },

    async groupTabs(ids, title, windowId) {
      if (!api.tabs.group || !ids.length) return false;
      const groupId = await api.tabs.group({ tabIds: ids, createProperties: { windowId } });
      if (api.tabGroups) await api.tabGroups.update(groupId, { title });
      return true;
    },

    async ungroupTabs(ids) {
      if (api.tabs.ungroup && ids.length) await api.tabs.ungroup(ids);
    },

    // ---- native tab groups (workspaces in the tab strip) ----
    async queryTabGroups() {
      if (!api.tabGroups) return [];
      return (await api.tabGroups.query({})).map((g) => ({
        id: g.id,
        windowId: g.windowId,
        title: g.title || '',
        color: g.color || '',
        collapsed: !!g.collapsed,
      }));
    },

    /** Adds tabs to a group (groupId == null: a new group in windowId). Resolves to the group id. */
    async groupInto(ids, groupId, windowId) {
      const opts = groupId != null ? { tabIds: ids, groupId } : { tabIds: ids, createProperties: { windowId } };
      return await api.tabs.group(opts);
    },

    /** props: { title, color, collapsed? } */
    async updateTabGroup(id, props) {
      await api.tabGroups.update(id, props);
    },

    // ---- hiding tabs (Firefox, with the optional tabHide permission) ----
    async hideTabs(ids) {
      if (api.tabs.hide && ids.length) await api.tabs.hide(ids);
    },

    async showTabs(ids) {
      if (api.tabs.show && ids.length) await api.tabs.show(ids);
    },

    /** Text before the window title (Firefox only). */
    async setTitlePreface(_windowId, _text) {},

    // ---- page guards ----

    /** Replaces our page scripts (ids starting with "sm-guard-") with `regs`. */
    async syncContentScripts(regs) {
      if (!api.scripting || !api.scripting.registerContentScripts) throw new Error('this browser cannot register page scripts');
      const existing = await api.scripting.getRegisteredContentScripts();
      const ours = existing.map((s) => s.id).filter((id) => id.startsWith('sm-guard-'));
      if (ours.length) await api.scripting.unregisterContentScripts({ ids: ours });
      const clean = regs.map((r) => {
        const out = { ...r };
        if (!out.excludeMatches.length) delete out.excludeMatches;
        return out;
      });
      if (clean.length) await api.scripting.registerContentScripts(clean);
    },

    /** Replaces our declarativeNetRequest dynamic rules (script blocking). */
    async setBlockRules(rules) {
      const dnr = api.declarativeNetRequest;
      if (!dnr) throw new Error('this browser cannot block requests');
      const old = await dnr.getDynamicRules();
      await dnr.updateDynamicRules({ removeRuleIds: old.map((r) => r.id), addRules: rules });
    },

    /** Firefox: blank out `debugger` in script files as they load. Elsewhere: unsupported. */
    async setScriptRewrite(_enabled, _exceptions) {},

    // ---- inspector ----

    /** Opens the inspector for a tab where the user last had it: docked (the default) or in a window. */
    async openInspector(tabId) {
      const { smInspectorDock } = await api.storage.local.get('smInspectorDock');
      if (smInspectorDock !== false) return platform.dockInspector(tabId);
      const url = api.runtime.getURL(`inspector.html?tab=${tabId}`);
      await api.windows.create({ url, type: 'popup', width: 1100, height: 780 });
    },

    /** Docks the inspector at the bottom of the tab's page (again after it navigates). */
    async dockInspector(tabId) {
      await platform.inspectorInject(tabId);
      await platform.inspect(tabId, { op: 'dock', url: api.runtime.getURL(`inspector.html?tab=${tabId}`) });
      await setDocked(tabId, true);
    },

    async undockInspector(tabId) {
      await setDocked(tabId, false);
      await platform.inspect(tabId, { op: 'undock' }).catch(() => {});
    },

    /**
     * Moves this inspector ('bottom': docked in the page, 'window': its own window) and
     * remembers the choice. The inspector page that asked goes away.
     */
    async moveInspector(tabId, where) {
      const bottom = where === 'bottom';
      await api.storage.local.set({ smInspectorDock: bottom });
      if (bottom) {
        await platform.dockInspector(tabId);
        const tab = await api.tabs.update(tabId, { active: true });
        await api.windows.update(tab.windowId, { focused: true });
        if (globalThis.location && location.pathname.endsWith('/inspector.html')) window.close();
      } else {
        await api.windows.create({ url: api.runtime.getURL(`inspector.html?tab=${tabId}`), type: 'popup', width: 1100, height: 780 });
        await platform.undockInspector(tabId); // removes this (docked) page
      }
    },

    /** Docked inspectors: true if the page's dock is the one that loaded this page. */
    async verifyDock(tabId, token) {
      return (await platform.inspect(tabId, { op: 'dockToken' })) === token;
    },

    /**
     * Connects to the inspector content script of a tab: `cb(json)` gets its events
     * ({ picked }, { pickCancelled }, { changed, details, title }) and, when the page goes
     * away (navigation, reload, closed tab), { disconnected: true }.
     */
    inspectorConnect(tabId, cb) {
      const port = api.tabs.connect(tabId, { name: 'sm-inspector', frameId: 0 });
      port.onMessage.addListener((msg) => cb(JSON.stringify(msg)));
      port.onDisconnect.addListener(() => cb(JSON.stringify({ disconnected: true })));
    },

    // ---- network recording and throttling (inspector) ----

    /**
     * Starts recording a tab's requests: now (injecting the page-world recorder if needed),
     * and from the start of every page the tab loads on this site until netStop.
     */
    async netStart(tabId) {
      const tab = await api.tabs.get(tabId);
      const u = new URL(tab.url);
      const matches = u.protocol === 'file:' ? ['file:///*'] : [`${u.protocol}//${u.hostname}/*`];
      await platform.inspect(tabId, { op: 'netFlag', on: true });
      await setRecording(tabId, matches);
      const token = `sm-net-${crypto.randomUUID()}`;
      let ready = await platform.inspect(tabId, { op: 'netHello', token });
      if (!ready) {
        await api.scripting.executeScript({ target: { tabId, frameIds: [0] }, files: ['net-recorder.js'], world: 'MAIN' });
        ready = await platform.inspect(tabId, { op: 'netHello', token });
      }
      if (!ready) throw new Error("this page's requests can't be recorded");
      await platform.inspect(tabId, { op: 'netCmd', cmd: { cmd: 'start' } });
    },

    /** A command for the recorder: { cmd: 'stop' | 'start' | 'clear' } or { cmd: 'replay', ids, gap }. */
    async netCommand(tabId, cmd) {
      await platform.inspect(tabId, { op: 'netCmd', cmd });
    },

    async netStop(tabId) {
      await setRecording(tabId, null);
      await platform.inspect(tabId, { op: 'netFlag', on: false }).catch(() => {});
      await platform.inspect(tabId, { op: 'netCmd', cmd: { cmd: 'stop' } }).catch(() => {});
    },

    /** Records a tab from the very start of its page: starts recording, then reloads it. */
    async netReloadAndRecord(tabId) {
      await platform.netStart(tabId);
      await api.tabs.reload(tabId);
    },

    /**
     * Throttle rules (see src/netlog.rs ThrottleRule), applied by the background. Rules
     * of one tab (`tab` set) last for the browser session; rules of every tab are kept.
     */
    async getThrottle() {
      return throttleRules();
    },

    async setThrottle(rules) {
      await api.storage.local.set({ smThrottle: rules.filter((r) => r.tab == null) });
      if (api.storage.session) await api.storage.session.set({ smThrottleTabs: rules.filter((r) => r.tab != null) });
    },

    /** Text kept for the browser session (the inspector's state of a tab). */
    async sessionGet(key) {
      return session(key, null);
    },

    async sessionSet(key, value) {
      if (api.storage.session) await api.storage.session.set({ [key]: value });
    },

    /** Background: applies throttle rules. Browser specific (Firefox: webRequest; Chrome: debugger). */
    installThrottle() {},

    /** Scripts, frames, requests and ad slots of every frame of a tab (see src/ads.rs). */
    async collectAdSignals(tabId, slotSelectors) {
      const results = await api.scripting.executeScript({ target: { tabId, allFrames: true }, func: collectAdSignals, args: [slotSelectors] });
      return results.filter((r) => r && r.result).flatMap((r) => r.result.items.map((i) => ({ ...i, frame: r.result.frameUrl })));
    },

    /**
     * A screenshot of an element of a tab (node id from the inspector). `action`:
     * 'download' saves a PNG, 'copy' puts it on the clipboard. Resolves to its size.
     */
    async captureElement(tabId, id, action) {
      const tab = await platform.tabInfo(tabId);
      let blob;
      try {
        const m = await platform.inspect(tabId, { op: 'shotStart', id });
        blob = await platform.captureRegion(tab, m, (dy) => platform.inspect(tabId, { op: 'shotScroll', dy }));
      } finally {
        await platform.inspect(tabId, { op: 'shotEnd' }).catch(() => {});
      }
      const img = await createImageBitmap(blob);
      const size = { width: img.width, height: img.height };
      img.close();
      if (action === 'copy') {
        await navigator.clipboard.write([new ClipboardItem({ 'image/png': blob })]);
      } else {
        let host = 'page';
        try {
          host = new URL(tab.url).hostname || host;
        } catch {}
        const stamp = new Date().toISOString().replace(/[:.]/g, '-').slice(0, 19);
        saveBlob(`element-${host}-${stamp}.png`, blob);
      }
      return size;
    },

    /** Id, window and URL of a tab. */
    async tabInfo(tabId) {
      const t = await api.tabs.get(tabId);
      return { id: t.id, windowId: t.windowId, url: t.url || '' };
    },

    /** A PNG of the element where `m` says it is. Chromium: from screenshots of the tab. */
    async captureRegion(tab, m, scroll) {
      return captureBySlices(api, tab, m, scroll);
    },

    /** Injects the inspector content script into the tab's top frame. */
    async inspectorInject(tabId) {
      await api.scripting.executeScript({ target: { tabId, frameIds: [0] }, files: ['inspect.js'], injectImmediately: true });
    },

    /** A request to the inspector content script ({ op, ...args }); resolves to its result. */
    async inspect(tabId, request) {
      const r = await api.tabs.sendMessage(tabId, { smInspect: request }, { frameId: 0 });
      if (!r) throw new Error('the page did not answer (reload it and try again)');
      if (!r.ok) throw new Error(r.error);
      return r.result;
    },

    /** Videos, frames, scripts... of every frame of a tab. */
    async collectResources(tabId) {
      const results = await api.scripting.executeScript({ target: { tabId, allFrames: true }, func: collectPageResources });
      return results
        .filter((r) => r && r.result)
        .flatMap((r) => r.result.items.map((i) => ({ ...i, frame: r.result.frameUrl, top: !!r.result.top })));
    },

    // ---- capture (the inspector's Capture view; capture windows run web/capture-engine.js) ----

    /** Media elements and media URLs of every frame of a tab (see web/capture-page.js). */
    async collectCaptureMedia(tabId) {
      // Frames the extension can't reach are left out.
      await api.scripting.executeScript({ target: { tabId, allFrames: true }, files: ['capture-page.js'] }).catch(() => {});
      const results = await api.scripting.executeScript({ target: { tabId, allFrames: true }, func: () => globalThis.__smCapture?.list() ?? null });
      const media = [];
      const urls = [];
      for (const r of results) {
        if (!r || !r.result) continue;
        const frameId = r.frameId ?? 0;
        for (const m of r.result.items) media.push({ ...m, frameId, frameUrl: r.result.frameUrl, top: !!r.result.top });
        for (const u of r.result.urls) urls.push({ ...u, frameId });
      }
      return { media, urls };
    },

    /** Scrolls to a media element of a frame and outlines it for a moment. */
    async captureFlash(tabId, frameId, id) {
      const target = { tabId, frameIds: [frameId] };
      await api.scripting.executeScript({ target, files: ['capture-page.js'] });
      await api.scripting.executeScript({ target, func: (el) => globalThis.__smCapture?.flash(el), args: [id] });
    },

    /** Opens a capture window (capture.html, `params` as its query). */
    async openCapture(params) {
      const q = new URLSearchParams(Object.entries(params).filter(([, v]) => v != null && v !== ''));
      await api.windows.create({ url: api.runtime.getURL(`capture.html?${q}`), type: 'popup', width: 980, height: 860 });
    },

    /** storage.session entries whose keys start with `prefix`, as [key, text] pairs. */
    async sessionList(prefix) {
      if (!api.storage.session) return [];
      const all = await api.storage.session.get(null);
      return Object.entries(all)
        .filter(([k]) => k.startsWith(prefix))
        .map(([k, v]) => [k, typeof v === 'string' ? v : JSON.stringify(v)]);
    },

    /** Asks the capture window `id` to do something ('stop'). */
    async captureCommand(id, cmd) {
      try {
        await api.runtime.sendMessage({ smCaptureCmd: { id, cmd } });
      } catch {
        // Nothing answers (the windows only listen); that's fine.
      }
    },

    /** A query parameter of this page's URL ('' if missing). */
    locationParam(name) {
      return (globalThis.location && new URLSearchParams(location.search).get(name)) || '';
    },

    async hasPermission(name) {
      try {
        return await api.permissions.contains({ permissions: [name] });
      } catch {
        return false;
      }
    },

    async currentWindowId() {
      return (await api.windows.getCurrent()).id;
    },

    /** Opens a page in a new tab (fails for pages extensions may not open, like about:config). */
    async openUrl(url) {
      await api.tabs.create({ url, active: true });
    },

    // ---- user gestures ----
    // Some APIs only work while handling a user's click (Firefox: sidebarAction.open,
    // permissions.request). egui handles clicks a frame later, so the UI arms an action
    // while the pointer is over its button, and it runs when the pointer is released.

    /** Arms `name` ('sidebar', 'tabHide', 'capture:…') for the next pointer release; '' disarms. */
    setGestureAction(name) {
      gesture = name || '';
    },

    runGesture(name) {
      try {
        let p;
        if (name === 'sidebar') p = platform.openSidebar();
        else if (name === 'tabHide') p = api.permissions.request({ permissions: ['tabHide'] });
        // Capture window: picking a tab to capture, audio outputs, picture-in-picture.
        else if (name.startsWith('capture:') && globalThis.smCapture) p = globalThis.smCapture.gesture(name.slice(8));
        if (p && p.catch) p.catch((e) => console.warn('[session-manager]', name, e));
      } catch (e) {
        console.warn('[session-manager]', name, e);
      }
    },

    /** Opens the sidebar / side panel. Must run inside a user gesture. */
    openSidebar() {
      if (api.sidebarAction) return api.sidebarAction.open();
      if (api.sidePanel && pageWindowId != null) return api.sidePanel.open({ windowId: pageWindowId });
      return undefined;
    },

    /** Unloads tabs. Resolves to { discarded: ids, errors: messages }. */
    async discardTabs(ids) {
      const discarded = [];
      const errors = [];
      for (const id of ids) {
        try {
          // Chromium resolves to the discarded tab (whose id may change); Firefox to nothing.
          const t = await api.tabs.discard(id);
          discarded.push(t && t.id != null ? t.id : id);
        } catch (e) {
          errors.push(String(e && e.message ? e.message : e));
        }
      }
      return { discarded, errors };
    },

    /** Asks the media content script in every frame of a tab to "pause" or "resume". */
    async mediaCommand(tabId, cmd, audio) {
      try {
        await api.tabs.sendMessage(tabId, { smMediaCmd: cmd, audio: !!audio });
      } catch {
        // No content script in this tab (internal page, or opened before the install).
      }
    },

    // ---- stopped streams ----

    /** Asks the media content script in every frame of a tab to "stop" or "resume" streams. */
    async streamCommand(tabId, cmd) {
      try {
        await api.tabs.sendMessage(tabId, { smStreamCmd: cmd });
      } catch {
        // No content script in this tab.
      }
    },

    /**
     * Holds back the media data of these tabs, and lets that of the others through.
     * Chromium can't hold requests (without the debugger), so they are blocked: players see
     * errors, and recover when resumed (the content script reloads the page if not).
     */
    async setStreamHolds(tabIds) {
      const dnr = api.declarativeNetRequest;
      if (!dnr || !dnr.updateSessionRules) throw new Error('this browser cannot hold back requests');
      const removeRuleIds = (await dnr.getSessionRules()).map((r) => r.id).filter((id) => id === 1 || id === 2);
      const addRules = streamBlockRules(tabIds);
      try {
        await dnr.updateSessionRules({ removeRuleIds, addRules });
      } catch (e) {
        // Older Chromium: no response header conditions. URLs only.
        await dnr.updateSessionRules({ removeRuleIds, addRules: addRules.filter((r) => !r.condition.responseHeaders) });
      }
    },

    /** What the media content script needs to know (read from storage there). */
    async setStreamConfig(config) {
      await api.storage.local.set({ smStreamConfig: config });
    },

    // ---- cookies / site data ----
    async getAllCookies() {
      const stores = await api.cookies.getAllCookieStores();
      const out = [];
      for (const store of stores) {
        const query = { storeId: store.id };
        let cookies;
        try {
          // Include partitioned (CHIPS / first-party isolated) cookies where supported.
          cookies = await api.cookies.getAll({ ...query, partitionKey: {} });
        } catch {
          cookies = await api.cookies.getAll(query);
        }
        out.push(...cookies.map(cookieOut));
      }
      return out;
    },

    async removeCookie(c) {
      const details = { url: c.url, name: c.name };
      if (c.storeId) details.storeId = c.storeId;
      if (c.partitionKey) details.partitionKey = c.partitionKey;
      await api.cookies.remove(details);
    },

    /**
     * Clears the site data of open tabs from inside their pages (every frame), first
     * stopping them from saving any more when `lock` (they are reloaded right after).
     * Tabs that can't be scripted (browser pages, the add-on store) are counted, never thrown.
     */
    async clearPageData(tabIds, types, lock) {
      let cleared = 0;
      let failed = 0;
      let error = null;
      const one = async (tabId) => {
        const target = { tabId, allFrames: true };
        try {
          if (lock) await api.scripting.executeScript({ target, world: 'MAIN', injectImmediately: true, func: lockFrameData, args: [types] });
          await api.scripting.executeScript({ target, injectImmediately: true, func: clearFrameData, args: [types] });
          cleared++;
        } catch (e) {
          failed++;
          error ??= String(e && e.message ? e.message : e);
        }
      };
      // A few at a time: "all domains" can mean hundreds of tabs.
      for (let i = 0; i < tabIds.length; i += 8) await Promise.all(tabIds.slice(i, i + 8).map(one));
      return { cleared, failed, error };
    },

    /** hosts: string[] or null (= all sites). Returns warnings. Browser specific. */
    async removeSiteData(_hosts, _types) {
      throw new Error('removeSiteData not implemented for this browser');
    },

    // ---- storage ----
    async storageGet(key) {
      const r = await api.storage.local.get(key);
      return r[key] ?? null;
    },

    async storageSet(key, value) {
      await api.storage.local.set({ [key]: value });
    },

    onStateChanged(key, cb) {
      api.storage.onChanged.addListener((changes, area) => {
        if (area === 'local' && changes[key]) cb(changes[key].newValue ?? null);
      });
    },

    /** Several keys in one write (pages get them in one change event). */
    async storageSetMany(items) {
      if (Object.keys(items).length) await api.storage.local.set(items);
    },

    async storageRemove(keys) {
      if (keys && keys.length) await api.storage.local.remove(keys);
    },

    // ---- database (IndexedDB; see createDb) ----
    /** Throws if the database can't be opened (e.g. storage off for the profile). */
    async dbOpen() {
      await smDb.open();
    },
    dbLoad: () => smDb.load(),
    dbWrite: (header, puts, dels, clear, delSessions, snapPuts, snapDels) => smDb.write(header, puts, dels, clear, delSessions, snapPuts, snapDels),
    dbLoadSnapshots: (sessions) => smDb.loadSnapshots(sessions),
    dbLoadPartial: () => smDb.loadPartial(),
    dbLoadSessions: (sessions) => smDb.loadSessions(sessions),
    dbClear: () => smDb.clear(),
    dbReadState: (known) => smDb.readState(known),
    dbGetVectors: (session) => smDb.getVectors(session),
    dbPutVectors: (session, json) => smDb.putVectors(session, json),
    dbDeleteVectors: (sessions) => smDb.deleteVectors(sessions),

    // ---- AI integrations ----
    /** The title and visible text of a tab's page (top frame), at most maxChars. */
    async pageText(tabId, maxChars) {
      const [r] = await api.scripting.executeScript({
        target: { tabId },
        func: (max) => {
          const body = document.body;
          const text = body ? body.innerText || body.textContent || '' : '';
          return { title: document.title || '', text: text.replace(/\s+\n/g, '\n').slice(0, max) };
        },
        args: [Math.max(0, maxChars | 0)],
      });
      if (!r || !r.result) throw new Error('the page could not be read');
      return r.result;
    },

    /** An HTTP request (AI providers). Never throws: failures are { status: 0, body: message }. */
    async httpRequest(req, timeoutMs) {
      const ctl = new AbortController();
      const timer = setTimeout(() => ctl.abort(), timeoutMs || 60000);
      try {
        const r = await fetch(req.url, {
          method: req.method || 'POST',
          headers: req.headers || {},
          body: req.body || undefined,
          signal: ctl.signal,
          credentials: 'omit',
        });
        return { status: r.status, body: await r.text() };
      } catch (e) {
        return { status: 0, body: ctl.signal.aborted ? 'timed out' : String((e && e.message) || e) };
      } finally {
        clearTimeout(timer);
      }
    },

    // ---- sync hub (see src/sync.rs, hub/) ----
    /**
     * A request to the sync hub: { hub, code, method, name, body, etag }. The body is
     * compressed and encrypted here (AES-GCM, bound to its name), with a key only devices
     * with the sync code can make; the hub sees neither the code nor the key. Resolves to
     * { status, etag, body }; throws if the hub can't be reached or its data isn't ours.
     */
    async syncRequest(req) {
      const keys = await syncKeys(req.code);
      const headers = { Authorization: `Bearer ${keys.token}` };
      const aad = new TextEncoder().encode(req.name);
      let body;
      if (req.method === 'PUT') {
        headers[req.etag ? 'If-Match' : 'If-None-Match'] = req.etag || '*';
        const iv = crypto.getRandomValues(new Uint8Array(12));
        const plain = await throughStream(new TextEncoder().encode(req.body || ''), new CompressionStream('gzip'));
        const sealed = await crypto.subtle.encrypt({ name: 'AES-GCM', iv, additionalData: aad }, keys.key, plain);
        body = new Blob([new Uint8Array([SYNC_FORMAT, ...iv]), sealed]);
      } else if (req.etag) {
        headers['If-None-Match'] = req.etag;
      }
      const ctl = new AbortController();
      const timer = setTimeout(() => ctl.abort(), SYNC_TIMEOUT_MS);
      let r, bytes;
      try {
        r = await fetch(`${req.hub}/v1/${keys.vault}/${req.name}`, {
          method: req.method, headers, body, signal: ctl.signal, credentials: 'omit', cache: 'no-store', redirect: 'error',
        });
        bytes = new Uint8Array(await r.arrayBuffer());
      } catch (e) {
        throw new Error(`the sync hub can't be reached at ${req.hub} (${ctl.signal.aborted ? 'timed out' : (e && e.message) || e})`);
      } finally {
        clearTimeout(timer);
      }
      const out = { status: r.status, etag: r.headers.get('ETag') || '', body: '' };
      if (req.method !== 'GET' || r.status !== 200) {
        if (r.status >= 400) out.body = new TextDecoder().decode(bytes.slice(0, 200));
        return out;
      }
      if (bytes[0] !== SYNC_FORMAT) throw new Error('what answered is not a sync hub, or its data is from a newer version');
      try {
        const iv = bytes.slice(1, 13);
        const plain = await crypto.subtle.decrypt({ name: 'AES-GCM', iv, additionalData: aad }, keys.key, bytes.slice(13));
        out.body = new TextDecoder().decode(await throughStream(new Uint8Array(plain), new DecompressionStream('gzip')));
      } catch {
        throw new Error("the synced data can't be decrypted (damaged, or not written with this sync code)");
      }
      return out;
    },

    randomBytes: (n) => crypto.getRandomValues(new Uint8Array(n)),

    // ---- alarms ----
    async getAlarms() {
      return (await api.alarms.getAll()).map((a) => ({ name: a.name, periodInMinutes: a.periodInMinutes ?? null }));
    },

    async createAlarm(name, periodInMinutes) {
      await api.alarms.create(name, { periodInMinutes, delayInMinutes: periodInMinutes });
    },

    async clearAlarm(name) {
      await api.alarms.clear(name);
    },

    // ---- messaging ----
    async sendMessage(payload) {
      const r = await api.runtime.sendMessage({ smPayload: payload });
      if (!r) throw new Error('background did not answer');
      if (r.smError) throw new Error(r.smError);
      return r.smResponse;
    },

    /** Opens (or focuses) the manager page, optionally at a view (`manager.html#backup`). */
    async openManager(view) {
      const base = api.runtime.getURL('manager.html');
      const url = view ? `${base}#${view}` : base;
      const existing = (await api.tabs.query({})).find((t) => (t.url || '').startsWith(base));
      if (existing) {
        await api.tabs.update(existing.id, { url, active: true });
        await api.windows.update(existing.windowId, { focused: true });
      } else {
        await api.tabs.create({ url, active: true });
      }
    },

    // ---- files / clipboard (UI pages only) ----

    /** Shows a file picker; resolves to { name, text } or null if cancelled. */
    pickTextFile(accept) {
      return new Promise((resolve, reject) => {
        const input = document.createElement('input');
        input.type = 'file';
        if (accept) input.accept = accept;
        input.style.display = 'none';
        input.addEventListener('cancel', () => {
          input.remove();
          resolve(null);
        });
        input.addEventListener('change', async () => {
          const file = input.files && input.files[0];
          input.remove();
          if (!file) return resolve(null);
          try {
            resolve({ name: file.name, text: await file.text() });
          } catch (e) {
            reject(e);
          }
        });
        document.body.appendChild(input);
        input.click();
      });
    },

    /** Reads text from the clipboard (needs the clipboardRead permission). */
    async readClipboard() {
      return await navigator.clipboard.readText();
    },

    /** Saves text as a downloaded file. */
    downloadText(filename, text, mime) {
      saveBlob(filename, new Blob([text], { type: mime || 'text/plain' }));
    },

    /** Removes the toolbar badge (after the release notes were seen). */
    clearBadge() {
      api.action?.setBadgeText({ text: '' })?.catch?.(() => {});
    },

    /** Current location hash without '#' (used to open the manager at a view). */
    locationHash() {
      return (globalThis.location && location.hash.replace(/^#/, '')) || '';
    },

    sleep(ms) {
      return new Promise((resolve) => setTimeout(resolve, ms));
    },

    /**
     * Runs a job (see src/worker.rs) on the page's worker thread, starting it if needed.
     * Resolves to a string or a Uint8Array; rejects if the job didn't run (no worker here,
     * it failed to start or crashed), and then the caller runs it itself.
     */
    work(op, text, bytes) {
      return worker.run(op, text, bytes);
    },

    /** Whether the worker is up; starts it if it isn't (so later jobs can use it). */
    workerReady() {
      return worker.ready();
    },

    // ---- background only ----
    setEventHandler(fn) {
      // The background is ready: how long it took since its script started.
      startupMs ??= performance.now() - loadedAt;
      handler = fn;
      for (const { ev, resolve, reject } of queue.splice(0)) {
        Promise.resolve(fn(ev)).then(resolve, reject);
      }
    },

    /** The background's wasm memory (its size is reported to the performance tests). */
    setWasmMemory(memory) {
      wasmMemory = memory;
    },

    /** Must be called synchronously at background startup (top level). */
    installBackgroundListeners() {
      // Flag new release notes on the toolbar icon after an install or update.
      api.runtime.onInstalled?.addListener((details) => {
        if (details.reason !== 'install' && details.reason !== 'update') return;
        Promise.resolve(api.action?.setBadgeText({ text: 'NEW' }))
          .then(() => api.action?.setBadgeBackgroundColor({ color: '#7c6cf6' }))
          .catch(() => {});
      });
      const TRACKED = ['url', 'title', 'pinned', 'discarded', 'groupId'];
      const withGroup = (tab) => tabOutWithGroup(api, tab);
      api.runtime.onStartup?.addListener(() => fire({ type: 'browserStartup' }));
      api.tabs.onCreated.addListener((tab) => fireInOrder(async () => ({ type: 'tabCreated', tab: await withGroup(tab) })));
      api.tabs.onUpdated.addListener((_id, change, tab) => {
        if (!TRACKED.some((k) => k in change)) return;
        fireInOrder(async () => ({ type: 'tabUpdated', tab: await withGroup(tab), urlChanged: 'url' in change }));
      });
      api.tabs.onRemoved.addListener((tabId, info) =>
        fireInOrder(() => ({ type: 'tabRemoved', tabId, windowClosing: !!(info && info.isWindowClosing) })),
      );
      api.tabs.onActivated.addListener((info) => fireInOrder(() => ({ type: 'tabActivated', tabId: info.tabId })));
      // tabHide granted or revoked.
      api.permissions?.onAdded?.addListener(() => fire({ type: 'permissionsChanged' }));
      api.permissions?.onRemoved?.addListener(() => fire({ type: 'permissionsChanged' }));
      // Chrome: the keyboard shortcut for the side panel (a command counts as a user gesture).
      api.commands?.onCommand?.addListener((command, tab) => {
        if (command === 'open-sidebar' && api.sidePanel && tab) {
          api.sidePanel.open({ windowId: tab.windowId }).catch((e) => console.warn('[session-manager] side panel', e));
        } else if (command === 'open-inspector') {
          fire({ type: 'command', name: command, tabId: tab ? tab.id : null });
        }
      });
      if (api.tabs.onReplaced) {
        api.tabs.onReplaced.addListener((added, removed) => fireInOrder(() => ({ type: 'tabReplaced', added, removed })));
      }
      // A renamed native tab group: its tabs' group title changed.
      api.tabGroups?.onUpdated?.addListener((group) => {
        fireInOrder(async () => {
          const titles = new Map([[group.id, Promise.resolve(group.title || null)]]);
          for (const tab of await api.tabs.query({ groupId: group.id })) {
            fire({ type: 'tabUpdated', tab: await tabOutWithGroup(api, tab, titles), urlChanged: false });
          }
        });
      });
      api.cookies.onChanged.addListener((info) => {
        if (!info.removed) fire({ type: 'cookieSet', cookie: cookieOut(info.cookie) });
      });
      api.alarms.onAlarm.addListener((alarm) => fire({ type: 'alarm', name: alarm.name }));
      platform.installThrottle();
      // A docked inspector comes back when its page navigates or reloads.
      api.tabs.onUpdated.addListener((tabId, change) => {
        if (change.status !== 'complete') return;
        dockedTabs().then((list) => {
          if (list.includes(tabId)) platform.dockInspector(tabId).catch((e) => console.warn('[session-manager] dock', e));
        });
      });
      // A closed tab's inspector state, recording and throttle rules go with it.
      api.tabs.onRemoved.addListener(async (tabId) => {
        try {
          if ((await dockedTabs()).includes(tabId)) await setDocked(tabId, false);
          if ((await session('smRecording', {}))[tabId]) await setRecording(tabId, null);
          const rules = await session('smThrottleTabs', []);
          if (rules.some((r) => r.tab === tabId)) await api.storage.session.set({ smThrottleTabs: rules.filter((r) => r.tab !== tabId) });
          await api.storage.session?.remove(`smInspector:${tabId}`);
        } catch (e) {
          console.warn('[session-manager] tab cleanup', e);
        }
      });
      // A docked inspector's (Firefox) connection to its page, relayed.
      api.runtime.onConnect?.addListener((port) => {
        const m = /^sm-relay:(\d+)$/.exec(port.name || '');
        if (!m || (port.sender && port.sender.id !== api.runtime.id)) return;
        const page = api.tabs.connect(Number(m[1]), { name: 'sm-inspector', frameId: 0 });
        page.onMessage.addListener((msg) => port.postMessage(msg));
        page.onDisconnect.addListener(() => port.disconnect());
        port.onDisconnect.addListener(() => page.disconnect());
      });
      // Right-click on any frame of a page: open it in a new tab.
      const menus = api.menus ?? api.contextMenus;
      if (menus) {
        menus.removeAll(() => {
          menus.create({ id: 'sm-open-frame', title: 'Open frame in new tab', contexts: ['frame'] }, () => void api.runtime.lastError);
        });
        menus.onClicked.addListener((info, tab) => {
          if (info.menuItemId !== 'sm-open-frame' || !info.frameUrl) return;
          const props = { url: info.frameUrl, active: true };
          if (tab && tab.index >= 0) Object.assign(props, { index: tab.index + 1, windowId: tab.windowId });
          api.tabs.create(props).catch((e) => console.warn('[session-manager] open frame', e));
        });
      }
      api.runtime.onMessage.addListener((msg, sender, sendResponse) => {
        // Playback reported by the media content script (web/media.js).
        if (msg && msg.smMedia && sender && sender.tab) {
          const m = msg.smMedia;
          fireInOrder(() => ({
            type: 'mediaState',
            tabId: sender.tab.id,
            frameId: sender.frameId ?? 0,
            playing: !!m.playing,
            video: !!m.video,
            pip: !!m.pip,
            live: !!m.live,
          }));
          return false;
        }
        // The media content script about stopped streams (web/media.js).
        if (msg && typeof msg.smStream === 'string' && sender && sender.tab) {
          const what = msg.smStream;
          fireInOrder(() => ({ type: 'stream', tabId: sender.tab.id, frameId: sender.frameId ?? 0, what }));
          return false;
        }
        // A docked inspector (Firefox) asks the background to do what it can't.
        if (msg && msg.smProxy && sender && sender.id === api.runtime.id && PROXIED.includes(msg.smProxy.name)) {
          const { name, args } = msg.smProxy;
          Promise.resolve()
            .then(() => platform[name](...(args || [])))
            .then(
              (result) => sendResponse({ result: result ?? null }),
              (e) => sendResponse({ error: String(e && e.message ? e.message : e) }),
            );
          return true;
        }
        // A page starts loading in a tab (web/boot.js): dock its inspector right away.
        if (msg && msg.smBoot && sender && sender.tab && !sender.frameId) {
          dockedTabs().then((list) => {
            if (list.includes(sender.tab.id)) platform.dockInspector(sender.tab.id).catch(() => {});
          });
          return false;
        }
        // The performance tests read (and reset) the timings.
        if (msg && msg.smTimings && sender && sender.id === api.runtime.id) {
          sendResponse({
            startupMs,
            wasmBytes: wasmMemory ? wasmMemory.buffer.byteLength : null,
            timings: Object.fromEntries(timings),
          });
          if (msg.smTimings === 'reset') timings.clear();
          return false;
        }
        if (!msg || typeof msg.smPayload !== 'string') return false;
        emit({ type: 'message', payload: msg.smPayload }).then(
          (r) => sendResponse({ smResponse: r }),
          (e) => sendResponse({ smError: String(e && e.message ? e.message : e) }),
        );
        return true; // async response
      });
    },
  };

  Object.assign(platform, overrides);
  // Firefox gives an extension page framed in a web page (the docked inspector) only
  // content-script APIs: what needs more is done by the background, and the page
  // connection goes through it.
  if (!api.tabs) {
    for (const name of PROXIED) {
      platform[name] = async (...args) => {
        const r = await api.runtime.sendMessage({ smProxy: { name, args } });
        if (!r) throw new Error('the extension did not answer');
        if (r.error) throw new Error(r.error);
        return r.result;
      };
    }
    platform.inspectorConnect = (tabId, cb) => {
      const port = api.runtime.connect({ name: `sm-relay:${tabId}` });
      port.onMessage.addListener((msg) => cb(JSON.stringify(msg)));
      port.onDisconnect.addListener(() => cb(JSON.stringify({ disconnected: true })));
    };
  }
  globalThis.smPlatform = platform;
  if (globalThis.document && globalThis.addEventListener) {
    addEventListener(
      'pointerup',
      () => {
        if (gesture) platform.runGesture(gesture);
      },
      true,
    );
    api.windows?.getCurrent?.().then(
      (w) => (pageWindowId = w.id),
      () => {},
    );
  }
  return platform;
}
