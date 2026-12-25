// Sync between two real browsers through the real hub: their own fetch, encryption and
// permissions, which tools/sync-test.mjs (mock browsers) can't check.
//
//   ./build.sh && cargo build -p session-manager-hub && node tools/sync-real-test.mjs [edge firefox]
//
// Throwaway profiles; SM_HEADLESS=1 as in the other real-browser tests, SM_HUB as in sync-test.
import assert from 'node:assert/strict';
import { launch, until } from './real-browser.mjs';
import { startHub } from './sync-hub.mjs';

const which = process.argv.length > 2 ? process.argv.slice(2) : ['edge', 'firefox'];
const hub = await startHub();
const launched = await Promise.allSettled(which.map((w, i) => launch(w, { port: 9340 + i })));
try {
  for (const l of launched) if (l.status === 'rejected') throw l.reason;
  const devices = launched.map(({ value: browser }, i) => {
    const page = browser.page();
    const send = async (cmd) => JSON.parse(await page(`smPlatform.sendMessage(${JSON.stringify(JSON.stringify(cmd))})`));
    const ok = async (cmd) => {
      const r = await send(cmd);
      assert.ok(r.ok, `${which[i]}: ${cmd.cmd}: ${r.error}`);
      return r;
    };
    const state = async () => (await ok({ cmd: 'GetState' })).state;
    return {
      name: which[i], ok, state,
      sync: () => until(`${which[i]} to sync`, async () => {
        const r = await send({ cmd: 'SyncNow' });
        if (!r.ok && r.error !== 'already syncing') throw new Error(r.error);
        return r.ok;
      }),
      urls: async () => (await state()).sessions.flatMap((s) => s.entries.map((e) => e.url)),
    };
  });
  for (const d of devices) {
    const { settings, active_session } = await d.state();
    await d.ok({ cmd: 'ImportUrls', urls: [`https://from-${d.name}.example/`], target: { Session: active_session }, open: false });
    const sync = { ...settings.sync, enabled: true, hub: hub.at, code: hub.code, device_name: d.name };
    await d.ok({ cmd: 'UpdateSettings', settings: { ...settings, sync } });
    await d.sync();
  }
  for (const d of devices) await d.sync();
  for (const d of devices) {
    const urls = await d.urls();
    for (const o of devices) assert.ok(urls.includes(`https://from-${o.name}.example/`), `${d.name} has ${o.name}'s tab: ${urls}`);
    console.log(`ok - ${d.name} has every device's tabs`);
  }
} catch (e) {
  console.log(`FAIL - ${e.stack || e}`);
  process.exitCode = 1;
} finally {
  await Promise.all(launched.map((l) => l.value?.close()));
  await hub.remove();
}
process.exit();
