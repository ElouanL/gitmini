// What the other worktrees have changed: the counters the backend gives (`worktree_changes`), kept fresh on focus and every
// 15 s, and the WIP lines the graph draws from them. A worktree that has a tab is read from that tab's live status instead.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { whenIdle } from '../activity';
import { openTestRepo } from '../components/flows/test-support';
import type { WorktreeChanges } from '../ipc/types';
import { makeMainWorktree, makeRepoInfo, makeStatus, makeWorktree, makeWorktreeChanges } from '../test/fixtures';
import { resetAll } from '../test/reset';
import { refs } from './refs.svelte';
import { repo } from './repo.svelte';
import { unwireEvents, wireEvents, WORKTREE_CHANGES_POLL_MS } from './wiring';
import { otherWips, wipCounts } from './worktree-wip';

const LOGIN = '/Users/demo/dev/gitmini-demo-login';
const FIX = '/Users/demo/dev/gitmini-demo-fix';
const login = makeWorktree();
const fix = makeWorktree({ path: FIX, name: 'gitmini-demo-fix', head: { branch: 'fix/typo', oid: 'b'.repeat(40), detached: false, unborn: false } });
const gone = makeWorktree({ path: '/w/gone', name: 'gone', missing: true });

beforeEach(() => resetAll({ keepRegistrations: true }));
afterEach(() => {
  unwireEvents();
  vi.useRealTimers();
});

describe('wipCounts', () => {
  it('is the backend counters for a worktree without a tab, and nothing for the current one, a missing one or an unknown one', () => {
    refs.worktrees = [makeMainWorktree(), login, fix, gone];
    refs.worktreeChanges = { [LOGIN]: makeWorktreeChanges({ files: 3, staged: 1, unstaged: 2, conflicts: 0 }), '/w/gone': makeWorktreeChanges({ path: '/w/gone' }) };
    expect(wipCounts(login, refs)).toEqual({ files: 3, staged: 1, unstaged: 2, conflicts: 0 });
    expect(wipCounts(makeMainWorktree(), refs)).toBeNull(); // the current worktree is the WIP line itself
    expect(wipCounts(gone, refs)).toBeNull(); // folder gone: nothing to count even if a stale answer is around
    expect(wipCounts(fix, refs)).toBeNull(); // not asked yet
  });

  it('prefers the live status of its own tab over the counters, and counts each kind of change', async () => {
    await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login],
      worktree_changes: () => [makeWorktreeChanges({ files: 9, staged: 9, unstaged: 9 })],
      repo_open: (a) => makeRepoInfo({ id: 2, workdir: String(a.path), gitDir: `${String(a.path)}/.git`, name: 'gitmini-demo-login' }),
      status_get: () => makeStatus(),
    });
    expect(wipCounts(login, refs)).toMatchObject({ files: 9 });
    await repo.open(LOGIN);
    await whenIdle();
    // makeStatus(): 3 files, 1 of them staged, 2 not
    expect(wipCounts(login, refs)).toEqual({ files: 3, staged: 1, unstaged: 2, conflicts: 0 });
  });
});

describe('otherWips', () => {
  it('lists the worktrees that have changes, in the order of the list, named without the shared prefix', () => {
    refs.worktrees = [makeMainWorktree(), login, fix, gone];
    refs.worktreeChanges = {
      [FIX]: makeWorktreeChanges({ path: FIX, files: 1, staged: 0, unstaged: 1 }),
      [LOGIN]: makeWorktreeChanges({ files: 3, staged: 1, unstaged: 2 }),
    };
    expect(otherWips(refs)).toEqual([
      { path: LOGIN, name: 'login', headOid: login.head.oid, files: 3, staged: 1, unstaged: 2, conflicts: 0 },
      { path: FIX, name: 'fix', headOid: fix.head.oid, files: 1, staged: 0, unstaged: 1, conflicts: 0 },
    ]);
  });

  it('skips a clean worktree and one whose counters are not known yet', () => {
    refs.worktrees = [makeMainWorktree(), login, fix];
    refs.worktreeChanges = { [LOGIN]: makeWorktreeChanges({ files: 0, staged: 0, unstaged: 0, paths: [] }) };
    expect(otherWips(refs)).toEqual([]);
  });
});

