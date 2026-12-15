// with-lsf.mjs: starts lsf from the desk's pin (as scripts/lsf-kit.mjs does: admin part only, an empty shop), runs one
// command with every `{lsf}` in its arguments replaced by lsf's URL, stops lsf, and exits with the command's status.
// The sandbox gives each command its own network, so lsf and the command it serves must run in one command.
//
//   node scripts/with-lsf.mjs target/release/flowcal compare fixtures/fbe.scenario.json --store fixture --store lsf:{lsf}
//   node scripts/with-lsf.mjs target/release/flowcal scenario fixtures/fbe.scenario.json --store lsf:{lsf}

import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { cpSync, mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir, homedir } from 'node:os';
import { join } from 'node:path';

const argv = process.argv.slice(2);
if (argv.length === 0) {
  console.error('usage: node scripts/with-lsf.mjs <command> [args, {lsf} = the URL]');
  process.exit(2);
}

function lsfPath() {
  if (process.env.LSF) return process.env.LSF;
  const script = join(homedir(), '.local', 'share', 'warden', 'main', 'scripts', 'desk', 'lsf.mjs');
  try {
    return execFileSync(process.execPath, [script, 'path'], { encoding: 'utf8' }).trim();
  } catch (e) {
    console.error(`with-lsf: set LSF to your lsf binary (install it from https://github.com/0xtlt/local-storefront); no maintainers' pin on this machine (${script} path): ${e.stderr || e.message}`);
    process.exit(2);
  }
}

const dir = mkdtempSync(join(tmpdir(), 'flowcal-lsf-'));
const app = join(dir, 'app');
const data = join(dir, 'data');
mkdirSync(app);
mkdirSync(data);
writeFileSync(join(app, 'shopify.app.toml'), [
  'client_id = "flowcal-local"',
  'name = "flowcal"',
  'application_url = "http://127.0.0.1:9"',
  '[access_scopes]',
  'scopes = "write_customers,write_orders,write_products,write_draft_orders,write_inventory,write_fulfillments,write_companies,write_merchant_managed_fulfillment_orders,write_order_edits,read_locations,read_content,write_discounts,read_assigned_fulfillment_orders,write_metaobjects,write_metaobject_definitions,read_reports,write_publications"',
  '',
].join('\n'));
// FLOWCAL_LSF_DATA: a store data directory to start from (lsf's format, `lsf docs`), copied; else an empty shop.
if (process.env.FLOWCAL_LSF_DATA) cpSync(process.env.FLOWCAL_LSF_DATA, data, { recursive: true });
else writeFileSync(join(data, 'store.json'), JSON.stringify({ shop: { name: 'Flowcal', currency: 'EUR' } }, null, 2) + '\n');

const port = 9400 + Math.floor(Math.random() * 500);
const url = `http://127.0.0.1:${port}`;
const exe = lsfPath();
const lsf = spawn(exe, ['serve', '--app', app, '--data', data, '--only', 'admin', '--port', String(port), '--quiet', '--static', '--admin-throttle', 'off'], { stdio: ['ignore', 'ignore', 'pipe'] });
let log = '';
lsf.stderr.on('data', (d) => { log += d; });

let ready = false;
for (let i = 0; i < 100 && !ready; i++) {
  try { ready = (await fetch(`${url}/__lsf/status`)).ok; } catch { await new Promise((r) => setTimeout(r, 100)); }
}
if (!ready) {
  lsf.kill();
  console.error(`with-lsf: lsf did not start at ${url}\n${log}`);
  process.exit(2);
}
const [cmd, ...args] = argv.map((a) => a.replaceAll('{lsf}', url));
const r = spawnSync(cmd, args, { stdio: 'inherit' });
lsf.kill();
rmSync(dir, { recursive: true, force: true });
process.exit(r.status ?? 1);
