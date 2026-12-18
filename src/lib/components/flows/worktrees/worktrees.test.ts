// Worktree flows: creation (folder follows the branch, refusals under their field), removal (never forced: changes are
// stashed first), cleanup of stale entries, and the menu entries that open them.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeAll, beforeEach, describe, expect, it } from 'vitest';
import DialogHost from '$lib/components/dialogs-base/DialogHost.svelte';
import '$lib/components/dialogs-base/register';
import { openDialog, preloadDialog } from '$lib/dialogs/registry';
import type { AppError, BranchCompare, WorktreeInfo } from '$lib/ipc/types';
import { resolveMenu } from '$lib/menus/registry';
import { refs } from '$lib/stores/refs.svelte';
import { repo } from '$lib/stores/repo.svelte';
import { toast } from '$lib/stores/toast.svelte';
import { makeRefs, makeMainWorktree, makeRepoInfo, makeWorktree, makeWorktreeChanges } from '$lib/test/fixtures';
import { resetAll } from '$lib/test/reset';
import { openTestRepo, oid } from '../test-support';
import '../merge/register';
import './register';

const tid = (id: string) => screen.getByTestId(id);
const maybe = (id: string) => screen.queryByTestId(id);
const err = (code: string, details: Record<string, unknown> = {}, message = 'refused'): AppError => ({ code, message, details }) as AppError;

const main = makeMainWorktree();
const login = makeWorktree();
const created = makeWorktree({ path: '/Users/demo/dev/gitmini-demo-topic', name: 'gitmini-demo-topic', head: { branch: 'topic2', oid: 'a'.repeat(40), detached: false, unborn: false } });

beforeAll(async () => {
  await Promise.all(['worktree-add-dialog', 'worktree-remove-dialog', 'worktree-prune-dialog', 'merge-dialog'].map((id) => preloadDialog(id)));
}, 30_000);

beforeEach(() => resetAll({ keepRegistrations: true }));

