// Transport in memory to see the UI without backend: `pnpm dev` then http://localhost:1420/?mock=1 (development ONLY:
// never included in the production build, `bootstrap.ts` is just behind `import.meta.env.DEV`).
// Scenarios, picked with `?mock=1&scenario=`: `default` is the demo repository; `conflict` is a rebase stopped on two
//   conflicted files; `detached` has HEAD on a commit; `empty` has no change, no stash and no upstream; `gitold` and
//   `gitmissing` fail the Git check at startup; `slow` takes 1.5 s to open a repository; `degraded` reports a degraded
//   file watcher; `recovered` reports settings that were recovered; `worktrees` has several worktrees, in every state.
//   `folders`: many prefixed branches and tags, to try the sidebar folders and filter.
//   `conflict` also lists two conflicted files with their conflict diff (markers, ours, theirs; see ./conflict-sim.ts):
//   "Take ours / theirs" and "Mark as resolved" resolve them.
//   Tags can be created (annotated with a message), deleted (the toast undoes it) and pushed; pushing `v0.2.0` shows
//   the "remote already has a different tag" refusal.
//   `src/App.svelte` and `README.md` have a diff you can stage, unstage and discard by hunk or by line (see
//   ./diff-sim.ts). Whatever is discarded (a file, a hunk, some lines) is kept: the Discarded tab of the reflog drawer
//   lists it and restores it.
//   Merging a branch into `main` (dialog, or drag it onto `main`) previews the outcome: `feature/login` would conflict
//   in two files, `fix/typo` merges cleanly, `topic` fast-forwards, `origin/main` is already merged.
//   `src/App.svelte` (added as `src/Main.svelte`, then renamed) and `README.md` have a history and a blame: the
//   "History" and "Blame" buttons of their diff, or a commit's file list (commits 12, 18, 24, 31, 37, 44, 48, 52), open
//   them; "Follow renames" works.
//   "Edit message..." on a commit of `main` (menu, or the button next to the commit title) rewords it: the graph and
//   the details show the new message, and the undo toast puts the previous one back.
//   `worktrees`: the sidebar lists several worktrees and the graph shows a WIP line for `login` (3 files) and `fix`
//   (1). "New worktree..." adds one (`feature/login` is refused: held elsewhere), "Remove worktree..." removes one
//   (`login` and `fix` have changes, so they are stashed first) and "Prune stale worktrees..." forgets
//   `gitmini-demo-old`.
//   The palette (Mod+K) lists branches (`@`), commits (`#`, searched by subject or sha) and repositories (`/`); the
//   commands run last come first and are kept as the `palette.recent` setting.
// Driver from console: `__mock.emit('repo:changed', { repoId: 1, kinds: ['refs'] })`, `__mock.state`,
// `__mock.advanceAutoFetch(5 * 60_000)` (after choosing an interval in Settings: each background fetch finds one more
// upstream commit).
import { dispatchEvent, type EventMap } from '../ipc/events';
import type { EventName, Transport, Unlisten } from '../ipc/transport';
import type {
  AppError, BranchCompare, BranchInfo, ConflictKind, ConflictView, DiscardedFile, DiscardSource, FileDiff, FileStatus,
  GraphRow, LogFilter, LogPage, MergePreview, RefsSnapshot, RepoChanged, RepoInfo, RepoOpState, StashEntry,
  StatusSnapshot, TagInfo, TodoItem, UndoStatus, WorktreeChanges, WorktreeInfo,
} from '../ipc/types';
import {
  makeAppInfo, makeBranch, makeConflictState, makeLogPage, makeMainWorktree, makeRecents, makeRefs, makeRemotes,
  makeRepoInfo, makeStashes, makeStatus, makeUndo, makeWorktree, makeWorktreeChanges, oid,
} from '../test/fixtures';
import {
  DEFAULT_SETTINGS, DIFF_CONTEXT_CHOICES, FETCH_AUTO_CHOICES, type DiffContextSetting, type FetchAutoSetting,
} from '../ipc/settings-types';
import { autoFetch } from '../stores/auto-fetch';
import type { ConflictSide } from '../ipc/commands';
import { createConflictSim } from './conflict-sim';
import { createDefaultDiffSim, type DiffSim, type HunkRequest, type SimOp } from './diff-sim';
import { createHistorySim, type HistorySim } from './history-sim';
import { matchedRows } from './log-filter';

const DEMO_ICON_PATH = [
  'M8 6v8', 'M8 14a2 2 0 1 0 0 4 2 2 0 0 0 0-4z', 'M16 8a2 2 0 1 0 0-4 2 2 0 0 0 0 4z', 'M16 8c0 4-8 3-8 6',
].join('');
const DEMO_ICON_SVG = [
  '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">',
  '<rect width="24" height="24" rx="6" fill="#2a63c7"/>',
  `<path d="${DEMO_ICON_PATH}" fill="none" stroke="#fff" stroke-width="1.7" stroke-linecap="round"/>`,
  '</svg>',
].join('');
const DEMO_ICON = `data:image/svg+xml;base64,${btoa(DEMO_ICON_SVG)}`;
const err = (code: AppError['code'], message: string, details: Record<string, unknown> = {}): AppError =>
  ({ code, message, details });
const sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms));

/** What the mock keeps in memory: the handlers read these fields and replace them. */
interface MockState {
  opState: RepoOpState | null;
  worktrees: WorktreeInfo[];
  refs: RefsSnapshot;
  stashes: StashEntry[];
  status: StatusSnapshot;
  /** How many commits background fetches have brought in. */
  news: number;
  deletedTag: TagInfo | null;
  /** Messages changed by "Edit message..." (oids do not change in the mock). */
  reworded: Map<string, string>;
  /** The messages to put back on undo; `null`: nothing to undo. */
  rewordedBefore: Map<string, string> | null;
  /** The trash of discarded files, newest first. Contents are not simulated: a restore brings back a modified file. */
  trash: DiscardedFile[];
  trashSeq: number;
}

