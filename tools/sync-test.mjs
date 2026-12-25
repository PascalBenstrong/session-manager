// End-to-end test of sync: two extension backgrounds (the real wasm build, each in its own
// thread with its own mock browser) share their data through the real hub.
//
//   ./build.sh && cargo build -p session-manager-hub && node tools/sync-test.mjs
//
// SM_HUB points to another hub executable.
import { Worker, isMainThread, parentPort, workerData } from 'node:worker_threads';
import { readFileSync, readdirSync, rmSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import assert from 'node:assert/strict';
import { createMockBrowser } from './mock-browser.js';
import { createFakeIndexedDB } from './fake-indexeddb.js';
import { startHub } from './sync-hub.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

/** One browser: runs what the main thread asks. */
async function device() {
  const dist = join(root, 'dist', workerData.browser);
  const { api, tabs } = createMockBrowser();
  globalThis.browser = api;
  globalThis.chrome = api;
  globalThis.indexedDB = createFakeIndexedDB();
  await import(pathToFileURL(join(dist, 'platform.js')).href);
  const pf = globalThis.smPlatform;
  pf.installBackgroundListeners();
  const glue = await import(pathToFileURL(join(dist, 'pkg', 'session_manager.js')).href);
  await glue.default({ module_or_path: readFileSync(join(dist, 'pkg', 'session_manager_bg.wasm')) });
  await glue.start_background();
  const actions = {
    send: async (cmd) => JSON.parse(await pf.sendMessage(JSON.stringify(cmd))),
    open: async (url) => (await api.tabs.create({ url, title: url })).id,
    close: (id) => api.tabs.remove(id),
    tabs: () => [...tabs.values()].map((t) => t.url),
  };
  parentPort.on('message', async ({ id, name, arg }) => {
    try {
      parentPort.postMessage({ id, result: await actions[name](arg) });
    } catch (e) {
      parentPort.postMessage({ id, error: String(e) });
    }
  });
  parentPort.postMessage({ ready: true });
}

class Device {
  constructor(name, browser) {
    this.name = name;
    this.worker = new Worker(fileURLToPath(import.meta.url), { workerData: { browser } });
    this.waiting = new Map();
    this.next = 1;
    this.ready = new Promise((resolve, reject) => {
      this.worker.on('error', reject);
      this.worker.on('message', (m) => {
        if (m.ready) return resolve();
        const { ok, fail } = this.waiting.get(m.id);
        this.waiting.delete(m.id);
        if (m.error) fail(new Error(`${name}: ${m.error}`));
        else ok(m.result);
      });
    });
  }
  call(name, arg) {
    return new Promise((ok, fail) => {
      this.waiting.set(this.next, { ok, fail });
      this.worker.postMessage({ id: this.next++, name, arg });
    });
  }
  async send(cmd) {
    const r = await this.call('send', cmd);
    assert.ok(r.ok, `${this.name}: ${cmd.cmd} failed: ${r.error}`);
    return r;
  }
  async state() { return (await this.send({ cmd: 'GetState' })).state; }
  async sync() {
    // One started by a change of settings may be running.
    for (let i = 0; ; i++) {
      const r = await this.call('send', { cmd: 'SyncNow' });
      if (r.ok) return;
      if (r.error !== 'already syncing' || i > 100) throw new Error(`${this.name}: ${r.error}`);
      await sleep(50);
    }
  }
  async setup(sync) {
    const { settings } = await this.state();
    await this.send({ cmd: 'UpdateSettings', settings: { ...settings, sync: { ...settings.sync, enabled: true, device_name: this.name, ...sync } } });
  }
  async entry(url) {
    for (const s of (await this.state()).sessions) {
      const e = s.entries.find((e) => e.url === url);
      if (e) return { ...e, ref: { session: s.id, entry: e.id }, session: s.name };
    }
    return null;
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function main() {
  const hub = await startHub();
  const { folder, code: full } = hub;
  const devices = [];
  let passed = 0;
  const step = async (name, f) => { await f(); passed++; console.log(`ok - ${name}`); };
  try {
    const a = new Device('Laptop', 'firefox');
    const b = new Device('Desktop', 'chrome');
    devices.push(a, b);
    await Promise.all(devices.map((d) => d.ready));

    await step('mistakes in the setup are explained', async () => {
      await a.setup({ hub: hub.at, code: `${full.slice(0, -4)}0000` });
      const r = await a.call('send', { cmd: 'SyncNow' });
      assert.ok(!r.ok && /typo|already/.test(r.error), r.error);
    });

    let tab;
    await step('tabs, tags, workspaces and snapshots reach the other device', async () => {
      tab = await a.call('open', 'https://one.example.com/');
      await a.call('open', 'https://two.example.com/');
      await b.call('open', 'https://only-b.example.com/');
      await a.send({ cmd: 'SaveWorkspace', workspace: { id: 0, name: 'Work', icon: '💼', color: 'Red', auto_add: true, rules: [] } });
      const ws = (await a.state()).workspaces[0].id;
      const one = await a.entry('https://one.example.com/');
      await a.send({ cmd: 'TagEntries', entries: [one.ref], tag: 'été ✨', add: true });
      await a.send({ cmd: 'AssignWorkspace', entries: [one.ref], workspace: ws });
      await a.send({ cmd: 'CreateSnapshot', session: one.ref.session, name: 'v1' });
      await a.setup({ hub: hub.at, code: full });
      await a.sync();
      await b.setup({ hub: `http://${hub.at}/`, code: full.toLowerCase() });
      await b.sync();
      await a.sync();
      const got = await b.entry('https://one.example.com/');
      assert.deepEqual(got.tags, ['été ✨']);
      assert.equal(got.tab_id, null, 'a saved tab, not an open one');
      const st = await b.state();
      assert.equal(st.workspaces.find((w) => w.id === got.workspace)?.name, 'Work');
      assert.ok(await a.entry('https://only-b.example.com/'));
      assert.deepEqual(await b.call('tabs'), ['https://only-b.example.com/'], 'no browser tab was opened');
      const { snapshots } = await b.send({ cmd: 'GetSnapshots', session: got.ref.session });
      assert.equal(snapshots.length, 1);
      assert.equal(snapshots[0].entries.length, 2);
      assert.deepEqual(st.sync_status.devices, ['Desktop', 'Laptop']);
    });

    await step('closing and moving tabs, and a session made there', async () => {
      await a.call('close', tab);
      await sleep(300);
      await b.send({ cmd: 'CreateSession', name: 'Reading', make_active: false });
      const reading = (await b.state()).sessions.find((s) => s.name === 'Reading').id;
      await b.send({ cmd: 'MoveEntries', entries: [(await b.entry('https://two.example.com/')).ref], target: reading });
      await a.sync();
      await b.sync();
      await a.sync();
      assert.equal(await b.entry('https://one.example.com/'), null);
      const two = await a.entry('https://two.example.com/');
      assert.equal(two.session, 'Reading');
      assert.notEqual(two.tab_id, null, 'still open here');
    });

    await step('both write at once: neither loses', async () => {
      for (let i = 0; i < 4; i++) {
        await Promise.all([a.call('open', `https://a${i}.example.com/`), b.call('open', `https://b${i}.example.com/`)]);
        await Promise.all([a.sync(), b.sync()]);
      }
      await a.sync();
      await b.sync();
      for (let i = 0; i < 4; i++) {
        assert.ok(await b.entry(`https://a${i}.example.com/`), `a${i}`);
        assert.ok(await a.entry(`https://b${i}.example.com/`), `b${i}`);
      }
    });

    await step('nothing changed: nothing is written', async () => {
      const files = () => readdirSync(folder).flatMap((v) => readdirSync(join(folder, v)).map((f) => readFileSync(join(folder, v, f)).toString('base64')));
      const before = files();
      await a.sync();
      await b.sync();
      assert.deepEqual(files(), before);
    });

    await step('the hub holds nothing readable', async () => {
      const vaults = readdirSync(folder);
      assert.equal(vaults.length, 1);
      for (const f of readdirSync(join(folder, vaults[0]))) {
        const data = readFileSync(join(folder, vaults[0], f), 'latin1');
        assert.ok(!/example|Laptop|Work|0123456789AB/.test(data), f);
      }
    });

    await step('the hub goes away and comes back, then loses its data', async () => {
      await hub.stop();
      await a.call('open', 'https://offline.example.com/');
      const r = await a.call('send', { cmd: 'SyncNow' });
      assert.ok(!r.ok && /can't be reached/.test(r.error), r.error);
      assert.match((await a.state()).sync_status.error, /can't be reached/);
      await hub.start();
      await a.sync();
      await b.sync();
      assert.equal((await a.state()).sync_status.error, '');
      assert.ok(await b.entry('https://offline.example.com/'));
      const count = async (d) => (await d.state()).sessions.reduce((n, s) => n + s.entries.length, 0);
      const before = [await count(a), await count(b)];
      await hub.stop();
      for (const v of readdirSync(folder)) rmSync(join(folder, v), { recursive: true });
      await hub.start();
      await b.sync();
      await a.sync();
      await b.sync();
      assert.deepEqual([await count(a), await count(b)], before);
    });

    await step('tabs to restore are sent by hand, and opened there', async () => {
      const session = (d) => d.state().then((s) => s.active_session);
      assert.deepEqual((await b.state()).sent_tabs, []);
      // Sent twice: the second replaces the first, on the hub too.
      const objects = () => readdirSync(folder).flatMap((v) => readdirSync(join(folder, v))).filter((f) => f.startsWith('s-r'));
      await a.send({ cmd: 'SendRestoreTabs', session: await session(a) });
      const open = await a.call('tabs');
      const r = await a.send({ cmd: 'SendRestoreTabs', session: await session(a) });
      assert.match(r.info, /^Sent \d+ tab/);
      assert.equal(objects().length, 1);
      await b.sync();
      const [set, ...more] = (await b.state()).sent_tabs;
      assert.equal(more.length, 0);
      assert.equal(set.from, 'Laptop');
      const before = await b.call('tabs');
      await b.send({ cmd: 'OpenSentTabs', id: set.id, discarded: null });
      const after = await b.call('tabs');
      // two.example.com is open on A in another session (Reading): not in this set.
      const wanted = open.filter((u) => u !== 'https://two.example.com/');
      assert.equal(set.tabs, wanted.length);
      assert.deepEqual([...after].sort(), [...new Set([...before, ...wanted])].sort());
      const again = await b.send({ cmd: 'OpenSentTabs', id: set.id, discarded: true });
      assert.match(again.info, /already open/);
      await b.send({ cmd: 'RemoveSentTabs', id: set.id });
      await a.sync();
      assert.deepEqual((await a.state()).sent_tabs, []);
      assert.equal(objects().length, 0);
    });

    await step('a change is sent by itself', async () => {
      await a.call('open', 'https://auto.example.com/');
      for (let i = 0; i < 60; i++) {
        await sleep(500);
        await b.sync();
        if (await b.entry('https://auto.example.com/')) return;
      }
      assert.fail('not sent within 30 s');
    });
    console.log(`\n${passed} sync checks passed`);
  } finally {
    await Promise.all(devices.map((d) => d.worker.terminate()));
    await hub.remove();
  }
}

if (isMainThread) await main();
else await device();