describe('worktree-add-dialog', () => {
  it('proposes a folder next to the main worktree that follows the branch name, until it is edited', async () => {
    await openTestRepo({ worktree_list: () => [main, login] });
    render(DialogHost);
    void openDialog('worktree-add-dialog', {});
    const path = (await screen.findByTestId('worktree-add-path-input')) as HTMLInputElement;
    expect(path.value).toBe('/Users/demo/dev/gitmini-demo');
    expect(tid('worktree-add-submit-btn')).toBeDisabled();

    await userEvent.type(tid('worktree-add-name-input'), 'my topic');
    expect(path.value).toBe('/Users/demo/dev/gitmini-demo-my-topic');
    expect(tid('worktree-add-submit-btn')).toBeEnabled();

    await userEvent.clear(path);
    await userEvent.type(path, '/elsewhere/wt');
    await userEvent.type(tid('worktree-add-name-input'), 'x');
    expect(path.value).toBe('/elsewhere/wt');
  });

  it('creates the worktree on a new branch from HEAD, then opens it in a tab', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [main, login],
      worktree_add: () => created,
      repo_open: (a) => makeRepoInfo({ id: 2, workdir: String(a.path), name: 'gitmini-demo-topic' }),
    });
    render(DialogHost);
    const done = openDialog('worktree-add-dialog', {});
    await userEvent.type(await screen.findByTestId('worktree-add-name-input'), 'topic2');
    await userEvent.click(tid('worktree-add-submit-btn'));
    await waitFor(() => expect(fake.callsOf('worktree_add')).toHaveLength(1));
    expect(fake.callsOf('worktree_add')[0]!.args).toEqual({
      repoId: 1, path: '/Users/demo/dev/gitmini-demo-topic2', target: { kind: 'new-branch', name: 'topic2' },
    });
    expect(await done).toBe(true);
    await waitFor(() => expect(fake.callsOf('repo_open').at(-1)?.args.path).toBe(created.path));
    expect(toast.items.at(-1)?.message).toBe('Worktree gitmini-demo-topic created');
  });

  it('starts from a chosen ref, and lists the remote branches too', async () => {
    const fake = await openTestRepo({ worktree_list: () => [main], worktree_add: () => created, repo_open: () => makeRepoInfo({ id: 2 }) });
    await refs.reloadRefs();
    render(DialogHost);
    void openDialog('worktree-add-dialog', { name: 'feature/login', startPoint: 'origin/feature/login' });
    const start = (await screen.findByTestId('worktree-add-start-select')) as HTMLSelectElement;
    expect(start.value).toBe('origin/feature/login');
    expect([...start.options].map((o) => o.value)).toEqual(expect.arrayContaining(['', 'main', 'fix/typo', 'origin/main']));
    expect((tid('worktree-add-name-input') as HTMLInputElement).value).toBe('feature/login');
    await userEvent.click(tid('worktree-add-submit-btn'));
    await waitFor(() => expect(fake.callsOf('worktree_add')[0]?.args.target).toEqual({ kind: 'new-branch', name: 'feature/login', startPoint: 'origin/feature/login' }));
  });

  it('offers only the branches that no worktree has checked out when starting from an existing one', async () => {
    const fake = await openTestRepo({ worktree_list: () => [main, login], worktree_add: () => created, repo_open: () => makeRepoInfo({ id: 2 }) });
    await refs.reloadRefs();
    render(DialogHost);
    void openDialog('worktree-add-dialog', { branch: 'fix/typo' });
    const select = (await screen.findByTestId('worktree-add-branch-select')) as HTMLSelectElement;
    // not `main` (this worktree's HEAD), not `feature/login` (checked out in the other worktree)
    expect([...select.options].map((o) => o.value)).toEqual(['fix/typo', 'topic']);
    expect(select.value).toBe('fix/typo');
    expect((tid('worktree-add-path-input') as HTMLInputElement).value).toBe('/Users/demo/dev/gitmini-demo-fix-typo');
    await userEvent.click(tid('worktree-add-submit-btn'));
    await waitFor(() => expect(fake.callsOf('worktree_add')[0]?.args.target).toEqual({ kind: 'branch', name: 'fix/typo' }));
  });

  it('refuses a relative folder without asking the backend', async () => {
    const fake = await openTestRepo({ worktree_list: () => [main] });
    render(DialogHost);
    void openDialog('worktree-add-dialog', {});
    await userEvent.type(await screen.findByTestId('worktree-add-name-input'), 'x');
    const path = tid('worktree-add-path-input');
    await userEvent.clear(path);
    await userEvent.type(path, 'relative/dir');
    await userEvent.click(tid('worktree-add-submit-btn'));
    expect(tid('worktree-add-path-error')).toHaveTextContent('absolute');
    expect(fake.callsOf('worktree_add')).toHaveLength(0);
  });

  it('shows the backend refusals under the field they concern and stays open', async () => {
    const fake = await openTestRepo({ worktree_list: () => [main] });
    render(DialogHost);
    const done = openDialog('worktree-add-dialog', {});
    await userEvent.type(await screen.findByTestId('worktree-add-name-input'), 'x');
    fake.reject('worktree_add', err('ALREADY_EXISTS', { what: 'path', reason: 'not-empty', path: '/Users/demo/dev/gitmini-demo-x' }));
    await userEvent.click(tid('worktree-add-submit-btn'));
    expect(await screen.findByTestId('worktree-add-path-error')).toHaveTextContent('already exists and is not an empty folder');
    expect(maybe('worktree-add-dialog')).not.toBeNull();

    // editing the field clears it; a name that is taken is shown under the name
    await userEvent.type(tid('worktree-add-path-input'), '2');
    expect(maybe('worktree-add-path-error')).toBeNull();
    fake.reject('worktree_add', err('ALREADY_EXISTS', { what: 'branch', name: 'x' }, 'The branch "x" already exists.'));
    await userEvent.click(tid('worktree-add-submit-btn'));
    expect(await screen.findByTestId('worktree-add-error')).toHaveTextContent('The branch "x" already exists.');
    await userEvent.click(tid('worktree-add-cancel-btn'));
    expect(await done).toBeUndefined();
  });
});