/** What the handlers share: the scenario, the state, the simulated files and the event bus. */
interface Mock {
  scenario: string;
  params: URLSearchParams;
  s: MockState;
  sim: DiffSim;
  history: HistorySim;
  conflicts: ReturnType<typeof createConflictSim>;
  emit: <N extends EventName>(name: N, payload: EventMap[N]) => void;
  /** Tells the frontend that `kinds` changed in the repository. */
  changed: (kinds: RepoChanged['kinds']) => void;
}

type Handlers = Record<string, (a: Record<string, unknown>) => unknown>;

const byName = (a: { name: string }, b: { name: string }): number =>
  a.name.toLowerCase().localeCompare(b.name.toLowerCase());

/** The `folders` scenario: more branches and tags under shared prefixes, sorted as the backend does (current first). */
function withPrefixedRefs(base: RefsSnapshot): RefsSnapshot {
  const extra = [
    'feature/signup', 'feature/ui/button', 'feature/ui/modal', 'fix/crash', 'release/1.0', 'release/1.1',
    'users/alice/spike',
  ];
  const local = [...base.local, ...extra.map((name, i) => makeBranch(name, 50 - i))]
    .sort((a, b) => Number(b.isHead) - Number(a.isHead) || byName(a, b));
  const remoteNames = ['feature/signup', 'feature/ui/button', 'release/1.0'];
  const remote = [
    ...base.remote,
    ...remoteNames.map((name, i) => ({
      remote: 'origin', name, fullRef: `refs/remotes/origin/${name}`, oid: oid(50 - i),
    })),
  ].sort(byName);
  const tags = [
    ...base.tags,
    ...['release/1.1', 'release/1.0'].map((name, i) => ({
      name, fullRef: `refs/tags/${name}`, oid: oid(30 + i), targetOid: oid(30 + i), annotated: false,
    })),
  ];
  return { ...base, local, remote, tags };
}

/** Undo status offering to put `tag` back (the backend keeps one level, like this mock). */
function tagDeleteUndo(tag: TagInfo): UndoStatus {
  const base = makeUndo(true);
  return {
    ...base,
    entry: {
      ...base.entry!, id: `undo-tag-${tag.name}`, kind: 'tag-delete', label: `Restore the ${tag.name} tag`,
      effect: `Restore the ${tag.name} tag on ${tag.targetOid.slice(0, 7)} (local only).`,
      refName: tag.fullRef, before: tag.oid, after: null, upstreamRef: null, upstreamAtOp: null,
    },
  };
}

/** Undo status offering to put back the messages a reword replaced (kind `rebase`, as a rebase records it). */
function rewordUndo(): UndoStatus {
  const base = makeUndo(true);
  return {
    ...base,
    entry: {
      ...base.entry!, id: 'undo-reword', kind: 'rebase', label: 'Undo the rebase of main',
      effect: 'Put main back as it was before the rebase.', before: oid(60), after: oid(60),
    },
  };
}

/**
 * One more commit on the current branch's upstream (`n`th), as a background fetch would bring in; `n = 0` clears what
 * is behind.
 */
function withUpstreamNews(base: RefsSnapshot, n: number): RefsSnapshot {
  const head = base.local.find((b) => b.isHead);
  const up = head?.upstream;
  if (!head || !up || up.behind === null) return base;
  const behind = n === 0 ? 0 : up.behind + 1;
  return {
    ...base,
    local: base.local.map((b) => (b === head ? { ...b, upstream: { ...up, behind } } : b)),
    remote: base.remote.map((r) => (r.fullRef === `refs/remotes/${up.ref}` ? { ...r, oid: oid(70 + n) } : r)),
  };
}

/** The `conflict` scenario lists the files of `makeConflictState` in the Conflicts section. */
function conflictFile(path: string, conflict: ConflictKind): FileStatus {
  return {
    path, oldPath: null, staged: null, unstaged: null, conflict, oldMode: null, newMode: null, submodule: null,
    nonUtf8: null,
  };
}

interface MergeOutcome {
  ahead: number;
  behind: number;
  preview: Pick<MergePreview, 'kind' | 'conflicts'>;
}

/** How each branch relates to `main` in the mock, and what merging it into `main` would do (see `merge_preview`). */
const MERGES: Record<string, MergeOutcome> = {
  'feature/login': {
    ahead: 1, behind: 3,
    preview: {
      kind: 'conflicts',
      conflicts: [{ path: 'src/App.svelte', kind: 'content' }, { path: 'docs/old-notes.md', kind: 'modify-delete' }],
    },
  },
  'fix/typo': { ahead: 1, behind: 2, preview: { kind: 'clean', conflicts: [] } },
  topic: { ahead: 0, behind: 4, preview: { kind: 'fast-forward', conflicts: [] } },
};
const MERGED: MergeOutcome = { ahead: 0, behind: 0, preview: { kind: 'up-to-date', conflicts: [] } };

/** HEAD on `branch`, at commit `n` of the mock log. */
const headAt = (branch: string, n: number) => ({ branch, oid: oid(n), detached: false, unborn: false });
const mainHead = (n: number) => headAt('main', n);

