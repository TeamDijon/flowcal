#!/usr/bin/env node
// Renders scripts/video/flowcal-video.html to an MP4: headless Chrome draws each frame (render(t)) and ffmpeg encodes
// them. Standalone, no dependency: Chrome's DevTools protocol over Node's own WebSocket.
//
//   node scripts/video/render.mjs --out draft.mp4 [--fonts <dir with inter.woff2, jbm.woff2>] [--fps 30]
//        [--from 0] [--to 81.5] [--stills 2,15,25 --stills-dir <dir>] [--chrome <path>]
//
// --stills writes PNG frames at those times and no video. Fonts are Inter and JetBrains Mono (OFL), not in git:
// without --fonts the page falls back to Noto Sans and Noto Sans Mono.
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, writeFileSync, existsSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve, dirname } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const args = Object.fromEntries(process.argv.slice(2).reduce((a, x, i, all) => (x.startsWith('--') ? [...a, [x.slice(2), all[i + 1]]] : a), []));
const fps = +(args.fps || 30), from = +(args.from || 0), to = +(args.to || 81.5);
const chrome = args.chrome || ['/opt/google/chrome/chrome', '/usr/bin/chromium', '/usr/bin/google-chrome'].find(existsSync);
if (!chrome) { console.error('render: no Chrome found; pass --chrome'); process.exit(2); }
if (!args.out && !args.stills) { console.error('render: --out <file.mp4> or --stills <t,...>'); process.exit(2); }

const profile = mkdtempSync(join(process.env.TMPDIR || tmpdir(), 'flowcal-video-'));
const browser = spawn(chrome, ['--headless=new', '--no-sandbox', '--disable-gpu', '--hide-scrollbars', '--mute-audio',
  '--disable-breakpad', '--disable-crash-reporter', '--allow-file-access-from-files',
  '--remote-debugging-port=0', `--user-data-dir=${profile}`, '--window-size=1920,1080', 'about:blank'],
  { stdio: ['ignore', 'ignore', 'pipe'], env: { ...process.env, XDG_CONFIG_HOME: profile, XDG_CACHE_HOME: profile } });
const wsUrl = await new Promise((ok, ko) => {
  let buf = '';
  browser.stderr.on('data', (d) => { buf += d; const m = buf.match(/DevTools listening on (ws:\/\/\S+)/); if (m) ok(m[1]); });
  browser.on('exit', (c) => ko(new Error(`chrome exited ${c}: ${buf.slice(-500)}`)));
});

const ws = new WebSocket(wsUrl);
await new Promise((ok) => ws.addEventListener('open', ok, { once: true }));
let seq = 0; const pending = new Map();
ws.addEventListener('message', (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) { const p = pending.get(m.id); pending.delete(m.id); m.error ? p.ko(new Error(JSON.stringify(m.error))) : p.ok(m.result); }
});
const send = (method, params = {}, sessionId) => new Promise((ok, ko) => {
  const id = ++seq; pending.set(id, { ok, ko }); ws.send(JSON.stringify({ id, method, params, sessionId }));
});

const { targetId } = await send('Target.createTarget', { url: 'about:blank' });
const { sessionId } = await send('Target.attachToTarget', { targetId, flatten: true });
const s = (m, p) => send(m, p, sessionId);
await s('Page.enable');
await s('Emulation.setDeviceMetricsOverride', { width: 1920, height: 1080, deviceScaleFactor: 1, mobile: false });
await s('Page.navigate', { url: pathToFileURL(join(here, 'flowcal-video.html')).href + '#t=0' });
const evaluate = async (expression) => {
  const r = await s('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(JSON.stringify(r.exceptionDetails));
  return r.result.value;
};
for (let i = 0; i < 100 && !(await evaluate('typeof window.render === "function"')); i++) await new Promise((r) => setTimeout(r, 50));
if (args.fonts) {
  const f = resolve(args.fonts);
  const css = `@font-face{font-family:'Inter';src:url('${pathToFileURL(join(f, 'inter.woff2')).href}') format('woff2');font-weight:100 900}`
    + `@font-face{font-family:'JetBrains Mono';src:url('${pathToFileURL(join(f, 'jbm.woff2')).href}') format('woff2');font-weight:100 800}`;
  await evaluate(`(async () => { const st = document.createElement('style'); st.textContent = ${JSON.stringify(css)};
    document.head.appendChild(st); await Promise.all([document.fonts.load('600 40px Inter'), document.fonts.load('800 40px Inter'),
    document.fonts.load('400 20px "JetBrains Mono"')]); return document.fonts.check('800 40px Inter'); })()`);
}

const shot = async (t, format) => {
  await evaluate(`render(${t})`);
  const { data } = await s('Page.captureScreenshot', { format, quality: format === 'jpeg' ? 94 : undefined, captureBeyondViewport: false });
  return Buffer.from(data, 'base64');
};

try {
  if (args.stills) {
    const dir = resolve(args['stills-dir'] || '.');
    for (const t of args.stills.split(',').map(Number)) {
      const file = join(dir, `frame-${String(t.toFixed(1)).padStart(5, '0')}.png`);
      writeFileSync(file, await shot(t, 'png'));
      console.log(file);
    }
  } else {
    const ff = spawn('ffmpeg', ['-v', 'error', '-y', '-f', 'image2pipe', '-c:v', 'mjpeg', '-framerate', String(fps), '-i', '-',
      '-c:v', 'libx264', '-preset', 'medium', '-crf', '18', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', resolve(args.out)],
      { stdio: ['pipe', 'inherit', 'inherit'] });
    const n = Math.round((to - from) * fps);
    for (let i = 0; i < n; i++) {
      const buf = await shot(from + i / fps, 'jpeg');
      if (!ff.stdin.write(buf)) await new Promise((r) => ff.stdin.once('drain', r));
      if (i % (fps * 10) === 0) console.log(`render: ${(from + i / fps).toFixed(1)} s`);
    }
    ff.stdin.end();
    const code = await new Promise((r) => ff.on('exit', r));
    if (code !== 0) throw new Error(`ffmpeg exited ${code}`);
    console.log(`render: ${n} frames, ${resolve(args.out)}`);
  }
} finally {
  ws.close(); browser.kill(); rmSync(profile, { recursive: true, force: true });
}
