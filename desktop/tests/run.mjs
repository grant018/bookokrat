#!/usr/bin/env node
// The action tests of the desktop reader: every key bound on every
// screen, everything there is to click, and a set of longer flows, each
// played against the real app, with what happened written to a report.
//
//   node desktop/tests/run.mjs                 run everything
//   node desktop/tests/run.mjs --only pdf      only cases whose id has "pdf"
//   node desktop/tests/run.mjs --list          list the cases and stop
//   node desktop/tests/run.mjs --jobs 3        run three readers at a time (default 4)
//   node desktop/tests/run.mjs --keep          keep every case's folder
//   node desktop/tests/run.mjs --bin <path>    the reader to test
//
// Build the reader first: `npm --prefix desktop run tauri build -- --no-bundle --features test-harness`.
//
// Each case starts a reader of its own on a scratch library, settings and
// state (see fixture.mjs), plays a replay script (desktop/src/lib/script.ts)
// and compares the state recorded before and after the action. Nothing of
// the person's own is read or written: on Wayland the readers reach the
// compositor through display.py, which keeps the desktop's primary
// selection (what the middle mouse button pastes) out of their hands.
// The reader's windows open wherever this machine puts a window named
// `bookokrat-reader-test`, each held at one size, so several can run at once.
//
// The report is desktop/tests/output/report.html (and results.json). A case is:
//   passed    it did what cases.mjs says it should
//   FAILED    it did something else, raised an error, hung or crashed
//   inert     nothing happened, and cases.mjs has no opinion: likely a hole
//   told      nothing happened but a message saying why
//   changed   something happened, and cases.mjs has no opinion on what
//   idle      nothing happened, as cases.mjs says is right

import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { ALL_SURFACES, bindingCases, clickCases, flows } from './cases.mjs';
import { makeWorld } from './fixture.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../..');

function options() {
  const args = process.argv.slice(2);
  const value = (name) => (args.includes(name) ? args[args.indexOf(name) + 1] : undefined);
  return {
    only: value('--only'),
    list: args.includes('--list'),
    keep: args.includes('--keep'),
    strict: args.includes('--strict'),
    jobs: Number(value('--jobs') ?? 4),
    bin: resolve(value('--bin') ?? join(repo, 'desktop/src-tauri/target/release/bookokrat-reader')),
    out: resolve(value('--out') ?? join(here, 'output')),
    timeout: Number(value('--timeout') ?? 30) * 1000,
  };
}

const opts = options();
const work = mkdtempSync(join(tmpdir(), 'bookokrat-actions-'));
/** The reader under a name of its own, which is what its windows are known by. */
const reader = join(work, 'bookokrat-reader-test');

/** What every reader is started with, over the world's own environment. */
const shared = {};

/** Starts display.py and points the readers at it. Without Wayland, or
    without Python, the readers reach the display directly. */
async function quietDisplay() {
  if (!process.env.WAYLAND_DISPLAY || !process.env.XDG_RUNTIME_DIR) return;
  // In the runtime folder: a socket's path has to be short.
  const socket = join(process.env.XDG_RUNTIME_DIR, `bookokrat-actions-${process.pid}.sock`);
  const proxy = spawn('python3', [join(here, 'display.py'), socket], { stdio: ['pipe', 'pipe', 'inherit'] });
  process.on('exit', () => {
    proxy.kill();
    rmSync(socket, { force: true });
  });
  const said = await Promise.race([once(proxy.stdout, 'data'), once(proxy, 'exit'), once(proxy, 'error')]).catch(() => null);
  if (String(said?.[0]).startsWith('ready')) {
    shared.WAYLAND_DISPLAY = socket;
  } else {
    console.error('display.py did not start: text the tests select will take over the primary selection of this desktop.');
  }
}

const read = (path) => {
  try {
    return readFileSync(path, 'utf8');
  } catch {
    return null;
  }
};

/** The first file called `name` anywhere under `dir`. */
function findFile(dir, name) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) {
      const found = findFile(path, name);
      if (found) return found;
    } else if (entry.name === name) {
      return path;
    }
  }
  return null;
}

/** Starts a reader on a fresh world, plays the steps, and returns what it left. */
let played = 0;

/** Starts a reader, plays the steps, and returns what it left. The world
    is a fresh one, unless `again` is the run of a reader that has just
    closed: then this one starts where that one left everything. */
