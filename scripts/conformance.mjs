#!/usr/bin/env node
// The conformance runner (fixtures/conformance/README.md): plays every case of fixtures/conformance/*.json against an
// implementation and judges its answers. Language-neutral: the implementation is a command that reads one request
// (JSON) on stdin and writes one result (JSON) on stdout; this file imports nothing from src/.
//
//   node scripts/conformance.mjs [--only tag,...] [--skip tag,...] [--case id] [--allow-unsupported] [--verbose] [-- <command...>]
//
// The default command is the Rust binary, `target/release/flowcal conform` (build it first: cargo build --release).
// Node 0.1 (`node src/cli.js conform`) was the first implementation to pass it; it was removed at R4.
// Exit 0 when every selected case passes (and, with --allow-unsupported, when the rest answered "unsupported").
import { readFileSync, readdirSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const DIR = join(ROOT, 'fixtures', 'conformance');

const argv = process.argv.slice(2);
const dash = argv.indexOf('--');
const opts = dash < 0 ? argv : argv.slice(0, dash);
const command = dash < 0 ? [join(ROOT, 'target', 'release', 'flowcal'), 'conform'] : argv.slice(dash + 1);
const flag = (name) => opts.includes(name);
const value = (name) => { const i = opts.indexOf(name); return i < 0 ? null : opts[i + 1]; };
const only = value('--only')?.split(',') ?? null;
const skip = value('--skip')?.split(',') ?? null;
const oneCase = value('--case');

// --- inlining, paths from the repository root: {"$file": path} -> the file's text; {"$json": path} -> its JSON;
// either with "at": a path into the JSON (for $file, that part as JSON text). {"$scenario": path} -> the scenario's
// JSON with its `workflows` (paths from the scenario's folder) replaced by the workflows' texts.
function inline(v) {
  if (Array.isArray(v)) return v.map(inline);
  if (v && typeof v === 'object') {
    const read = (p) => readFileSync(join(ROOT, p), 'utf8');
    if (typeof v.$file === 'string') return v.at ? JSON.stringify(at(JSON.parse(read(v.$file)), v.at)) : read(v.$file);
    if (typeof v.$json === 'string') return at(JSON.parse(read(v.$json)), v.at);
    if (typeof v.$scenario === 'string') {
      const sc = JSON.parse(read(v.$scenario));
      return { ...sc, workflows: sc.workflows.map((w) => read(join(dirname(v.$scenario), w))) };
    }
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, inline(x)]));
  }
  return v;
}

// --- paths into a result: segments split on "/": a key, an index, "?k=v" (the first item whose k is v), "*k=v"
// (every such item, a list), "#" (the length). As in a JSON pointer, "~1" stands for "/" and "~0" for "~" inside a
// segment. Unknown -> undefined.
export function at(obj, path) {
  if (!path) return obj;
  let v = obj;
  for (const seg of path.split('/').map((s) => s.replaceAll('~1', '/').replaceAll('~0', '~'))) {
    if (v === undefined || v === null) return undefined;
    if (seg === '#') { v = Array.isArray(v) || typeof v === 'string' ? v.length : undefined; continue; }
    const m = /^([?*])([^=]+)=(.*)$/.exec(seg);
    if (m) {
      if (!Array.isArray(v)) return undefined;
      const hit = (x) => x && String(x[m[2]]) === m[3];
      v = m[1] === '?' ? v.find(hit) : v.filter(hit);
      continue;
    }
    v = v[seg];
  }
  return v;
}

// --- equality. `canon` sorts keys; with `parseStrings`, a string holding a JSON object or list counts as that value
// (the store serves step-run input/output as JSON text). `unordered` sorts lists.
function canon(v, { parseStrings = false, unordered = false } = {}) {
  const c = (x) => canon(x, { parseStrings, unordered });
  if (typeof v === 'string' && parseStrings) {
    try { const p = JSON.parse(v); if (p !== null && typeof p === 'object') return c(p); } catch { /* a plain string */ }
    return v;
  }
  if (Array.isArray(v)) { const l = v.map(c); return unordered ? l.sort((a, b) => (JSON.stringify(a) < JSON.stringify(b) ? -1 : 1)) : l; }
  if (v && typeof v === 'object') return Object.fromEntries(Object.keys(v).sort().map((k) => [k, c(v[k])]));
  return v ?? null;
}
const same = (a, b, o) => JSON.stringify(canon(a, o)) === JSON.stringify(canon(b, o));

// --- the trace check: pairs executions by step id and iterationTrail ("[]" when absent), compares the named fields.
// The store's AutomationRunData {state, value} counts as `value` when state is "available", else null.
const STATUS = { SUCCESS: 'SUCCEEDED', COMPLETED: 'SUCCEEDED', ERROR: 'FAILED' };
const runData = (v) => (v && typeof v === 'object' && !Array.isArray(v) && 'state' in v && 'value' in v ? (v.state === 'available' ? v.value : null) : v);
function checkTrace(got, want, fields) {
  const key = (e) => `${e.stepId}@${e.iterationTrail ?? '[]'}`;
  const index = (l) => { const m = new Map(); for (const e of l ?? []) { const k = key(e); if (m.has(k)) return { dup: k }; m.set(k, e); } return { m }; };
  const G = index(got); const W = index(want);
  if (G.dup || W.dup) return { problems: [`two executions share ${G.dup ?? W.dup}`], matches: 0 };
  const problems = []; let matches = 0;
  for (const k of new Set([...G.m.keys(), ...W.m.keys()])) {
    const a = G.m.get(k); const b = W.m.get(k);
    if (!a || !b) { problems.push(`${k}: ${a ? 'not expected' : 'missing'}`); continue; }
    for (const f of fields) {
      const x = f === 'status' ? STATUS[a.status] ?? a.status : runData(a[f]);
      const y = f === 'status' ? STATUS[b.status] ?? b.status : runData(b[f]);
      if (same(x, y, { parseStrings: true })) matches++;
      else problems.push(`${k}.${f}: got ${JSON.stringify(x)}, expected ${JSON.stringify(y)}`);
    }
  }
  return { problems, matches };
}

