// lsf-kit.mjs: the conformance kit played on LsfStore. Starts lsf from the desk's pin (box-infra's
// scripts/desk/lsf.mjs `path`, checksum-verified by it; $LSF overrides), with the admin part only, an app that asks for
// the customer and order scopes and an empty shop, then runs scripts/conformance.mjs against
// `target/release/flowcal conform --store lsf:<url>`. Each store case is seeded into lsf's default shop after a reset.
//
//   node scripts/lsf-kit.mjs [conformance options, e.g. --only oracle --verbose]
//
// Exit status: the runner's. lsf is stopped at the end.

import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir, homedir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

function lsfPath() {
  if (process.env.LSF) return process.env.LSF;
  const script = join(homedir(), '.local', 'share', 'warden', 'main', 'scripts', 'desk', 'lsf.mjs');
  try {
    return execFileSync(process.execPath, [script, 'path'], { encoding: 'utf8' }).trim();
  } catch (e) {
    console.error(`lsf-kit: set LSF to your lsf binary (install it from https://github.com/0xtlt/local-storefront); no maintainers' pin on this machine (${script} path): ${e.stderr || e.message}`);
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
  'scopes = "write_customers,write_orders,write_products,write_draft_orders,write_inventory,write_fulfillments,write_companies,write_merchant_managed_fulfillment_orders,write_order_edits,read_locations,read_content,read_cash_tracking,write_discounts,read_assigned_fulfillment_orders,write_gift_cards,write_markets,write_own_subscription_contracts,write_metaobjects,write_metaobject_definitions,read_reports,write_publications,write_online_store_navigation,write_returns"',
  '',
].join('\n'));
writeFileSync(join(data, 'store.json'), JSON.stringify({ shop: { name: 'Flowcal Kit', currency: 'USD' } }, null, 2) + '\n');

const port = 9400 + Math.floor(Math.random() * 500);
const url = `http://127.0.0.1:${port}`;
const exe = lsfPath();
const version = execFileSync(exe, ['--version'], { encoding: 'utf8' }).trim();
const lsf = spawn(exe, ['serve', '--app', app, '--data', data, '--only', 'admin', '--port', String(port), '--quiet', '--static', '--admin-throttle', 'off'], { stdio: ['ignore', 'ignore', 'pipe'] });
let log = '';
lsf.stderr.on('data', (d) => { log += d; });

let ready = false;
for (let i = 0; i < 100 && !ready; i++) {
  try { ready = (await fetch(`${url}/__lsf/status`)).ok; } catch { await new Promise((r) => setTimeout(r, 100)); }
}
if (!ready) {
  lsf.kill();
  console.error(`lsf-kit: lsf did not start at ${url}\n${log}`);
  process.exit(2);
}
console.log(`lsf-kit: ${version} (${exe}) at ${url}`);
const r = spawnSync(process.execPath, [join(ROOT, 'scripts', 'conformance.mjs'), ...process.argv.slice(2), '--', join(ROOT, 'target', 'release', 'flowcal'), 'conform', '--store', `lsf:${url}`], { stdio: 'inherit' });
lsf.kill();
rmSync(dir, { recursive: true, force: true });
process.exit(r.status ?? 1);
