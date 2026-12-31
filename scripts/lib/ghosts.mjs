// Ghost processes: at the end of the job, the runner checks that no `git` or `gitmini` process started by the
// tests survives. A process belongs to the run if it
//   - carries the run marker in its command line (`gitmini-e2e-<id>`, the name of the run TMPDIR:
//     `git -C <tmp>/repo ...`, `gitmini <tmp>/repo`, a hook such as `sh <tmp>/repo/.git/hooks/pre-rebase`), or
//   - (on explicit request only, `binaries`) executes the application binary: a `gitmini` run without
//     repository does not carry the marker, but "any process running this binary" is only safe on a
//     dedicated CI runner, or
//   - was launched by the harness (pids.jsonl: tauri-driver, gitmini-bridge...) and still runs the same
//     executable, or
//   - descends from one of the previous ones.
// The logic is pure (the process list is injectable): tests in tests/e2e/helpers/ghosts.test.ts.

import { existsSync, readFileSync } from 'node:fs';
import { basename } from 'node:path';
import { descendants, findByExe, killTree, listProcesses } from '../../tests/perf/lib/procs.mjs';

/**
 * @typedef {{ pid: number; ppid: number; command: string }} ProcInfo
 * @typedef {ProcInfo & { reason: string }} Ghost
 * @typedef {{ pid: number; command: string }} RecordedPid
 */

/** A truncated trailing line (the harness may be killed mid-write) is not a record. */
function parseRecord(line) {
  try {
    return JSON.parse(line);
  } catch {
    return null;
  }
}

/** @returns {{ pid: number; role: string; command: string; t: number }[]} */
export function readPidsFile(file) {
  if (!file || !existsSync(file)) return [];
  const out = [];
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    if (!line.trim()) continue;
    const rec = parseRecord(line);
    if (Number.isInteger(rec?.pid)) out.push(rec);
  }
  return out;
}

const exeName = (command) => {
  const first = String(command).trim().split(/\s+/)[0] ?? '';
  return basename(first).replace(/\.exe$/i, '').toLowerCase();
};

/** The script itself and its chain of parents (shell, wdio...) are never ghosts. */
function ancestry(byPid, selfPid) {
  const safe = new Set();
  for (let pid = selfPid, guard = 0; pid && !safe.has(pid) && guard < 64; guard++) {
    safe.add(pid);
    pid = byPid.get(pid)?.ppid ?? 0;
  }
  return safe;
}

/**
 * @param {{ list?: ProcInfo[], marker?: string | null, binaries?: string[] }
 *   & { recorded?: RecordedPid[], selfPid?: number }} opts
 * @returns {Ghost[]}
 */
export function findGhosts(
  { list = listProcesses(), marker = null, binaries = [], recorded = [], selfPid = process.pid } = {},
) {
  const byPid = new Map(list.map((p) => [p.pid, p]));
  const safe = ancestry(byPid, selfPid);

  /** @type {Map<number, Ghost>} */
  const found = new Map();
  const add = (p, reason) => {
    if (!safe.has(p.pid) && !found.has(p.pid)) found.set(p.pid, { ...p, reason });
  };

  const bearsMarker = (p) => marker && p.command.includes(marker) && !p.command.includes('check-ghosts');
  for (const p of list.filter(bearsMarker)) add(p, `command line containing ${marker}`);
  for (const bin of binaries.filter(Boolean)) {
    for (const p of findByExe(list, bin)) add(p, `Executable ${basename(bin)} Run`);
  }
  for (const rec of recorded) {
    const p = byPid.get(rec.pid);
    if (p && exeName(p.command) === exeName(rec.command)) add(p, `launched by the harness (${exeName(rec.command)})`);
  }
  for (const root of [...found.values()]) {
    for (const pid of descendants(list, root.pid)) {
      const p = byPid.get(pid);
      if (p) add(p, `descendant de ${root.pid}`);
    }
  }
  return [...found.values()].sort((a, b) => a.pid - b.pid);
}

/** Kill the ghosts (rootes and then descendants). @returns {Promise<number>} number of roots targeted */
export async function killGhosts(ghosts) {
  const pids = new Set(ghosts.map((g) => g.pid));
  const roots = ghosts.filter((g) => !pids.has(g.ppid));
  await Promise.all((roots.length > 0 ? roots : ghosts).map((g) => killTree(g.pid, { graceMs: 1000 })));
  return roots.length;
}

export function formatGhosts(ghosts) {
  return ghosts.map((g) => `  pid ${g.pid} (ppid ${g.ppid}) ${g.command.slice(0, 200)}  [${g.reason}]`).join('\n');
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/**
 * Wait (at most `waitMs`) for the processes in the process to disappear, then return those that survive.
 * @param {Parameters<typeof findGhosts>[0] & { waitMs?: number; intervalMs?: number }} opts
 */
export async function waitForNoGhosts(opts) {
  const { waitMs = 3000, intervalMs = 100, ...rest } = opts ?? {};
  const deadline = Date.now() + waitMs;
  for (;;) {
    const ghosts = findGhosts({ ...rest, list: rest.list ?? listProcesses() });
    if (ghosts.length === 0 || Date.now() >= deadline || rest.list) return ghosts;
    await sleep(intervalMs);
  }
}