// --- judging one result against a case's `expect`
function judge(result, expect) {
  const problems = [];
  if (result?.error) {
    if (result.error.kind === 'unsupported') return { unsupported: true, problems: [result.error.message] };
    // A crash, a non-JSON answer or an unknown kind never stands for the error a case expects.
    if (!expect.error || !['error', 'not_covered'].includes(result.error.kind)) return { problems: [`error ${result.error.kind}: ${result.error.message}`] };
    if (expect.error.kind && expect.error.kind !== result.error.kind) problems.push(`error kind ${result.error.kind}, expected ${expect.error.kind}`);
    for (const s of [].concat(expect.error.includes ?? [])) if (!String(result.error.message).includes(s)) problems.push(`error message lacks "${s}": ${result.error.message}`);
    return { problems };
  }
  if (expect.error) return { problems: [`expected an error (${expect.error.kind ?? 'any'}), got a result`] };
  for (const e of expect.equals ?? []) {
    const got = at(result, e.at);
    if ('includes' in e) {
      if (typeof got !== 'string' || !got.includes(e.includes)) problems.push(`${e.at}: got ${JSON.stringify(got)}, expected it to include "${e.includes}"`);
    } else if (!same(got, e.value, { unordered: e.unordered })) problems.push(`${e.at}: got ${JSON.stringify(got)}, expected ${JSON.stringify(e.value)}`);
  }
  for (const t of [].concat(expect.trace ?? [])) {
    const want = t.select ? at(t.expected, t.select) : t.expected;
    const r = checkTrace(at(result, t.at ?? 'trace'), want, t.fields ?? ['status', 'input', 'output', 'logs']);
    problems.push(...r.problems.map((p) => `${t.at ?? 'trace'} ${p}`));
    if (t.matches !== undefined && r.matches !== t.matches) problems.push(`${t.at ?? 'trace'}: ${r.matches} fields match, expected ${t.matches}`);
  }
  return { problems };
}

function call(request) {
  const p = spawnSync(command[0], command.slice(1), { input: JSON.stringify(request), encoding: 'utf8', maxBuffer: 64 << 20 });
  if (p.error) return { error: { kind: 'runner', message: p.error.message } };
  try { return JSON.parse(p.stdout); } catch { return { error: { kind: 'runner', message: `exit ${p.status}, not JSON: ${(p.stdout || p.stderr).slice(0, 300)}` } }; }
}

const tally = { pass: 0, fail: 0, unsupported: 0 };
// A case tagged lsf-only needs a mutation the fixture store does not model: it runs only on lsf (--store).
const onLsf = command.includes('--store');
let lsfOnly = 0;
const failures = [];
for (const file of readdirSync(DIR).filter((f) => f.endsWith('.json')).sort()) {
  const doc = JSON.parse(readFileSync(join(DIR, file), 'utf8'));
  for (const c of doc.cases) {
    const tags = [...(doc.tags ?? []), ...(c.tags ?? [])];
    if (only && !only.some((t) => tags.includes(t))) continue;
    if (skip && skip.some((t) => tags.includes(t))) continue;
    if (oneCase && c.id !== oneCase) continue;
    if (!onLsf && tags.includes('lsf-only')) { lsfOnly++; continue; }
    // fixture-only: the fixture store's own evaluator (a segment or ShopifyQL clause it does not cover); lsf answers
    // such a query itself.
    if (onLsf && tags.includes('fixture-only')) { lsfOnly++; continue; }
    const verdict = judge(call(inline({ kind: c.kind ?? doc.kind, ...c.request })), inline(c.expect));
    const name = `${file.replace(/\.json$/, '')}/${c.id}`;
    if (verdict.unsupported) { tally.unsupported++; if (flag('--verbose')) console.log(`unsupported ${name}`); continue; }
    if (verdict.problems.length) { tally.fail++; failures.push([name, verdict.problems]); continue; }
    tally.pass++;
    if (flag('--verbose')) console.log(`pass ${name}`);
  }
}
for (const [name, problems] of failures) {
  console.log(`FAIL ${name}`);
  for (const p of problems.slice(0, 12)) console.log(`  ${p}`);
  if (problems.length > 12) console.log(`  ... ${problems.length - 12} more`);
}
console.log(`conformance: ${tally.pass} pass, ${tally.fail} fail, ${tally.unsupported} unsupported${lsfOnly ? `, ${lsfOnly} lsf-only not run` : ''} (${command.join(' ')})`);
process.exit(tally.fail || (tally.unsupported && !flag('--allow-unsupported')) || tally.pass === 0 ? 1 : 0);
