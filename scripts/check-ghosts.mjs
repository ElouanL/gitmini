#!/usr/bin/env node
// Checks that no process started by an e2e run survives. Run it after `wdio run` (the CI step always runs,
// `if: always`). The processes of a run are recognized through its `run.json` (see scripts/lib/ghosts.mjs).
//
//   node scripts/check-ghosts.mjs [--artifacts <folder>] [--run-file <run.json>] [--marker <text>]
//                                 [--binary <path>]... [--kill] [--wait-ms 3000] [--json]
//
// Exit codes: 0 when no ghost is left (or no run was found), 1 when ghosts were found (they are listed, and
// killed with --kill, which does not erase the failure), 2 on a usage error. --binary <path> (repeatable) adds
// "any process running this binary", which is reserved for dedicated CI runners.
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { formatGhosts, killGhosts, readPidsFile, waitForNoGhosts } from './lib/ghosts.mjs';

const root = resolve(fileURLToPath(new URL('..', import.meta.url)));

const SWITCHES = new Map([
  ['--kill', (o) => { o.kill = true; }],
  ['--json', (o) => { o.json = true; }],
  ['-h', (o) => { o.help = true; }],
  ['--help', (o) => { o.help = true; }],
]);

const VALUE_OPTIONS = new Map([
  ['--wait-ms', (o, value) => { o.waitMs = Number(value); }],
  ['--artifacts', (o, value) => { o.artifacts = resolve(value); }],
  ['--run-file', (o, value) => { o.runFile = resolve(value); }],
  ['--marker', (o, value) => { o.marker = value; }],
  ['--binary', (o, value) => { o.binaries.push(resolve(value)); }],
]);

function parseArgs(argv) {
  const o = { binaries: [], kill: false, json: false, waitMs: 3000, artifacts: null, runFile: null, marker: null };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (SWITCHES.has(a)) {
      SWITCHES.get(a)(o);
    } else if (VALUE_OPTIONS.has(a)) {
      if (i + 1 >= argv.length) throw new Error(`${a} expects a value`);
      i += 1;
      VALUE_OPTIONS.get(a)(o, argv[i]);
    } else {
      throw new Error(`option unknown : ${a}`);
    }
  }
  return o;
}

/** `<base>/run-*` containing a run.json, the most recent first. */
function latestRunDir(base) {
  if (!existsSync(base)) return null;
  const dirs = readdirSync(base)
    .filter((name) => name.startsWith('run-') && existsSync(join(base, name, 'run.json')))
    .map((name) => ({ dir: join(base, name), t: statSync(join(base, name, 'run.json')).mtimeMs }))
    .sort((a, b) => b.t - a.t);
  return dirs[0]?.dir ?? null;
}

/** The usage text is the header comment of this file. */
function helpText() {
  const lines = readFileSync(fileURLToPath(import.meta.url), 'utf8').split('\n').slice(1);
  const header = lines.slice(0, lines.findIndex((line) => !line.startsWith('//')));
  return `${header.map((line) => line.replace(/^\/\/ ?/, '')).join('\n')}\n`;
}

/** Locates the run to check: the artifact folder, the `run.json` file and its content (null when absent). */
function locateRun(opts) {
  const base = opts.artifacts ?? resolve(process.env.GITMINI_E2E_ARTIFACTS ?? join(root, 'tests', 'e2e', '.artifacts'));
  // Current run (GITMINI_E2E_RUN_DIR), otherwise the latest `run-*/run.json` of the artifact folder, otherwise
  // <base>/run.json.
  const currentRun = process.env.GITMINI_E2E_RUN_DIR && !opts.artifacts;
  const artifacts = currentRun ? resolve(process.env.GITMINI_E2E_RUN_DIR) : latestRunDir(base) ?? base;
  const runFile = opts.runFile ?? join(artifacts, 'run.json');
  const run = existsSync(runFile) ? JSON.parse(readFileSync(runFile, 'utf8')) : null;
  return { artifacts, runFile, run };
}

/** Prints the outcome and returns the exit code (0: no ghost, 1: ghosts, killed or not). */
async function report(ghosts, { marker, opts }) {
  if (opts.json) process.stdout.write(`${JSON.stringify(ghosts, null, 2)}\n`);
  if (ghosts.length === 0) {
    if (!opts.json) process.stdout.write(`check-ghosts: no ghost processes (marker ${marker ?? '-'})\n`);
    return 0;
  }
  process.stderr.write(`check-ghosts: ${ghosts.length} test process(es) survived :\n${formatGhosts(ghosts)}\n`);
  if (opts.kill) {
    const roots = await killGhosts(ghosts);
    process.stderr.write(`check-ghosts: ${roots} process tree(s) stopped\n`);
  }
  return 1;
}

async function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (error) {
    process.stderr.write(`check-ghosts: ${error.message}\n`);
    return 2;
  }
  if (opts.help) {
    process.stdout.write(helpText());
    return 0;
  }

  const { artifacts, runFile, run } = locateRun(opts);
  const marker = opts.marker ?? run?.marker ?? null;
  if (!marker && opts.binaries.length === 0) {
    process.stdout.write(`check-ghosts: no run (${runFile} absent); nothing to check\n`);
    return 0;
  }
  // Executables are only searched on explicit request (--binary): it is only safe on a dedicated CI runner (a
  // `gitmini` launched without repository does not have the marker in its command line). Never deduced from
  // run.json: on a dev station, another run or the application itself can use the same binary.
  const recorded = readPidsFile(join(artifacts, 'pids.jsonl'));
  const ghosts = await waitForNoGhosts({ marker, binaries: opts.binaries, recorded, waitMs: opts.waitMs });
  return report(ghosts, { marker, opts });
}

process.exitCode = await main();
