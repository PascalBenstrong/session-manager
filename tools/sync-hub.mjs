// Runs the real sync hub for tests: on this computer only, with a folder of its own.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const CODE = '0123-4567-89AB-CDEF-GHJK-MNPQ-RSTV-WXYZ';

/** { at: "127.0.0.1:port", code: a sync code, folder, start (again, same port), stop, remove }. */
export async function startHub() {
  const hub = { at: '127.0.0.1:0', code: `${CODE}-${checkOf(CODE)}`, folder: mkdtempSync(join(tmpdir(), 'sm-sync-test-')) };
  let child = null;
  hub.start = async () => {
    child = spawn(hubPath(), ['--listen', hub.at, '--data', hub.folder], { stdio: ['ignore', 'pipe', 'inherit'] });
    hub.at = await new Promise((resolve, reject) => {
      let out = '';
      child.once('error', reject);
      child.once('exit', (c) => reject(new Error(`the hub stopped (${c}): ${out}`)));
      child.stdout.on('data', (d) => {
        out += d;
        const m = out.match(/listening on (\S+)/);
        if (m) resolve(m[1]);
      });
    });
  };
  hub.stop = async () => {
    const p = child;
    child = null;
    if (!p || p.exitCode !== null) return;
    await new Promise((r) => { p.once('exit', r); p.kill(); });
  };
  hub.remove = async () => {
    await hub.stop();
    rmSync(hub.folder, { recursive: true, force: true });
  };
  await hub.start();
  return hub;
}

/** The hub: SM_HUB, or cargo's debug build. */
function hubPath() {
  if (process.env.SM_HUB) return process.env.SM_HUB;
  const meta = JSON.parse(execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], { cwd: dirname(fileURLToPath(import.meta.url)), encoding: 'utf8' }));
  const path = join(meta.target_directory, 'debug', `session-manager-hub${process.platform === 'win32' ? '.exe' : ''}`);
  if (!existsSync(path)) throw new Error('build the hub first: cargo build -p session-manager-hub');
  return path;
}

/** The check characters of a sync code (as in src/sync.rs). */
function checkOf(code) {
  const abc = '0123456789ABCDEFGHJKMNPQRSTVWXYZ';
  let h = 0xcbf29ce484222325n;
  for (const c of code.replaceAll('-', '')) h = BigInt.asUintN(64, (h ^ BigInt(c.charCodeAt(0))) * 0x100000001b3n);
  return [0n, 5n, 10n, 15n].map((s) => abc[Number((h >> s) & 31n)]).join('');
}