describe('worktree-remove-dialog', () => {
  it('removes a clean worktree without stashing, closes its tab and says so', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [main, login],
      worktree_changes: () => [makeWorktreeChanges({ files: 0, staged: 0, unstaged: 0, paths: [] })],
      worktree_remove: () => ({ stashed: false }),
      repo_close: () => null,
    });
    repo.adopt(makeRepoInfo({ id: 2, workdir: login.path, name: login.name }));
    repo.activate(repo.tabs[0]!);
    await refs.reloadWorktrees();
    render(DialogHost);
    const done = openDialog('worktree-remove-dialog', { path: login.path });
    const submit = await screen.findByTestId('worktree-remove-submit-btn');
    await waitFor(() => expect(submit).toBeEnabled());
    expect(submit).toHaveTextContent('Remove');
    expect(tid('worktree-remove-body')).toHaveTextContent(login.path);
    expect(maybe('worktree-remove-dirty')).toBeNull();
    await userEvent.click(submit);
    await waitFor(() => expect(fake.callsOf('worktree_remove')).toHaveLength(1));
    expect(fake.callsOf('worktree_remove')[0]!.args).toEqual({ repoId: 1, path: login.path, stashChanges: false });
    expect(await done).toBe(true);
    await waitFor(() => expect(repo.tabs.some((tab) => tab.info?.workdir === login.path)).toBe(false));
    expect(toast.items.at(-1)?.message).toBe('Worktree gitmini-demo-login removed');
  });

  it('says how many files have changes and stashes them before removing', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [main, login],
      worktree_changes: () => [makeWorktreeChanges()],
      worktree_remove: () => ({ stashed: true }),
      stash_list: () => [],
    });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-remove-dialog', { path: login.path });
    expect(await screen.findByTestId('worktree-remove-dirty')).toHaveTextContent('3 files have changes');
    const submit = tid('worktree-remove-submit-btn');
    await waitFor(() => expect(submit).toBeEnabled());
    expect(submit).toHaveTextContent('Stash changes and remove');
    await userEvent.click(submit);
    await waitFor(() => expect(fake.callsOf('worktree_remove')[0]?.args.stashChanges).toBe(true));
    await waitFor(() => expect(toast.items.at(-1)?.message).toMatch(/changes are in the stash/));
  });

  it("says what goes with the folder: the worktree's Recovery list", async () => {
    await openTestRepo({
      worktree_list: () => [main, login],
      worktree_changes: () => [makeWorktreeChanges({ files: 0, staged: 0, unstaged: 0, paths: [], discarded: 2 })],
    });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-remove-dialog', { path: login.path });
    expect(await screen.findByTestId('worktree-remove-discarded')).toHaveTextContent('2 discarded files');
  });

  it('says nothing about Recovery when that list is empty', async () => {
    await openTestRepo({ worktree_list: () => [main, login], worktree_changes: () => [makeWorktreeChanges({ files: 0, staged: 0, unstaged: 0, paths: [] })] });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-remove-dialog', { path: login.path });
    await waitFor(() => expect(tid('worktree-remove-submit-btn')).toBeEnabled());
    expect(screen.queryByTestId('worktree-remove-discarded')).toBeNull();
  });

  it('does not let it go before the check ran, and falls back to the backend refusal when it changed meanwhile', async () => {
    // The store's own reload of the counters answers at once; only the dialog's question is held back.
    let hold = false;
    let release!: () => void;
    const fake = await openTestRepo({
      worktree_list: () => [main, login],
      worktree_changes: () => (hold
        ? new Promise((res) => { release = () => res([makeWorktreeChanges({ files: 0, staged: 0, unstaged: 0, paths: [] })]); })
        : []),
      worktree_remove: () => { throw err('DIRTY_WORKTREE', { files: 2 }); },
    });
    await refs.reloadWorktrees();
    hold = true;
    render(DialogHost);
    void openDialog('worktree-remove-dialog', { path: login.path });
    expect(await screen.findByTestId('worktree-remove-checking')).toBeInTheDocument();
    expect(tid('worktree-remove-submit-btn')).toBeDisabled();
    release();
    await waitFor(() => expect(tid('worktree-remove-submit-btn')).toBeEnabled());
    await userEvent.click(tid('worktree-remove-submit-btn'));
    // someone edited a file between the check and the click: the dialog now offers the stash instead of failing
    expect(await screen.findByTestId('worktree-remove-dirty')).toHaveTextContent('2 files have changes');
    expect(tid('worktree-remove-submit-btn')).toHaveTextContent('Stash changes and remove');
    expect(fake.callsOf('worktree_remove')).toHaveLength(1);
    expect(maybe('worktree-remove-dialog')).not.toBeNull();
  });

  it('explains a refusal in the dialog and keeps it open', async () => {
    await openTestRepo({
      worktree_list: () => [main, login],
      worktree_changes: () => [],
      worktree_remove: () => { throw err('INVALID_ARGUMENT', { field: 'path', reason: 'locked', lockReason: 'usb stick' }); },
    });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-remove-dialog', { path: login.path });
    await waitFor(() => expect(tid('worktree-remove-submit-btn')).toBeEnabled());
    await userEvent.click(tid('worktree-remove-submit-btn'));
    expect(await screen.findByTestId('worktree-remove-error')).toHaveTextContent('locked (usb stick)');
    expect(maybe('worktree-remove-dialog')).not.toBeNull();
  });
});