function play(id, open, steps, files = {}, again = null) {
  // Numbered, since two ids can differ only in characters a folder name drops.
  const dir = again?.dir ?? join(work, `${String(++played).padStart(4, '0')}_${id.replace(/[^a-z0-9.]+/gi, '_').slice(0, 100)}`);
  const world = again?.world ?? makeWorld(dir, repo);
  const given = typeof files === 'function' ? files(world) : files;
  // A plain name goes beside the script; a path, in the world's folders.
  for (const [name, text] of Object.entries(given)) writeFileSync(join(name.includes('/') ? dir : world.run, name), text);
  const script = steps.map((step) => (typeof step === 'function' ? step(world) : step)).flat();
  writeFileSync(world.script, JSON.stringify(script));
  const earlier = again?.probes ?? [];
  rmSync(join(world.run, 'probes.txt'), { force: true });
  const target = typeof open === 'function' ? open(world) : open === 'library' ? world.library : open ? world.book(open) : null;
  const started = Date.now();
  return new Promise((done) => {
    const child = spawn(reader, target ? [target] : [], { env: { ...process.env, ...world.env, ...shared }, cwd: dir, stdio: 'ignore' });
    let hung = false;
    const timer = setTimeout(() => {
      hung = true;
      child.kill('SIGKILL');
    }, opts.timeout);
    child.on('exit', (code, signal) => {
      clearTimeout(timer);
      const log = read(world.log) ?? '';
      done({
        world,
        dir,
        hung,
        code,
        signal,
        ms: Date.now() - started,
        probes: [...earlier, ...JSON.parse(read(join(world.run, 'probes.txt')) ?? '[]')],
        clipboard: read(join(world.run, 'clipboard.txt')),
        opened: read(join(world.run, 'opened.txt')),
        errors: read(join(world.run, 'errors.txt')),
        files: readdirSync(world.run),
        logged: log.split('\n').filter((line) => /\[ERROR\]|panicked/.test(line)),
        read: (path) => read(join(dir, path)),
        find: (under, name) => {
          const found = findFile(join(dir, under), name);
          return found ? read(found) : null;
        },
        note: (name) => read(join(world.run, `${name}.txt`)),
      });
    });
  });
}

/** Runs `jobs` at a time over `items`. */
async function pool(items, jobs, run) {
  let next = 0;
  await Promise.all(
    Array.from({ length: jobs }, async () => {
      while (next < items.length) await run(items[next++]);
    }),
  );
}

// ── Telling what an action did ─────────────────────────────────

/** Backend calls that only follow from something else having happened. */
const HOUSEKEEPING = ['save_place', 'save_page_place', 'save_prefs', 'set_reading', 'book_details', 'reading_history', 'pdf_layer'];

function flatten(value, path = '', out = {}) {
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) {
    for (const [key, inner] of Object.entries(value)) flatten(inner, path ? `${path}.${key}` : key, out);
  } else {
    out[path] = JSON.stringify(value);
  }
  return out;
}

const brief = (text, most = 90) => (text.length > most ? `${text.slice(0, most)}…` : text);

/** What differs between two recorded states, as `path: before → after`. */
function difference(before, after) {
  const [b, a] = [flatten({ app: before.app, page: before.page }), flatten({ app: after.app, page: after.page })];
  const changed = [];
  for (const path of new Set([...Object.keys(b), ...Object.keys(a)])) {
    if (b[path] === a[path]) continue;
    // A message is reported apart, and the status line only repeats it
    // and what the app's own state already says.
    if (['app.flashed', 'app.message', 'app.message.text', 'app.message.error', 'page.status'].includes(path)) continue;
    changed.push({ path, text: `${path}: ${brief(b[path] ?? '—', 60)} → ${brief(a[path] ?? '—', 60)}` });
  }
  // The page's fingerprint says only that something moved; it is worth
  // a line when nothing more telling changed.
  const telling = changed.filter(({ path }) => path !== 'page.html');
  if (telling.length > 0) return telling.map(({ text }) => text);
  // A page that differs only by the message on it has not changed.
  return after.app.flashed.length > 0 ? [] : changed.map(() => 'the page changed (nothing more telling did)');
}