/** One worktree is the plain case (the sidebar shows nothing); `?scenario=worktrees` has several, in every state. */
function worktreesOf(scenario: string): WorktreeInfo[] {
  if (scenario !== 'worktrees') return [makeMainWorktree()];
  return [
    makeMainWorktree(),
    makeWorktree(),
    makeWorktree({
      path: '/Users/demo/dev/gitmini-demo-spike', name: 'gitmini-demo-spike',
      head: { branch: null, oid: oid(48), detached: true, unborn: false }, locked: 'agent session',
    }),
    makeWorktree({
      path: '/Users/demo/dev/gitmini-demo-fix', name: 'gitmini-demo-fix', head: headAt('fix/typo', 42), op: 'rebase',
    }),
    makeWorktree({
      path: '/Volumes/usb/gitmini-demo-old', name: 'gitmini-demo-old', head: headAt('topic', 30), missing: true,
    }),
  ];
}

function refsOf(scenario: string): RefsSnapshot {
  const refs = makeRefs();
  if (scenario === 'detached') {
    const local = refs.local.map((b) => ({ ...b, isHead: false }));
    return { ...refs, head: { kind: 'detached', oid: oid(42) }, local };
  }
  return scenario === 'folders' ? withPrefixedRefs(refs) : refs;
}

function statusOf(scenario: string): StatusSnapshot {
  if (scenario === 'empty') return makeStatus({ files: [], upstream: null, ahead: null, behind: null });
  const status = makeStatus();
  if (scenario !== 'conflict') return status;
  const conflicted = [conflictFile('src/lexer.ts', 'deleted-by-us'), conflictFile('src/parser.ts', 'both-modified')];
  return { ...status, files: [...conflicted, ...status.files] };
}

function initialState(scenario: string): MockState {
  return {
    opState: scenario === 'conflict' ? makeConflictState() : null,
    worktrees: worktreesOf(scenario),
    refs: refsOf(scenario),
    stashes: scenario === 'empty' ? [] : makeStashes(),
    status: statusOf(scenario),
    news: 0,
    deletedTag: null,
    reworded: new Map(),
    rewordedBefore: null,
    trash: [],
    trashSeq: 0,
  };
}

const subjectOf = (s: MockState, o: string, fallback: string): string => s.reworded.get(o)?.split('\n')[0] ?? fallback;

const withRewords = (s: MockState, page: LogPage): LogPage => ({
  ...page,
  rows: page.rows.map((r) => (s.reworded.has(r.oid) ? { ...r, summary: subjectOf(s, r.oid, r.summary) } : r)),
});

/** Puts a discarded (or resolved) file in the trash. */
function keep(m: Mock, path: string, source: DiscardSource, size = 1200 + 37 * m.s.trashSeq): void {
  const { s } = m;
  s.trashSeq++;
  const entry: DiscardedFile = {
    id: `mock-${s.trashSeq}`, path, oid: oid(5000 + s.trashSeq), kind: 'file', size,
    time: Math.floor(Date.now() / 1000), source,
  };
  s.trash = [entry, ...s.trash];
}

/** What the status shows for `f` once a hunk was applied to its simulated file. */
function entryAfterHunk(sim: DiffSim, f: FileStatus): FileStatus[] {
  if (!sim.has(f.path) || f.conflict) return [f];
  const { staged, unstaged } = sim.flags(f.path);
  if (!staged && !unstaged) return [];
  return [{ ...f, staged: staged ? 'modified' : null, unstaged: unstaged ? 'modified' : null }];
}

/** Applies a hunk (or some of its lines) to the simulated files, then shows the new state of their entries. */
function hunkOp(m: Mock, op: SimOp, a: Record<string, unknown>): StatusSnapshot {
  const { s, sim } = m;
  sim.apply(op, a as unknown as HunkRequest);
  if (op === 'discard') keep(m, String(a.path), 'discard-hunk');
  s.status = { ...s.status, files: s.status.files.flatMap((f) => entryAfterHunk(sim, f)) };
  m.changed(['index', 'worktree']);
  return s.status;
}

/** Takes `paths` out of the conflicts (`deletes`: those whose file disappears) and tells the operation under way. */
function settle(m: Mock, paths: string[], deletes: (f: FileStatus) => boolean): StatusSnapshot {
  const { s } = m;
  const settled = new Set(paths);
  const afterSettle = (f: FileStatus): FileStatus[] => {
    if (!f.conflict || !settled.has(f.path)) return [f];
    return deletes(f) ? [] : [{ ...f, conflict: null, staged: 'modified' }];
  };
  s.status = { ...s.status, files: s.status.files.flatMap(afterSettle) };
  if (s.opState) {
    s.opState = { ...s.opState, conflictedPaths: s.opState.conflictedPaths.filter((p) => !settled.has(p)) };
    m.emit('op:state', { repoId: 1, state: s.opState });
  }
  m.changed(['index', 'worktree']);
  return s.status;
}

// Bulk staging ("Stage tracked" / "Stage all") and "Unstage all": conflicts, submodules and non-UTF-8 paths stay put.
const bulkWritable = (f: FileStatus): boolean => !f.conflict && !f.submodule && !f.nonUtf8;

function stageEverything(m: Mock, scope: unknown): StatusSnapshot {
  const { s } = m;
  const hit = (f: FileStatus): boolean =>
    bulkWritable(f) && !!f.unstaged && (scope !== 'tracked' || f.unstaged !== 'untracked');
  const staged = (f: FileStatus): FileStatus => ({
    ...f, staged: f.unstaged === 'untracked' || f.staged === 'added' ? 'added' : f.unstaged, unstaged: null,
  });
  s.status = { ...s.status, files: s.status.files.map((f) => (hit(f) ? staged(f) : f)) };
  m.changed(['index']);
  return s.status;
}