describe('worktree-prune-dialog', () => {
  const gone = makeWorktree({ path: '/Volumes/x/gone', name: 'gone', missing: true });
  const usb = makeWorktree({ path: '/Volumes/x/usb', name: 'usb', missing: true, locked: 'on a stick' });

  it('lists what will be forgotten (not the locked ones) and does it', async () => {
    const fake = await openTestRepo({ worktree_list: () => [main, gone, usb], worktree_prune: () => ({ pruned: [gone] }) });
    await refs.reloadWorktrees();
    render(DialogHost);
    const done = openDialog('worktree-prune-dialog', {});
    const list = await screen.findByTestId('worktree-prune-list');
    expect(within(list).getAllByRole('listitem')).toHaveLength(1);
    expect(list).toHaveTextContent('/Volumes/x/gone');
    expect(list).not.toHaveTextContent('usb');
    await userEvent.click(tid('worktree-prune-submit-btn'));
    await waitFor(() => expect(fake.callsOf('worktree_prune')).toHaveLength(1));
    expect(await done).toBe(true);
    expect(toast.items.at(-1)?.message).toBe('1 stale worktree cleaned up');
  });

  it('has nothing to do when no entry is stale', async () => {
    await openTestRepo({ worktree_list: () => [main, login] });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-prune-dialog', {});
    expect(await screen.findByTestId('worktree-prune-none')).toBeInTheDocument();
    expect(tid('worktree-prune-submit-btn')).toBeDisabled();
  });

  it('shows why the backend refused (a detached commit no ref holds)', async () => {
    await openTestRepo({
      worktree_list: () => [main, gone],
      worktree_prune: () => { throw err('INVALID_ARGUMENT', { reason: 'unreachable-head' }, 'It would lose a commit.'); },
    });
    await refs.reloadWorktrees();
    render(DialogHost);
    void openDialog('worktree-prune-dialog', {});
    await userEvent.click(await screen.findByTestId('worktree-prune-submit-btn'));
    expect(await screen.findByTestId('worktree-prune-error')).toHaveTextContent('It would lose a commit.');
  });
});