function judge(test, run) {
  const result = { id: test.id, surface: test.surface, kind: test.kind, title: test.title, action: test.action, context: test.context, ms: run.ms, notes: [] };
  const before = run.probes.find((p) => p.name === 'before');
  const after = run.probes.find((p) => p.name === 'after');
  const setupErrors = [...(before?.errors ?? []), ...(before?.calls ?? []).filter((c) => c.error).map((c) => `${c.cmd}: ${c.error}`)];
  if (run.logged.length > 0) result.notes.push(...run.logged.map((line) => `log: ${brief(line, 200)}`));

  if (!before) {
    return { ...result, status: 'FAILED', why: run.hung ? 'the reader hung before the case began' : `the reader never reached this surface${run.errors ? `: ${brief(run.errors, 300)}` : ''}` };
  }
  const lost = setupErrors.find((e) => e.startsWith('step '));
  if (lost) return { ...result, status: 'FAILED', why: `could not get to this surface: ${brief(lost, 300)}` };
  if (setupErrors.length > 0) result.notes.push(...setupErrors.map((e) => `while getting there: ${brief(e, 200)}`));
  if (test.exits) {
    if (!after && !run.hung && run.code === 0) return { ...result, status: 'passed', did: ['the reader closed'] };
    return { ...result, status: 'FAILED', why: run.hung ? 'the reader should have closed, and hung' : after ? 'the reader should have closed, and went on' : `the reader closed with ${run.signal ?? `code ${run.code}`}` };
  }
  if (!after) {
    const how = run.hung ? 'the reader hung' : run.signal ? `the reader was killed by ${run.signal}` : `the reader closed (code ${run.code})`;
    return { ...result, status: 'FAILED', why: `${how} during the action` };
  }
  if (run.code !== 0 || run.signal) result.notes.push(`the reader ended with ${run.signal ?? `code ${run.code}`}`);

  const did = difference(before, after);
  const said = after.app.flashed.map((m) => `${m.error ? 'error' : 'message'}: ${m.text}`);
  const asked = after.calls.filter((c) => !HOUSEKEEPING.includes(c.cmd));
  const refused = after.calls.filter((c) => c.error).map((c) => `${c.cmd} failed: ${c.error}`);
  result.did = [...said, ...did, ...(asked.length > 0 ? [`asked the backend: ${[...new Set(asked.map((c) => c.cmd))].join(', ')}`] : [])];
  if (run.clipboard !== null) result.did.push(`clipboard: ${brief(JSON.stringify(run.clipboard), 70)}`);
  if (run.opened !== null) result.did.push(`opened outside: ${brief(run.opened.trim(), 90)}`);

  // Trouble of the reader's own making fails a case whatever else it did.
  // With a restart in the case, the first reader's troubles count too.
  const trouble = [];
  const raised = run.probes.filter((p) => p !== before).flatMap((p) => p.errors);
  if (raised.length > 0) trouble.push(`the page raised: ${brief(raised.join(' | '), 400)}`);
  if (after.unanswered?.length > 0) trouble.push(`the backend never answered: ${after.unanswered.join(', ')}`);
  let problem = null;
  if (test.check) {
    const extra = { clipboard: run.clipboard, opened: run.opened, files: run.files, read: run.read, find: run.find, world: run.world };
    try {
      problem = test.check(before, after, extra);
    } catch (e) {
      problem = `the check itself failed: ${e}`;
    }
  }
  if (trouble.length > 0) {
    const also = test.check ? (problem ? `; and ${problem}` : '; otherwise it did what it should') : '';
    return { ...result, status: 'FAILED', why: `${trouble.join('; ')}${also}` };
  }
  if (test.check) return problem ? { ...result, status: 'FAILED', why: problem } : { ...result, status: 'passed' };
  if (refused.length > 0 || after.app.flashed.some((m) => m.error)) {
    return { ...result, status: 'FAILED', why: `answered with an error: ${brief([...refused, ...said].join(' | '), 300)}` };
  }
  const happened = did.length > 0 || asked.length > 0 || run.clipboard !== null || run.opened !== null;
  if (test.inert) {
    return happened
      ? { ...result, status: 'FAILED', why: `nothing should happen (${test.inert}), and something did` }
      : { ...result, status: 'idle', why: test.inert };
  }
  if (happened) return { ...result, status: 'changed' };
  return { ...result, status: said.length > 0 ? 'told' : 'inert' };
}

// ── The report ─────────────────────────────────────────────────

