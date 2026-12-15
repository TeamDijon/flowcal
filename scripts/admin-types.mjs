// admin-types.mjs: pins the Admin schema's object types for `flowcal validate`'s field-path check.
// Starts lsf from the desk's pin (as lsf-kit does), introspects its Admin API, and writes
// crates/flowcal/catalog/admin-types.json: { readFrom, types: { <Type>: { <field>: <base type> } } }, the object and
// interface types reachable from the catalogue's return types (triggers and Get data) within DEPTH hops.
// Deprecated fields are kept: Flow still offers them (customer.email), so they are not a missing field.
//
//   node scripts/admin-types.mjs            # rewrite the file
//   node scripts/admin-types.mjs --check    # exit 1 if lsf's schema no longer gives the same file

import { spawn, execFileSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir, homedir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OUT = join(ROOT, 'crates', 'flowcal', 'catalog', 'admin-types.json');
const DEPTH = 4;

const exe = process.env.LSF || execFileSync(process.execPath, [join(homedir(), '.local', 'share', 'warden', 'main', 'scripts', 'desk', 'lsf.mjs'), 'path'], { encoding: 'utf8' }).trim();
const version = execFileSync(exe, ['--version'], { encoding: 'utf8' }).trim();
const dir = mkdtempSync(join(tmpdir(), 'flowcal-types-'));
mkdirSync(join(dir, 'app'));
mkdirSync(join(dir, 'data'));
writeFileSync(join(dir, 'app', 'shopify.app.toml'), 'client_id = "flowcal-local"\nname = "flowcal"\napplication_url = "http://127.0.0.1:9"\n[access_scopes]\nscopes = "read_customers"\n');
const port = 9900 + Math.floor(Math.random() * 90);
const url = `http://127.0.0.1:${port}`;
const lsf = spawn(exe, ['serve', '--app', join(dir, 'app'), '--data', join(dir, 'data'), '--only', 'admin', '--port', String(port), '--quiet', '--static', '--admin-throttle', 'off'], { stdio: 'ignore' });
try {
  let ready = false;
  for (let i = 0; i < 100 && !ready; i++) {
    try { ready = (await fetch(`${url}/__lsf/status`)).ok; } catch { await new Promise((r) => setTimeout(r, 100)); }
  }
  if (!ready) throw new Error(`lsf did not start at ${url}`);
  const admin = await (await fetch(`${url}/__lsf/admin`)).json();
  const shop = admin.shops.find((s) => s.shop === admin.defaultShop) || admin.shops[0];
  const q = '{ __schema { types { name kind fields(includeDeprecated: true) { name type { name kind ofType { name kind ofType { name kind ofType { name kind } } } } } } } }';
  const r = await (await fetch(`${url}/admin/api/2026-10/graphql.json`, { method: 'POST', headers: { 'content-type': 'application/json', 'X-Shopify-Access-Token': shop.token }, body: JSON.stringify({ query: q }) })).json();
  const all = new Map(r.data.__schema.types.filter((t) => (t.kind === 'OBJECT' || t.kind === 'INTERFACE') && !t.name.startsWith('__')).map((t) => [t.name, t]));
  const base = (t) => { while (t.ofType) t = t.ofType; return t.name; };
  // Roots: every type a catalogue task returns.
  const cat = JSON.parse(readFileSync(join(ROOT, 'crates', 'flowcal', 'catalog', 'tasks.json'), 'utf8'));
  let frontier = [...new Set(cat.tasks.flatMap((t) => (t.returnFields || []).map((f) => f.type.replace(/[[\]!]/g, ''))).filter((n) => all.has(n)))];
  const types = {};
  for (let d = 0; d <= DEPTH && frontier.length; d++) {
    const next = [];
    for (const name of frontier) {
      if (types[name]) continue;
      const t = all.get(name);
      types[name] = Object.fromEntries((t.fields || []).map((f) => [f.name, base(f.type)]));
      for (const b of Object.values(types[name])) if (all.has(b) && !types[b]) next.push(b);
    }
    frontier = [...new Set(next)];
  }
  const sorted = Object.fromEntries(Object.keys(types).sort().map((k) => [k, types[k]]));
  const text = JSON.stringify({ readFrom: `${version}, Admin 2026-10 introspection, deprecated fields kept, depth ${DEPTH} from the catalogue's return types`, types: sorted }) + '\n';
  if (process.argv.includes('--check')) {
    const same = readFileSync(OUT, 'utf8') === text;
    console.log(same ? 'admin-types: up to date' : 'admin-types: differs from lsf\'s schema (run node scripts/admin-types.mjs)');
    process.exitCode = same ? 0 : 1;
  } else {
    writeFileSync(OUT, text);
    console.log(`admin-types: ${Object.keys(sorted).length} types, ${text.length} bytes`);
  }
} finally {
  lsf.kill();
  rmSync(dir, { recursive: true, force: true });
}
