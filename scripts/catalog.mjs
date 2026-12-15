#!/usr/bin/env node
// catalog.mjs: Flow's task catalogue as Flowcal reads it. From fixtures/live/tasks.json (the store's
// automationTasks, read on a development store) to crates/flowcal/catalog/tasks.json, which the binary embeds
// (`include_str!`, crates/flowcal/src/tasks/catalog.rs). One row per task: taskId, version, taskType, label,
// configFields [{ id, required, label, default }] (label and default as the editor shows them: the Sidekick prompt names fields by them), outputPortIds, returnFields [{ name, type }] (a trigger's env: `Order!` -> `order`), sorted by taskId. Run it again when fixtures/live/tasks.json is
// refreshed; `--check` exits 1 when the committed catalogue is not what the live file gives.
//
//   node scripts/catalog.mjs [--check]

import { readFileSync, writeFileSync, mkdirSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const SRC = join(ROOT, 'fixtures', 'live', 'tasks.json');
const OUT = join(ROOT, 'crates', 'flowcal', 'catalog', 'tasks.json');

const live = JSON.parse(readFileSync(SRC, 'utf8'));
const rows = live.tasks
  .map((t) => ({
    taskId: t.taskId,
    version: t.version,
    taskType: t.taskType,
    label: t.label,
    configFields: (t.configFields ?? []).map((f) => ({ id: f.id, required: !!f.required, label: f.label ?? '', default: f.defaultValue ?? '' })),
    outputPortIds: t.outputPortIds ?? [],
    returnFields: (t.returnFields ?? []).map((f) => ({ name: f.name, type: f.type })),
  }))
  .sort((a, b) => (a.taskId < b.taskId ? -1 : a.taskId > b.taskId ? 1 : 0));

// One row per line: a new task is a one-line diff.
const text = `{\n  "readAt": ${JSON.stringify(live.readAt ?? null)},\n  "store": ${JSON.stringify(live.store ?? null)},\n  "apiVersion": ${JSON.stringify(live.apiVersion ?? null)},\n  "tasks": [\n${rows.map((r) => `    ${JSON.stringify(r)}`).join(',\n')}\n  ]\n}\n`;

if (process.argv.includes('--check')) {
  let have = '';
  try { have = readFileSync(OUT, 'utf8'); } catch { /* missing */ }
  if (have !== text) {
    console.error(`catalog: ${OUT} is not what ${SRC} gives; run node scripts/catalog.mjs`);
    process.exit(1);
  }
  console.log(`catalog: ${rows.length} tasks, up to date`);
} else {
  mkdirSync(dirname(OUT), { recursive: true });
  writeFileSync(OUT, text);
  console.log(`catalog: wrote ${rows.length} tasks to crates/flowcal/catalog/tasks.json`);
}
