#!/usr/bin/env node
// fidelity-count.mjs: how far the fidelity rows (notes/fidelity/*.md) are store-verified. Counts every table body row
// (a line starting with "| ", not a header or a separator) by the strongest source it names:
//   [V] a run: a [V ...] other than the catalogue read alone ([V tasks.json]), so a run, a save or a probe on the
//       store (or on lsf where the row is lsf's);
//   [doc]: no such [V], a [doc] reference;
//   [I]: neither; an inference (or [mem]) only;
//   none: no tag in the row (a table of sites or notes).
// Also: rows with any [I] part, and rows where the store lacked the resource ("Missing resource" / "store lacks").
//
//   node scripts/fidelity-count.mjs [--by-file]
import { readFileSync, readdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const DIR = join(dirname(fileURLToPath(import.meta.url)), '..', 'notes', 'fidelity');
const byFile = process.argv.includes('--by-file');
const total = { rows: 0, V: 0, doc: 0, I: 0, none: 0, anyI: 0, lacks: 0 };

function classify(row) {
  const vs = [...row.matchAll(/\[V([^\]]*)\]/g)].map((m) => m[1].trim());
  const vRun = vs.some((v) => !/^tasks\.json\b[^;,]*$/.test(v));
  if (vRun) return 'V';
  if (/\[doc\b/.test(row)) return 'doc';
  if (/\[(I|mem)\b/.test(row) || vs.length) return 'I';
  return 'none';
}

for (const f of readdirSync(DIR).filter((x) => x.endsWith('.md')).sort()) {
  const lines = readFileSync(join(DIR, f), 'utf8').split('\n');
  const t = { rows: 0, V: 0, doc: 0, I: 0, none: 0, anyI: 0, lacks: 0 };
  lines.forEach((l, i) => {
    if (!l.startsWith('| ')) return;
    if (/^\|[\s|:-]+\|?\s*$/.test(l)) return; // separator
    if (/^\|[\s|:-]+\|?\s*$/.test(lines[i + 1] ?? '')) return; // header (the next line is the separator)
    t.rows++;
    t[classify(l)]++;
    if (/\[I\b/.test(l)) t.anyI++;
    if (/Missing resource|store lacks/i.test(l)) t.lacks++;
  });
  for (const k of Object.keys(total)) total[k] += t[k];
  if (byFile && t.rows) console.log(`${f}: ${t.rows} rows, ${t.V} [V], ${t.doc} [doc], ${t.I} [I], ${t.none} untagged`);
}
console.log(`${total.rows} rows in notes/fidelity: ${total.V} store-verified [V] (a run, a save or a probe), ${total.doc} on [doc], ${total.I} on [I] alone, ${total.none} untagged; ${total.anyI} carry an [I] part; ${total.lacks} read on a resource the store lacks`);
