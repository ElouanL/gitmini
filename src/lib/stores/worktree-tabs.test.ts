// Worktrees of one repository: when two tabs are siblings, where a new tab goes, and what a tab says about its branch.
import { render, screen } from '@testing-library/svelte';
import { beforeEach, describe, expect, it } from 'vitest';
import { whenIdle } from '../activity';
import RepoTabs from '../components/toolbar/RepoTabs.svelte';
import { installErrorRouting } from '../errors/handle';
import { createFakeTransport } from '../test/fake-transport';
import { makeLogPage, makeRefs, makeRepoInfo, makeStatus, makeUndo, oid } from '../test/fixtures';
import { resetAll } from '../test/reset';
import { repo } from './repo.svelte';
import { headLabel, insertionIndex, sameRepository, worktreeLabel } from './worktree-tabs';

/** A repository at `/<name>` whose shared folder is `/main/.git`, linked unless it is `main`. */
const wt = (id: number, name: string) => makeRepoInfo({
  id, workdir: `/${name}`, name,
  gitDir: name === 'main' ? '/main/.git' : `/main/.git/worktrees/${name}`, commonDir: '/main/.git',
  head: { branch: name === 'main' ? 'main' : `feat/${name}`, oid: oid(id), detached: false, unborn: false },
});
const alone = (id: number, name: string) => makeRepoInfo({
  id, workdir: `/${name}`, name, gitDir: `/${name}/.git`, commonDir: `/${name}/.git`,
});

const HEADS: Record<number, string> = { 1: 'solo', 2: 'main', 3: 'feat/a' };

beforeEach(() => resetAll({ keepRegistrations: true }));

describe('sameRepository', () => {
  it('worktrees that share the common folder are siblings', () => {
    expect(sameRepository(wt(1, 'main'), wt(2, 'a'))).toBe(true);
    expect(sameRepository(wt(2, 'a'), wt(3, 'b'))).toBe(true);
  });
  it('unrelated repositories, and one repository with itself, are not', () => {
    expect(sameRepository(alone(1, 'x'), alone(2, 'y'))).toBe(false);
    expect(sameRepository(wt(2, 'a'), wt(2, 'a'))).toBe(false);
    expect(sameRepository(wt(2, 'a'), null)).toBe(false);
  });
  it('two plain repositories repeating the same shared folder are not siblings (neither is linked)', () => {
    const a = makeRepoInfo({ id: 1, workdir: '/a' });
    const b = makeRepoInfo({ id: 2, workdir: '/b' });
    expect(a.commonDir).toBe(b.commonDir);
    expect(sameRepository(a, b)).toBe(false);
  });
});

describe('insertionIndex', () => {
  const open = [alone(1, 'x'), wt(2, 'main'), alone(3, 'y'), wt(4, 'a')];
  it('goes right after the last sibling', () => {
    expect(insertionIndex(open, wt(5, 'b'))).toBe(4);
    expect(insertionIndex(open.slice(0, 3), wt(5, 'b'))).toBe(2);
  });
  it('goes to the end without a sibling', () => {
    expect(insertionIndex(open, alone(5, 'z'))).toBe(4);
    expect(insertionIndex([], alone(5, 'z'))).toBe(0);
  });
});

describe('headLabel', () => {
  const d = (o: string) => `detached ${o}`;
  it('names the branch, or the short commit when detached, or nothing', () => {
    expect(headLabel({ branch: 'main', oid: oid(1), detached: false, unborn: false }, d)).toBe('main');
    expect(headLabel({ branch: null, oid: 'abcdef1234567890'.padEnd(40, '0'), detached: true, unborn: false }, d)).toBe('detached abcdef1');
    expect(headLabel({ branch: null, oid: null, detached: false, unborn: true }, d)).toBeNull();
    expect(headLabel(null, d)).toBeNull();
  });
});

describe('worktreeLabel', () => {
  const main = { name: 'app', isMain: true };
  const all = [main, { name: 'app-login', isMain: false }, { name: 'application', isMain: false }, { name: 'scratch', isMain: false }, { name: 'app-', isMain: false }];
  it('drops the repository prefix when a separator follows it', () => {
    expect(worktreeLabel(all[1]!, all)).toBe('login');
    expect(worktreeLabel({ name: 'app_fix.2', isMain: false }, all)).toBe('fix.2');
  });
  it('keeps the whole name otherwise: the main one, no separator, an unrelated name, nothing left', () => {
    expect(worktreeLabel(main, all)).toBe('app');
    expect(worktreeLabel(all[2]!, all)).toBe('application');
    expect(worktreeLabel(all[3]!, all)).toBe('scratch');
    expect(worktreeLabel(all[4]!, all)).toBe('app-');
  });
  it('keeps the name when there is no main worktree to take the prefix from (bare repository)', () => {
    expect(worktreeLabel({ name: 'app-login', isMain: false }, [{ name: 'app-login', isMain: false }])).toBe('app-login');
  });
});

describe('tabs', () => {
  function open() {
    installErrorRouting();
    return createFakeTransport({
      // Each repository answers with its own HEAD, as the backend does.
      log_page: () => makeLogPage(), refs_list: (a) => ({ ...makeRefs(), head: { kind: 'branch', name: HEADS[Number(a.repoId)] ?? 'main' } }), remote_list: () => [], stash_list: () => [],
      worktree_list: () => [], status_get: () => makeStatus({ files: [] }), undo_peek: () => makeUndo(false),
    }).install();
  }

  it('a worktree opens next to its siblings, not at the end', async () => {
    open();
    repo.adopt(wt(1, 'main'));
    repo.adopt(alone(2, 'other'));
    repo.adopt(wt(3, 'a'));
    await whenIdle();
    expect(repo.tabs.map((tab) => tab.info?.name)).toEqual(['main', 'a', 'other']);
  });

  it('siblings show their branch; a repository on its own shows none', async () => {
    open();
    repo.adopt(alone(1, 'solo'));
    await whenIdle();
    render(RepoTabs);
    expect(screen.queryAllByTestId('repo-tab-branch')).toHaveLength(0);
    repo.adopt(wt(2, 'main'));
    repo.adopt(wt(3, 'a'));
    await whenIdle();
    const tabs = screen.getAllByTestId('repo-tab');
    expect(tabs.map((tab) => tab.querySelector('[data-testid="repo-tab-branch"]')?.textContent ?? null)).toEqual([null, 'main', 'feat/a']);
  });
});