const ORDER = ['FAILED', 'inert', 'told', 'changed', 'passed', 'idle'];
const MEANING = {
  FAILED: 'did the wrong thing, raised an error, hung or crashed',
  inert: 'nothing happened at all: a likely hole',
  told: 'nothing happened but a message',
  changed: 'something happened; the tests have no opinion on what',
  passed: 'did what it should',
  idle: 'nothing happened, as is right here',
};

const escape = (text) => String(text).replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]);

function report(results, meta) {
  const count = (status) => results.filter((r) => r.status === status).length;
  const rows = [...results]
    .sort((a, b) => ORDER.indexOf(a.status) - ORDER.indexOf(b.status) || a.id.localeCompare(b.id))
    .map(
      (r) => `<tr class="${r.status}" data-status="${r.status}">
<td class="status">${r.status}</td>
<td><div class="where">${escape(ALL_SURFACES[r.surface]?.about ?? r.surface)}</div><code>${escape(r.id)}</code></td>
<td>${escape(r.title)}${r.context ? `<div class="where">bound in ${escape(r.context)}</div>` : ''}</td>
<td>${r.why ? `<div class="why">${escape(r.why)}</div>` : ''}${(r.did ?? []).map((line) => `<div class="did">${escape(line)}</div>`).join('')}${r.notes.map((line) => `<div class="note">${escape(line)}</div>`).join('')}</td>
</tr>`,
    )
    .join('\n');
  return `<!doctype html>
<html lang="en"><head><meta charset="utf-8"><title>Reader action tests</title>
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>
  :root { color-scheme: light dark; --line: #8884; --bad: #c0392b; --warn: #b8860b; --good: #2e8b57; }
  body { font: 14px/1.45 system-ui, sans-serif; margin: 24px; }
  h1 { font-size: 20px; margin: 0 0 4px; }
  .meta { opacity: .7; margin-bottom: 16px; }
  .filters { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 12px; }
  .filters label { border: 1px solid var(--line); border-radius: 6px; padding: 4px 10px; cursor: pointer; }
  .filters input[type=search] { flex: 1; min-width: 200px; padding: 5px 8px; }
  table { border-collapse: collapse; width: 100%; }
  td { border-top: 1px solid var(--line); padding: 6px 8px; vertical-align: top; }
  .status { font-weight: 600; white-space: nowrap; }
  tr.FAILED .status { color: var(--bad); } tr.inert .status, tr.told .status { color: var(--warn); } tr.passed .status { color: var(--good); }
  .where, .note { opacity: .65; font-size: 12px; }
  .why { color: var(--bad); } tr.idle .why { color: inherit; opacity: .7; }
  .did { font: 12px/1.4 ui-monospace, monospace; overflow-wrap: anywhere; }
  code { font-size: 12px; }
  tr[hidden] { display: none; }
</style></head><body>
<h1>Reader action tests</h1>
<div class="meta">${escape(meta)}</div>
<div class="filters">
${ORDER.map((s) => `<label title="${MEANING[s]}"><input type="checkbox" value="${s}" ${['passed', 'idle'].includes(s) ? '' : 'checked'}> ${s} (${count(s)})</label>`).join('\n')}
<input type="search" placeholder="Filter by surface, key or text">
</div>
<table>${rows}</table>
<script>
  const boxes = [...document.querySelectorAll('.filters input[type=checkbox]')];
  const search = document.querySelector('input[type=search]');
  const apply = () => {
    const on = new Set(boxes.filter((b) => b.checked).map((b) => b.value));
    const words = search.value.toLowerCase();
    for (const row of document.querySelectorAll('tr')) {
      row.hidden = !on.has(row.dataset.status) || (words && !row.textContent.toLowerCase().includes(words));
    }
  };
  for (const box of boxes) box.onchange = apply;
  search.oninput = apply;
  apply();
</script>
</body></html>
`;
}

// ── Running ────────────────────────────────────────────────────