function unstageEverything(m: Mock): StatusSnapshot {
  const { s } = m;
  const hit = (f: FileStatus): boolean => bulkWritable(f) && !!f.staged;
  const unstaged = (f: FileStatus): FileStatus => ({
    ...f, oldPath: null, staged: null,
    unstaged: f.staged === 'added' || f.staged === 'renamed' ? 'untracked' : (f.unstaged ?? f.staged),
  });
  s.status = { ...s.status, files: s.status.files.map((f) => (hit(f) ? unstaged(f) : f)) };
  m.changed(['index']);
  return s.status;
}

/** Whether a setting is refused, and the message of the refusal. */
const SETTING_CHECKS = new Map<string, { refused: (value: unknown) => boolean; message: string }>([
  ['editor.command', {
    refused: (v) => typeof v === 'string' && !v.includes('{path}'),
    message: 'The command must contain {path}',
  }],
  ['network.proxy.url', {
    refused: (v) => typeof v === 'string' && !/^(https?|socks5h?):\/\/[^\s/?#]+\/?$/i.test(v),
    message: 'Invalid proxy URL',
  }],
  ['fetch.auto', {
    refused: (v) => !FETCH_AUTO_CHOICES.includes(v as FetchAutoSetting),
    message: 'Invalid fetch interval',
  }],
  ['diff.contextLines', {
    refused: (v) => !DIFF_CONTEXT_CHOICES.includes(v as DiffContextSetting),
    message: 'Invalid number of context lines',
  }],
  ['palette.recent', {
    refused: (v) => !(Array.isArray(v) && v.length <= 20 && v.every((id) => typeof id === 'string' && id.length > 0)),
    message: 'Invalid list of commands',
  }],
]);

function appHandlers(m: Mock): Handlers {
  const { scenario, params } = m;
  const settings: Record<string, unknown> = { ...DEFAULT_SETTINGS };
  const recents = makeRecents();
  return {
    app_info: () => {
      if (scenario === 'gitold') {
        return makeAppInfo({ gitError: 'GIT_TOO_OLD', git: { path: '/usr/bin/git', version: '2.25.1' } });
      }
      if (scenario === 'gitmissing') return makeAppInfo({ gitError: 'GIT_MISSING', git: null });
      return makeAppInfo({ initialPath: params.get('path'), settingsRecovered: scenario === 'recovered' });
    },
    settings_get: () => ({ ...settings }),
    settings_set: (a) => {
      const key = String(a.key);
      const check = SETTING_CHECKS.get(key);
      if (check?.refused(a.value)) throw err('INVALID_ARGUMENT', check.message, { field: 'value' });
      settings[key] = a.value;
      return null;
    },
    repo_recent_list: () => recents,
    // The demo gives a picture to every other repository, so the tabs show both a picture and a letter.
    repo_icon: (a) => (Number(a.repoId) % 2 === 1 ? DEMO_ICON : null),
    github_status: () => ({ loggedIn: false, login: null }),
    op_cancel: () => null,
  };
}

function repoHandlers(m: Mock): Handlers {
  const { scenario, s } = m;
  const repoIds = new Map<string, number>();
  const initialized = new Set<string>(); // folders `repo_init` has turned into repositories
  const idOf = (path: string): number => {
    let id = repoIds.get(path);
    if (id === undefined) {
      id = repoIds.size + 1;
      repoIds.set(path, id);
    }
    return id;
  };
  const repoInfo = (path: string): RepoInfo =>
    makeRepoInfo({
      id: idOf(path), workdir: path, name: path.split('/').filter(Boolean).pop() ?? 'repo', opState: s.opState,
      head: scenario === 'detached'
        ? { branch: null, oid: oid(42), detached: true, unborn: false }
        : mainHead(60),
    });
  return {
    repo_open: async (a) => {
      const path = String(a.path);
      await sleep(scenario === 'slow' ? 1500 : 60);
      if (path.includes('missing')) throw err('NOT_FOUND', "Folder not found", { what: 'path', path });
      if (path.includes('bare')) throw err('NOT_A_REPO', "Bare depot", { path, reason: 'bare' });
      if (path.includes('sha256')) {
        throw err('UNSUPPORTED_REPO_FORMAT', 'SHA-256 non pris en charge', { path, reason: 'sha256' });
      }
      if (path.includes('dubious')) throw err('NOT_A_REPO', "Owner not safe", { path, reason: 'dubious-ownership' });
      if (path.includes('plain') && !initialized.has(path)) throw err('NOT_A_REPO', "Not a repository", { path });
      return repoInfo(path);
    },
    repo_init: async (a) => {
      const path = String(a.path);
      await sleep(60);
      if (path.includes('existing')) {
        throw err('ALREADY_EXISTS', `${path} is already a Git repository.`, { what: 'repo', path });
      }
      initialized.add(path);
      return repoInfo(path);
    },
    repo_close: () => null,
    repo_activate: () => null,
  };
}

function historyHandlers(m: Mock): Handlers {
  const { s, history } = m;
  return {
    log_page: async (a) => {
      await sleep(40);
      const page = withRewords(s, makeLogPage(60, 60, 0, 60));
      const filter = a.filter as LogFilter | undefined;
      return filter ? { ...page, matched: matchedRows(page, filter) } : page;
    },
    // Same rule as the backend for plain text: a sha prefix (4 characters or more) or a piece of the subject.
    log_search: async (a) => {
      await sleep(60);
      const q = String(a.query).trim().toLowerCase();
      const limit = Number(a.limit ?? 50);
      const matches = (r: GraphRow): boolean =>
        r.summary.toLowerCase().includes(q) || (q.length >= 4 && /^[0-9a-f]+$/.test(q) && r.oid.startsWith(q));
      const hits = makeLogPage().rows.flatMap((r, row) => (q && matches(r) ? [{ oid: r.oid, row }] : []));
      return { matches: hits.slice(0, limit), truncated: hits.length > limit };
    },
    commit_details: (a) => {
      const signature = () => ({
        name: 'Alice Martin', email: 'alice@example.org', time: 1790000000, offsetMinutes: 120,
      });
      const id = String(a.oid);
      return {
        oid: id, parents: [oid(Number.parseInt(id.slice(-2), 16) - 1)], tree: oid(7777),
        author: signature(), committer: signature(),
        message: s.reworded.get(id) ?? 'feat: login form\n\nAdds the login form and its validation.',
        files: history.filesOf(id), truncated: false,
      };
    },
    file_log: async (a) => {
      await sleep(80);
      return history.log({
        path: String(a.path), ...(typeof a.rev === 'string' ? { rev: a.rev } : {}),
        ...(typeof a.follow === 'boolean' ? { follow: a.follow } : {}),
        ...(typeof a.limit === 'number' ? { limit: a.limit } : {}),
        ...(typeof a.cursor === 'string' ? { cursor: a.cursor } : {}),
      });
    },
    file_blame: async (a) => {
      await sleep(120);
      return history.blame({ path: String(a.path), ...(typeof a.rev === 'string' ? { rev: a.rev } : {}) });
    },
  };
}

/** How many files the demo worktrees have changed: `login` has 3, `fix` 1, the others none. */
function dirtyFilesOf(path: string): number {
  if (path.endsWith('-login')) return 3;
  return path.endsWith('-fix') ? 1 : 0;
}

/** What the other worktrees have changed: `login` has 3 files, `fix` 1 (mid-rebase), the rest are clean. */
function worktreeChangesOf(worktrees: WorktreeInfo[], paths: string[]): WorktreeChanges[] {
  return paths.flatMap((path) => {
    const w = worktrees.find((x) => x.path === path);
    if (!w || w.isCurrent || w.missing) return [];
    if (path.endsWith('-login')) return [makeWorktreeChanges({ path, discarded: 2 })];
    if (path.endsWith('-fix')) {
      return [makeWorktreeChanges({ path, files: 1, staged: 0, unstaged: 1, paths: ['src/fix.ts'] })];
    }
    return [makeWorktreeChanges({ path, files: 0, staged: 0, unstaged: 0, paths: [] })];
  });
}

/** The worktree `worktree_add` makes for `a`, or the refusal: a folder that is one already, a branch held elsewhere. */
function newWorktree(worktrees: WorktreeInfo[], a: Record<string, unknown>): WorktreeInfo {
  const path = String(a.path);
  if (worktrees.some((w) => w.path === path)) {
    throw err('ALREADY_EXISTS', 'That folder is already a worktree.', { what: 'path', reason: 'worktree' });
  }
  const t = a.target as { kind: 'branch' | 'new-branch' | 'detached'; name?: string; oid?: string };
  const held = t.kind === 'branch' ? worktrees.find((w) => w.head.branch === t.name) : undefined;
  if (held) {
    throw err('INVALID_ARGUMENT', 'That branch is checked out in another worktree.', {
      reason: 'checked-out-elsewhere', path: held.path,
    });
  }
  const head = t.kind === 'detached'
    ? { branch: null, oid: t.oid ?? oid(60), detached: true, unborn: false }
    : { branch: t.name ?? null, oid: oid(60), detached: false, unborn: false };
  return makeWorktree({ path, name: path.split('/').filter(Boolean).pop() ?? path, head });
}

function worktreeHandlers(m: Mock): Handlers {
  const { s } = m;
  return {
    worktree_list: () => s.worktrees,
    worktree_changes: (a) => worktreeChangesOf(s.worktrees, a.paths as string[]),
    worktree_add: async (a) => {
      await sleep(300);
      const made = newWorktree(s.worktrees, a);
      s.worktrees = [...s.worktrees, made];
      m.changed(['refs']);
      return made;
    },
    worktree_remove: async (a) => {
      await sleep(300);
      const w = s.worktrees.find((x) => x.path === a.path);
      if (!w) throw err('NOT_FOUND', 'No such worktree.', { what: 'worktree' });
      const dirty = dirtyFilesOf(w.path);
      if (dirty > 0 && !a.stashChanges) {
        throw err('DIRTY_WORKTREE', 'That worktree has changes.', { path: w.path, files: dirty, paths: [] });
      }
      s.worktrees = s.worktrees.filter((x) => x.path !== w.path);
      m.changed(['refs', 'stash']);
      return { stashed: dirty > 0 };
    },
    worktree_prune: async () => {
      await sleep(300);
      const pruned = s.worktrees.filter((w) => w.missing && !w.locked && !w.isMain);
      s.worktrees = s.worktrees.filter((w) => !pruned.includes(w));
      m.changed(['refs']);
      return { pruned };
    },
  };
}

/** What merging `outcome`'s branch into `main` gives. */
function mergeResultOf(outcome: MergeOutcome): 'up-to-date' | 'fast-forward' | 'merged' {
  if (outcome.behind === 0) return 'up-to-date';
  return outcome.ahead === 0 ? 'fast-forward' : 'merged';
}

/** Merge dialog: how many commits each side has, then the dry run of the merge. */
function mergeHandlers(): Handlers {
  return {
    branch_compare: (a): BranchCompare => {
      const o = MERGES[String(a.target)] ?? MERGED;
      return {
        branchOid: oid(60), targetOid: oid(41), mergeBase: oid(30), ahead: o.ahead, behind: o.behind,
        commits: [], merges: 0, pushed: 0, dirty: false,
        defaultMergeMessage: `Merge branch '${String(a.target)}' into main`,
      };
    },
    merge_preview: async (a): Promise<MergePreview> => {
      await sleep(400);
      const o = MERGES[String(a.ref)] ?? MERGED;
      return { ...o.preview, head: oid(60), target: oid(41), conflictTotal: o.preview.conflicts.length };
    },
    merge_branch: async (a) => {
      await sleep(400);
      const o = MERGES[String(a.ref)] ?? MERGED;
      return { result: mergeResultOf(o), oid: oid(61) };
    },
  };
}

/** The simulated diff `diff_file` answers for its `source`, or `null` when the mock has none. */
function diffOf(m: Mock, a: Record<string, unknown>): FileDiff | null {
  const { s, sim } = m;
  const source = a.source as { kind: string; oid?: string; view?: ConflictView };
  const { kind } = source;
  const path = String(a.path);
  const context = a.contextLines as number | undefined;
  if ((kind === 'unstaged' || kind === 'staged') && sim.has(path)) return sim.diff(path, kind, context);
  if (kind === 'conflict' && s.status.files.some((f) => f.path === path && f.conflict)) {
    return m.conflicts.diff(path, source.view ?? 'markers', context);
  }
  if (kind === 'commit' && source.oid !== undefined) return m.history.diff(path, source.oid, context);
  return null;
}

function diffHandlers(m: Mock): Handlers {
  return {
    diff_file: (a) => {
      const diff = diffOf(m, a);
      if (diff) return diff;
      throw err('GIT_FAILED', `Mock: the diff of "${String(a.path)}" is not simulated`, { command: 'diff_file' });
    },
    stage_hunk: (a) => hunkOp(m, 'stage', a),
    unstage_hunk: (a) => hunkOp(m, 'unstage', a),
    discard_hunk: (a) => hunkOp(m, 'discard', a),
  };
}

function stagingHandlers(m: Mock): Handlers {
  const { s } = m;
  return {
    // "Mark as resolved" stages a conflicted file as it is; staging other files one by one is not simulated.
    stage_paths: (a) => {
      if (a.paths === 'all') return stageEverything(m, 'all');
      const paths = Array.isArray(a.paths) ? (a.paths as string[]) : [];
      const resolves = paths.some((p) => s.status.files.some((f) => f.path === p && f.conflict));
      return resolves ? settle(m, paths, () => false) : s.status;
    },
    stage_all: (a) => stageEverything(m, a.scope),
    unstage_paths: (a) => (a.paths === 'all' ? unstageEverything(m) : s.status),
  };
}

function discardHandlers(m: Mock): Handlers {
  const { s } = m;
  return {
    // A discard keeps what it throws away (see `discard_list`); a file that is only staged has nothing to discard.
    discard_paths: (a) => {
      const picked = a.paths === 'all' ? null : new Set(a.paths as string[]);
      const wanted = (f: FileStatus): boolean =>
        !f.conflict && f.unstaged !== null && (picked === null || picked.has(f.path));
      const afterDiscard = (f: FileStatus): FileStatus[] => {
        if (!wanted(f)) return [f];
        return f.staged ? [{ ...f, unstaged: null }] : [];
      };
      for (const f of s.status.files.filter(wanted)) keep(m, f.path, 'discard');
      s.status = { ...s.status, files: s.status.files.flatMap(afterDiscard) };
      m.changed(['index', 'worktree']);
      return s.status;
    },
    discard_list: () => s.trash,
    discard_restore: (a) => {
      const entries = (a.ids as string[]).map((id) => {
        const e = s.trash.find((x) => x.id === id);
        if (!e) throw err('NOT_FOUND', 'This discarded file is no longer available.', { what: 'discarded', id });
        return e;
      });
      const restored = entries.map((e) => e.path);
      const back = (path: string): FileStatus => ({
        path, oldPath: null, staged: null, unstaged: 'modified', conflict: null, oldMode: null, newMode: null,
        submodule: null, nonUtf8: null,
      });
      s.status = {
        ...s.status,
        files: [
          ...s.status.files.map((f) => (restored.includes(f.path) ? { ...f, unstaged: 'modified' as const } : f)),
          ...restored.filter((p) => !s.status.files.some((f) => f.path === p)).map(back),
        ],
      };
      m.changed(['worktree']);
      return { restored, replaced: [], status: s.status };
    },
  };
}

/** Whether taking `side` of the conflict `f` removes the file (the side that deleted it wins). */
const takesDeletion = (f: FileStatus, side: unknown): boolean =>
  (f.conflict === 'deleted-by-us' && side === 'ours') || (f.conflict === 'deleted-by-them' && side === 'theirs')
  || f.conflict === 'both-deleted';

function resolveHandlers(m: Mock): Handlers {
  const { s } = m;
  const isConflicted = (path: string): boolean => s.status.files.some((f) => f.path === path && f.conflict);
  return {
    // "Take ours / theirs": a kept file is staged, a file the chosen side deleted disappears; the operation loses the
    // conflict.
    resolve_paths: (a) => {
      const paths = a.paths as string[];
      const picked = new Set(paths);
      for (const f of s.status.files) if (f.conflict && picked.has(f.path)) keep(m, f.path, 'resolve');
      return settle(m, paths, (f) => takesDeletion(f, a.side));
    },
    // "Keep ours / theirs" on one block: the file stays in conflict (markers of the other blocks left) until its last
    // block is resolved.
    resolve_chunk: (a) => {
      const path = String(a.path);
      if (!isConflicted(path)) {
        throw err('INVALID_ARGUMENT', 'The file is no longer in conflict.', {
          field: 'paths', reason: 'not-conflicted', paths: [path],
        });
      }
      const left = m.conflicts.resolveChunk(path, a.side as ConflictSide, Number(a.chunk));
      if (left === null) {
        throw err('INVALID_ARGUMENT', 'This conflict block is no longer in the file.', {
          field: 'chunk', reason: 'no-such-chunk',
        });
      }
      keep(m, path, 'resolve');
      if (left > 0) {
        m.changed(['worktree']);
        return s.status;
      }
      return settle(m, [path], () => false);
    },
  };
}

interface ProgressPlan {
  label: string;
  percents: number[];
  /** Milliseconds between two reports. */
  pause: number;
}

/** Sends the progress of operation `opId` one report after the other, as a transfer would (so, in sequence). */
async function reportProgress(m: Mock, opId: unknown, plan: ProgressPlan): Promise<void> {
  for (const percent of plan.percents) {
    m.emit('op:progress', { opId: String(opId), label: plan.label, percent });
    await sleep(plan.pause);
  }
}

/** Pulls a branch HEAD is not on: it is fast-forwarded in place, only that branch moves and HEAD stays where it is. */
function fastForward(m: Mock, other: BranchInfo) {
  const { s } = m;
  const up = other.upstream;
  const tip = up ? s.refs.remote.find((r) => r.fullRef === `refs/remotes/${up.ref}`)?.oid : undefined;
  const moved = { ...other, oid: tip ?? other.oid, ...(up ? { upstream: { ...up, behind: 0 } } : {}) };
  s.refs = { ...s.refs, local: s.refs.local.map((b) => (b === other ? moved : b)) };
  m.changed(['refs']);
  const head = s.refs.local.find((b) => b.isHead);
  return { head: { branch: head?.name ?? 'main', oid: head?.oid ?? oid(60), detached: false, unborn: false } };
}

/** Pushes the tag `a.name` to the mock remote, or deletes it there (`a.delete`); null when it worked. */
function pushTag(remoteTags: Map<string, 'theirs' | 'ours'>, a: Record<string, unknown>): null {
  const name = String(a.name);
  const remote = String(a.remote);
  if (a.delete) {
    if (!remoteTags.delete(name)) {
      throw err('NOT_FOUND', `${remote} has no tag named "${name}".`, { what: 'remote-tag', name, remote: a.remote });
    }
    return null;
  }
  if (remoteTags.get(name) === 'theirs') {
    throw err('ALREADY_EXISTS', `${remote} already has a different tag named "${name}".`, {
      what: 'remote-tag', name, remote: a.remote,
    });
  }
  remoteTags.set(name, 'ours');
  return null;
}

function remoteHandlers(m: Mock): Handlers {
  const { s } = m;
  // Tags the mock remote has: `v0.2.0` is there under another commit (pushing it is refused until it is deleted there).
  const remoteTags = new Map<string, 'theirs' | 'ours'>([['v0.2.0', 'theirs']]);
  return {
    remote_list: () => makeRemotes(),
    remote_fetch: async (a) => {
      await reportProgress(m, a.opId, { label: 'Receiving objects', percents: [20, 55, 90], pause: 350 });
      // Background fetch (`fetch.auto` in Settings): upstream gets a new commit each time, to try the "Pull" toast.
      if (a.background) {
        s.news++;
        s.refs = withUpstreamNews(s.refs, s.news);
        s.status = { ...s.status, behind: (s.status.behind ?? 0) + 1 };
      }
      m.changed(['refs']);
      return null;
    },
    remote_pull: async (a) => {
      await sleep(600);
      const notHead = (b: BranchInfo): boolean => b.name === a.branch && !b.isHead;
      const other = typeof a.branch === 'string' ? s.refs.local.find(notHead) : undefined;
      if (other) return fastForward(m, other);
      s.refs = withUpstreamNews(s.refs, 0);
      s.status = { ...s.status, behind: 0 };
      m.changed(['refs', 'head']);
      return { head: mainHead(61) };
    },
    remote_push: async (a) => {
      await sleep(600);
      // `--follow-tags`: the annotated tags go with the branch (lightweight ones never do), but a tag the remote holds
      // under another commit is never overwritten.
      if (a.followTags) {
        for (const tag of s.refs.tags) if (tag.annotated && !remoteTags.has(tag.name)) remoteTags.set(tag.name, 'ours');
      }
      return null;
    },
    tag_push: async (a) => {
      await reportProgress(m, a.opId, { label: 'Writing objects', percents: [30, 80], pause: 250 });
      return pushTag(remoteTags, a);
    },
  };
}

const INVALID_TAG_NAME = /[\s~^:?*[\\]|\.\.|\/\/|\.lock$|\.$/;

function tagHandlers(m: Mock): Handlers {
  const { s } = m;
  return {
    tag_create: (a) => {
      const name = String(a.name);
      if (name === '' || name.startsWith('-') || INVALID_TAG_NAME.test(name)) {
        throw err('INVALID_ARGUMENT', `Invalid tag name: "${name}".`, { field: 'name', reason: 'invalid-format' });
      }
      if (s.refs.tags.some((t) => t.name === name)) {
        throw err('ALREADY_EXISTS', `The tag "${name}" already exists.`, { what: 'tag', name });
      }
      const target = typeof a.target === 'string' ? a.target : oid(60);
      const annotated = typeof a.message === 'string' && a.message.trim() !== '';
      const tag: TagInfo = {
        name, fullRef: `refs/tags/${name}`, oid: annotated ? oid(3000 + s.refs.tags.length) : target, targetOid: target,
        annotated,
      };
      s.refs = { ...s.refs, tags: [tag, ...s.refs.tags] };
      m.changed(['refs']);
      return s.refs;
    },
    tag_delete: (a) => {
      const tag = s.refs.tags.find((t) => t.name === a.name);
      if (!tag) throw err('NOT_FOUND', `The tag "${String(a.name)}" no longer exists.`, { what: 'ref', name: a.name });
      s.deletedTag = tag;
      s.rewordedBefore = null;
      s.refs = { ...s.refs, tags: s.refs.tags.filter((t) => t !== tag) };
      m.changed(['refs']);
      return { deletedOid: tag.oid, refs: s.refs };
    },
  };
}

function refHandlers(m: Mock): Handlers {
  const { s, scenario } = m;
  return {
    refs_list: () => s.refs,
    status_get: () => (scenario === 'degraded' ? { ...s.status, watcherDegraded: true } : s.status),
    stash_list: () => s.stashes,
    stash_save: () => {
      s.stashes = [{ ...makeStashes()[0]!, message: 'On main: nouveau stash' }, ...s.stashes];
      s.status = makeStatus({ files: [] });
      m.changed(['stash', 'worktree', 'index']);
      return { created: s.stashes[0]!, list: s.stashes };
    },
    stash_pop: () => {
      s.stashes = s.stashes.slice(1);
      m.changed(['stash', 'worktree']);
      return { conflicts: [], dropped: true, list: s.stashes };
    },
    branch_checkout: (a) => {
      const t = a.target as { kind: string; name?: string };
      if (t.kind === 'local' && t.name) {
        const local = s.refs.local.map((b) => ({ ...b, isHead: b.name === t.name }));
        s.refs = { ...s.refs, head: { kind: 'branch', name: t.name }, local };
      }
      m.changed(['head', 'refs']);
      return s.refs;
    },
  };
}

/** `upstream..HEAD` of the linear mock log (HEAD = 60, origin/main = 58), oldest first, as the todo list shows it. */
function todoPreviewOf(s: MockState, upstream: unknown) {
  const from = upstream ? Number.parseInt(String(upstream), 16) + 1 : 1;
  const rows = makeLogPage(60, 60).rows.filter((r) => Number.parseInt(r.oid, 16) >= from).reverse();
  return {
    base: upstream ?? null, head: oid(60),
    items: rows.map((r) => ({
      oid: r.oid, shortOid: r.oid.slice(0, 7), summary: subjectOf(s, r.oid, r.summary),
      message: s.reworded.get(r.oid) ?? r.summary, author: 'Alice Martin', pushed: Number.parseInt(r.oid, 16) <= 58,
    })),
  };
}

function rebaseHandlers(m: Mock): Handlers {
  const { s, scenario } = m;
  return {
    rebase_todo_preview: (a) => todoPreviewOf(s, a.upstream),
    // Only the `reword` lines are simulated (the history stays linear and keeps its oids).
    rebase_interactive_start: async (a) => {
      await sleep(600);
      const rewords = (a.todo as TodoItem[]).filter((i) => i.action === 'reword' && typeof i.message === 'string');
      if (rewords.length > 0) {
        s.rewordedBefore = new Map(s.reworded);
        s.deletedTag = null;
        s.reworded = new Map(s.reworded);
        for (const i of rewords) s.reworded.set(i.oid, i.message!.trim());
      }
      m.changed(['head', 'refs']);
      return { head: mainHead(60) };
    },
    rebase_abort: () => {
      s.opState = null;
      m.emit('op:state', { repoId: 1, state: null });
      return { head: mainHead(60) };
    },
    undo_peek: () => {
      if (s.deletedTag) return tagDeleteUndo(s.deletedTag);
      return s.rewordedBefore ? rewordUndo() : makeUndo(scenario !== 'empty');
    },
    undo_last: () => {
      if (s.rewordedBefore) {
        s.reworded = s.rewordedBefore;
        s.rewordedBefore = null;
        m.changed(['head', 'refs']);
        return { head: mainHead(60) };
      }
      if (s.deletedTag) {
        s.refs = { ...s.refs, tags: [s.deletedTag, ...s.refs.tags] };
        s.deletedTag = null;
        m.changed(['refs']);
        return { head: mainHead(60) };
      }
      return { head: mainHead(59) };
    },
  };
}

export function createMockTransport(): Transport {
  const params = new URLSearchParams(location.search);
  const scenario = params.get('scenario') ?? 'default';
  const listeners = new Map<EventName, Set<(p: unknown) => void>>();
  const emit = <N extends EventName>(name: N, payload: EventMap[N]) => {
    for (const l of listeners.get(name) ?? []) l(payload);
    dispatchEvent(name, payload as never);
  };
  const s = initialState(scenario);
  const m: Mock = {
    scenario, params, s, emit,
    sim: createDefaultDiffSim(),
    history: createHistorySim(),
    conflicts: createConflictSim(),
    changed: (kinds) => emit('repo:changed', { repoId: 1, kinds }),
  };

  const handlers: Handlers = {
    ...appHandlers(m), ...repoHandlers(m), ...historyHandlers(m), ...worktreeHandlers(m), ...mergeHandlers(),
    ...diffHandlers(m), ...stagingHandlers(m), ...discardHandlers(m), ...resolveHandlers(m), ...remoteHandlers(m),
    ...tagHandlers(m), ...refHandlers(m), ...rebaseHandlers(m),
  };

  const transport: Transport = {
    kind: 'mock',
    async invoke(command, args) {
      const h = handlers[command];
      if (!h) throw err('GIT_FAILED', `Mock: command " ${command} » not simulated`, { command });
      return h(args);
    },
    async listen(event, handler): Promise<Unlisten> {
      let set = listeners.get(event);
      if (!set) listeners.set(event, (set = new Set()));
      set.add(handler);
      return () => set.delete(handler);
    },
  };

  (window as unknown as { __mock: unknown }).__mock = {
    emit,
    scenario,
    advanceAutoFetch: (ms: number) => { autoFetch.advance(ms); },
    get state() {
      return { opState: s.opState, refs: s.refs, stashes: s.stashes, status: s.status };
    },
  };
  return transport;
}