describe('the store', () => {
  const answer = (paths: string[]): WorktreeChanges[] => paths.map((path) => makeWorktreeChanges({ path }));

  it('asks for the counters of the other worktrees when the list arrives, and leaves the current and missing ones out', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login, fix, gone],
      worktree_changes: (a) => answer(a.paths as string[]),
    });
    expect(fake.callsOf('worktree_changes').map((c) => c.args)).toEqual([{ repoId: 1, paths: [LOGIN, FIX] }]);
    expect(Object.keys(refs.worktreeChanges)).toEqual([LOGIN, FIX]);
  });

  it('never asks while the repository has a single worktree, and drops stale counters', async () => {
    const fake = await openTestRepo({ worktree_list: () => [makeMainWorktree()], worktree_changes: () => [] });
    expect(fake.callsOf('worktree_changes')).toHaveLength(0);
    refs.worktreeChanges = { [LOGIN]: makeWorktreeChanges() };
    await refs.reloadWorktrees();
    expect(refs.worktreeChanges).toEqual({});
  });

  it('a failing read is quiet and keeps the previous counters', async () => {
    let fail = false;
    const fake = await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login],
      worktree_changes: (a) => {
        if (fail) throw { code: 'GIT_FAILED', message: 'boom', details: {} };
        return answer(a.paths as string[]);
      },
    });
    expect(refs.worktreeChanges[LOGIN]).toBeDefined();
    fail = true;
    await refs.reloadWorktreeChanges();
    await whenIdle();
    expect(fake.callsOf('worktree_changes')).toHaveLength(2);
    expect(refs.worktreeChanges[LOGIN]).toBeDefined();
    expect(document.querySelector('[data-testid="toast"]')).toBeNull();
  });

  it('reset forgets the counters', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login], worktree_changes: (a) => answer(a.paths as string[]) });
    expect(Object.keys(refs.worktreeChanges)).toHaveLength(1);
    refs.reset();
    expect(refs.worktreeChanges).toEqual({});
  });
});

describe('keeping them fresh', () => {
  const setup = async () => {
    const fake = await openTestRepo({ worktree_list: () => [makeMainWorktree(), login], worktree_changes: (a) => (a.paths as string[]).map((path) => makeWorktreeChanges({ path })) });
    wireEvents();
    fake.calls.length = 0;
    return fake;
  };
  const count = (fake: Awaited<ReturnType<typeof setup>>) => fake.callsOf('worktree_changes').length;

  it('reads them again when the window gets the focus', async () => {
    const fake = await setup();
    window.dispatchEvent(new Event('focus'));
    await whenIdle();
    expect(count(fake)).toBe(1);
  });

  it('reads them again every 15 s, and not once the events are unwired', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] });
    const fake = await setup();
    vi.advanceTimersByTime(WORKTREE_CHANGES_POLL_MS * 2);
    await whenIdle();
    expect(count(fake)).toBeGreaterThanOrEqual(1);
    const before = count(fake);
    unwireEvents();
    vi.advanceTimersByTime(WORKTREE_CHANGES_POLL_MS * 4);
    await whenIdle();
    expect(count(fake)).toBe(before);
    window.dispatchEvent(new Event('focus'));
    await whenIdle();
    expect(count(fake)).toBe(before);
  });

  it('stays quiet while the window is hidden, and with a single worktree', async () => {
    const fake = await setup();
    const vis = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    window.dispatchEvent(new Event('focus'));
    await whenIdle();
    expect(count(fake)).toBe(0);
    vis.mockRestore();
    refs.worktrees = [makeMainWorktree()];
    window.dispatchEvent(new Event('focus'));
    await whenIdle();
    expect(count(fake)).toBe(0);
  });
});