async function main() {
  if (!existsSync(opts.bin)) {
    console.error(`No reader at ${opts.bin}. Build it: npm --prefix desktop run tauri build -- --no-bundle`);
    process.exit(2);
  }
  copyFileSync(opts.bin, reader);
  await quietDisplay();
  const wanted = (id) => !opts.only || opts.only.split(',').some((part) => id.includes(part));

  // What is bound, and what there is to click on each surface, are asked
  // of the reader itself.
  const asked = await play('survey_keymap', 'epub', [{ waitFor: '.prose' }, { call: 'keymap', into: 'keymap' }]);
  const keymap = JSON.parse(asked.note('keymap') ?? 'null');
  if (!keymap) {
    console.error(`The reader did not answer with its keymap${asked.hung ? ' (it hung)' : ''}. Its folder: ${asked.dir}`);
    process.exit(2);
  }
  const keyCases = bindingCases(keymap);
  const flowCases = flows();

  const surveys = {};
  // A surface is looked at when any of its click cases could be wanted.
  const parts = opts.only?.split(',') ?? [''];
  const surveyed = Object.keys(ALL_SURFACES).filter((name) =>
    parts.some((part) => `click/${name}/`.includes(part) || part.startsWith(`click/${name}/`)),
  );
  if (!opts.list || surveyed.length > 0) {
    process.stderr.write(`Looking at ${surveyed.length} surfaces for things to click…\n`);
    await pool(surveyed, opts.jobs, async (name) => {
      const surface = ALL_SURFACES[name];
      const seen = await play(`survey_${name}`, surface.open, [...surface.steps, { controls: 'controls' }]);
      const controls = JSON.parse(seen.note('controls') ?? 'null');
      if (!controls) process.stderr.write(`  ${name}: never reached (${seen.hung ? 'hung' : (seen.errors ?? 'no reason given')})\n`);
      surveys[name] = controls ?? [];
      if (!opts.keep) rmSync(seen.dir, { recursive: true, force: true });
    });
  }
  const cases = [...keyCases, ...clickCases(surveys), ...flowCases].filter((test) => wanted(test.id));
  const ids = new Set();
  for (const test of cases) {
    if (ids.has(test.id)) throw new Error(`Two cases are called ${test.id}`);
    ids.add(test.id);
    if (!ALL_SURFACES[test.surface]) throw new Error(`${test.id} starts from ${test.surface}, which is not a surface`);
  }
  if (opts.list) {
    for (const test of cases) console.log(`${test.id}\t${test.title}`);
    console.log(`${cases.length} cases`);
    return;
  }

  const results = [];
  const started = Date.now();
  await pool(cases, opts.jobs, async (test) => {
    const surface = ALL_SURFACES[test.surface];
    const act = typeof test.act === 'function' ? [test.act] : test.act;
    // A case with `again` closes the reader after its action and starts
    // another on what that one left; the state after is the second's.
    const first = [...surface.steps, ...(test.pre ?? []), { probe: 'before' }, ...act, { probe: test.again ? 'closing' : 'after' }];
    let run = await play(test.id, surface.open, first, test.files);
    if (test.again && !run.hung && run.code === 0) {
      run = await play(test.id, test.again.open ?? null, [...test.again.steps, { probe: 'after' }], {}, run);
    }
    const result = judge(test, run);
    results.push(result);
    const line = `${result.status.padEnd(7)} ${test.id}${result.why && result.status === 'FAILED' ? `\n          ${result.why}` : ''}`;
    process.stderr.write(`[${results.length}/${cases.length}] ${line}\n`);
    if (!opts.keep && result.status !== 'FAILED') rmSync(run.dir, { recursive: true, force: true });
  });

  mkdirSync(opts.out, { recursive: true });
  const took = Math.round((Date.now() - started) / 1000);
  const meta = `${results.length} cases in ${Math.floor(took / 60)} min ${took % 60} s · ${new Date().toISOString().slice(0, 16).replace('T', ' ')} · ${opts.bin} (built ${statSync(opts.bin).mtime.toISOString().slice(0, 16).replace('T', ' ')})`;
  writeFileSync(join(opts.out, 'results.json'), JSON.stringify(results, null, 1));
  writeFileSync(join(opts.out, 'report.html'), report(results, meta));

  console.log(`\n${meta}`);
  for (const status of ORDER) {
    const n = results.filter((r) => r.status === status).length;
    if (n > 0) console.log(`  ${String(n).padStart(4)} ${status.padEnd(8)} ${MEANING[status]}`);
  }
  console.log(`\nReport: ${join(opts.out, 'report.html')}`);
  const failed = results.filter((r) => r.status === 'FAILED');
  const inert = results.filter((r) => r.status === 'inert');
  if (failed.length > 0) console.log(`Folders of the failed cases are kept under ${work}`);
  else if (!opts.keep) rmSync(work, { recursive: true, force: true });
  process.exit(failed.length > 0 || (opts.strict && inert.length > 0) ? 1 : 0);
}

await main();