describe('menus', () => {
  const ids = (target: Parameters<typeof resolveMenu>[0]) => resolveMenu(target).map((i) => i.id);

  it('a worktree: open and remove only where they apply, prune only on a stale entry', async () => {
    await openTestRepo({ worktree_list: () => [main, login] });
    await refs.reloadWorktrees();
    expect(ids({ menu: 'worktree', worktree: login })).toEqual(['worktree-open', 'worktree-merge', 'copy-path', 'worktree-remove']);
    expect(ids({ menu: 'worktree', worktree: main })).toEqual(['copy-path']);
    const stale = makeWorktree({ missing: true });
    expect(ids({ menu: 'worktree', worktree: stale })).toEqual(['copy-path', 'worktree-prune']);
    // a locked one is shown but greyed: git needs it unlocked first
    const locked = resolveMenu({ menu: 'worktree', worktree: makeWorktree({ locked: '' }) }).find((i) => i.id === 'worktree-remove');
    expect(locked?.disabled).toBe(true);
  });

  it('Merge is offered where the worktree has a branch to merge, and greyed while an operation runs there', async () => {
    await openTestRepo({ worktree_list: () => [main, login] });
    await refs.reloadWorktrees();
    const merge = (w: WorktreeInfo) => resolveMenu({ menu: 'worktree', worktree: w }).find((i) => i.id === 'worktree-merge');
    expect(merge(login)?.label).toBe('Merge "feature/login" in "main"');
    expect(merge(login)?.disabled).toBe(false);
    expect(merge(main)).toBeUndefined(); // this worktree: nothing to merge into itself
    expect(merge(makeWorktree({ head: { branch: null, oid: oid('1'), detached: true, unborn: false } }))).toBeUndefined();
    expect(merge(makeWorktree({ head: { branch: 'fresh', oid: null, detached: false, unborn: true } }))).toBeUndefined();
    expect(merge(makeWorktree({ missing: true }))).toBeUndefined();
    expect(merge(makeWorktree({ op: 'rebase' }))?.disabled).toBe(true);
  });

  it('Merge opens the merge dialog on the branch of the worktree', async () => {
    const compare: BranchCompare = {
      branchOid: oid('1'), targetOid: oid('2'), mergeBase: oid('3'), ahead: 0, behind: 2, commits: [], merges: 0, pushed: 0, dirty: false,
      defaultMergeMessage: "Merge branch 'feature/login' into main",
    };
    const fake = await openTestRepo({ worktree_list: () => [main, login], branch_compare: () => compare });
    await refs.reloadWorktrees();
    render(DialogHost);
    void resolveMenu({ menu: 'worktree', worktree: login }).find((i) => i.id === 'worktree-merge')!.run(); // settles when the dialog closes
    expect(await screen.findByTestId('merge-summary')).toHaveTextContent('Merge "feature/login" (2 commits) in "main"');
    expect(fake.callsOf('branch_compare')[0]!.args).toEqual({ repoId: 1, branch: null, target: 'feature/login' });
    expect(maybe('merge-worktree-note')).toBeNull(); // nothing uncommitted there
  });

  it('a branch can be checked out in a new worktree unless one already holds it', async () => {
    await openTestRepo({ worktree_list: () => [main, login] });
    await refs.reloadRefs();
    await refs.reloadWorktrees();
    const [head, held, free] = [makeRefs().local[0]!, makeRefs().local[1]!, makeRefs().local[2]!];
    expect(ids({ menu: 'branch', branch: head })).not.toContain('worktree-add');
    expect(ids({ menu: 'branch', branch: held })).not.toContain('worktree-add');
    expect(ids({ menu: 'branch', branch: free })).toContain('worktree-add');
    expect(ids({ menu: 'remote-branch', branch: makeRefs().remote[0]! })).toContain('worktree-add');
  });
});
