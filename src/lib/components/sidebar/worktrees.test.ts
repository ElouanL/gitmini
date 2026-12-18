// Sidebar "Worktrees": the section only exists once a second worktree does; rows say where each one is (branch, detached,
// locked, missing, operation); a branch checked out elsewhere is marked and goes to that worktree instead of failing.
import { render, screen, waitFor, within } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { whenIdle } from '$lib/activity';
import Sidebar from '$lib/components/sidebar/Sidebar.svelte';
import { ICONS } from '$lib/components/ui/icons';
import { refs } from '$lib/stores/refs.svelte';
import { repo } from '$lib/stores/repo.svelte';
import { activeSession } from '$lib/stores/session.svelte';
import { ui } from '$lib/stores/ui.svelte';
import { unwireEvents, wireEvents } from '$lib/stores/wiring';
import { makeMainWorktree, makeRepoInfo, makeWorktree, oid } from '$lib/test/fixtures';
import { resetAll } from '$lib/test/reset';
import { openTestRepo } from '../flows/test-support';
import '$lib/register-core';

const items = () => screen.queryAllByTestId('sidebar-worktree-item');
const login = makeWorktree();

beforeEach(() => resetAll({ keepRegistrations: true }));
afterEach(unwireEvents);

describe('section', () => {
  it('shows nothing while the repository has a single worktree', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree()] });
    render(Sidebar);
    expect(screen.queryByTestId('sidebar-worktrees-section')).toBeNull();
    expect(screen.queryAllByTestId('sidebar-branch-worktree')).toHaveLength(0);
  });

  it('names the others without the repository prefix they all share, and the main one in full', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login] });
    render(Sidebar);
    const [main, other] = items();
    expect(within(main!).getByText('gitmini-demo')).toBeInTheDocument();
    expect(within(other!).getByText('login', { selector: '.folder *' })).toBeInTheDocument();
    expect(other).toHaveAttribute('title', expect.stringContaining(login.path));
  });

  it('lists the main worktree first, with its branch, and marks the one that is open', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login] });
    render(Sidebar);
    expect(screen.getByTestId('sidebar-worktrees-count')).toHaveTextContent('(2)');
    const [main, other] = items();
    expect(main).toHaveAttribute('data-current', 'true');
    expect(main).toHaveAttribute('data-main', 'true');
    expect(within(main!).getByText('main', { selector: '.branch-name' })).toBeInTheDocument();
    expect(other).toHaveAttribute('data-current', 'false');
    expect(other).toHaveAttribute('data-path', login.path);
    expect(within(other!).getByText('feature/login')).toBeInTheDocument();
  });

  it('puts the branch first and the folder, in grey, after it; a row without a branch shows the folder alone', async () => {
    await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login, makeWorktree({ path: '/w/new', name: 'new', head: { branch: null, oid: null, detached: false, unborn: true } })],
    });
    render(Sidebar);
    const [main, other, unborn] = items();
    for (const [row, branch, folder] of [[main!, 'main', 'gitmini-demo'], [other!, 'feature/login', 'login']] as const) {
      const b = row.querySelector('.branch-name')!;
      const f = row.querySelector('.folder')!;
      expect(b).toHaveTextContent(branch);
      expect(f).toHaveTextContent(folder);
      expect(b.compareDocumentPosition(f) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      expect(f).not.toHaveClass('only');
    }
    expect(unborn!.querySelector('.branch-name')).toBeNull();
    expect(unborn!.querySelector('.folder')).toHaveClass('only');
  });

  it('draws a house for the main worktree and a tree for the others', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login] });
    render(Sidebar);
    const [main, other] = items();
    const icon = (row: HTMLElement) => row.querySelector('svg path')?.getAttribute('d');
    expect(icon(main!)).toBe(ICONS['worktree-main']);
    expect(icon(other!)).toBe(ICONS.worktree);
  });

  it("says how far the branch is from its upstream like the branch list does, and nothing when it is level, detached or missing", async () => {
    await openTestRepo({
      worktree_list: () => [
        makeMainWorktree(),
        login,
        makeWorktree({ path: '/w/x', name: 'scratch', head: { branch: 'topic', oid: oid(30), detached: false, unborn: false } }),
        makeWorktree({ path: '/w/det', name: 'det', head: { branch: null, oid: oid(0xabcdef), detached: true, unborn: false } }),
        // its folder is gone: that mark speaks first, the word "missing" of a gone upstream would be read as the same thing
        makeWorktree({ path: '/w/gone', name: 'gone', missing: true, head: { branch: 'topic', oid: oid(30), detached: false, unborn: false } }),
      ],
    });
    render(Sidebar);
    const [main, other, topic, det, gone] = items();
    expect(within(main!).getByTestId('sidebar-worktree-sync')).toHaveTextContent('↑1 ↓2');
    expect(within(other!).queryByTestId('sidebar-worktree-sync')).toBeNull(); // 0 ahead, 0 behind
    expect(within(topic!).getByTestId('sidebar-worktree-sync')).toHaveTextContent('missing'); // its remote branch is gone
    expect(within(det!).queryByTestId('sidebar-worktree-sync')).toBeNull();
    expect(within(gone!).queryByTestId('sidebar-worktree-sync')).toBeNull();
  });

  it('says detached, locked, missing and the operation in progress', async () => {
    await openTestRepo({
      worktree_list: () => [
        makeMainWorktree(),
        makeWorktree({ path: '/w/det', name: 'det', head: { branch: null, oid: oid(0xabcdef), detached: true, unborn: false } }),
        makeWorktree({ path: '/w/lock', name: 'lock', locked: 'on a usb stick' }),
        makeWorktree({ path: '/w/gone', name: 'gone', missing: true }),
        makeWorktree({ path: '/w/busy', name: 'busy', op: 'rebase' }),
      ],
    });
    render(Sidebar);
    const row = (name: string) => items().find((e) => e.dataset.path === `/w/${name}`)!;
    expect(within(row('det')).getByText(/^detached [0-9a-f]{7}$/)).toBeInTheDocument();
    expect(within(row('lock')).getByRole('img', { name: 'Locked: on a usb stick' })).toBeInTheDocument();
    expect(within(row('gone')).getByRole('img', { name: 'missing' })).toBeInTheDocument();
    expect(within(row('busy')).getByText('rebasing')).toBeInTheDocument();
  });

  it('a lock without a reason says only that it is locked', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), makeWorktree({ locked: '' })] });
    render(Sidebar);
    expect(screen.getByRole('img', { name: 'Locked' })).toHaveAttribute('title', 'Locked');
  });

  it('the filter narrows the worktrees by folder name and by branch', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login, makeWorktree({ path: '/w/x', name: 'scratch', head: { branch: 'topic', oid: oid(30), detached: false, unborn: false } })] });
    render(Sidebar);
    ui.setSidebarFilter('topic');
    await waitFor(() => expect(items().map((e) => e.dataset.path)).toEqual(['/w/x']));
    ui.setSidebarFilter('nomatch-anywhere');
    await waitFor(() => expect(screen.queryByTestId('sidebar-worktrees-section')).toBeNull());
  });
});

describe('opening', () => {
  const opens = (a: Record<string, unknown>) => makeRepoInfo({ id: 2, workdir: String(a.path), gitDir: `${String(a.path)}/.git`, name: 'gitmini-demo-login' });
  const folders = () => repo.tabs.map((tab) => tab.info?.workdir);

  it('a click does nothing; a double-click opens the worktree in place of the tab on screen; the current and a missing one do nothing', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login, makeWorktree({ path: '/w/gone', name: 'gone', missing: true })],
      repo_open: opens,
      repo_close: () => null,
    });
    render(Sidebar);
    const [main, other, gone] = items();
    await userEvent.dblClick(main!);
    await userEvent.dblClick(gone!);
    await userEvent.click(other!);
    await whenIdle();
    expect(fake.callsOf('repo_open')).toHaveLength(0);
    expect(repo.tabs).toHaveLength(1);
    await userEvent.dblClick(other!);
    await waitFor(() => expect(folders()).toEqual([login.path]));
    expect(fake.callsOf('repo_open').map((c) => c.args)).toEqual([{ path: login.path }]);
    expect(fake.callsOf('repo_close').map((c) => c.args)).toEqual([{ repoId: 1 }]);
    expect(activeSession.current).toBe(repo.tabs[0]);
  });

  it('Enter does what a double-click does', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login], repo_open: opens, repo_close: () => null });
    render(Sidebar);
    items()[1]!.focus();
    await userEvent.keyboard('{Enter}');
    await waitFor(() => expect(folders()).toEqual([login.path]));
  });

  it('tells in its tooltip that a double-click opens it here', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login] });
    render(Sidebar);
    expect(items()[1]).toHaveAttribute('title', `${login.path}\nDouble-click to open gitmini-demo-login here`);
  });

  it('a worktree that already has its tab is brought forward instead, and no tab closes', async () => {
    const fake = await openTestRepo({ worktree_list: () => [makeMainWorktree(), login], repo_open: opens, repo_close: () => null });
    await repo.open(login.path);
    repo.activate(repo.tabs[0]!);
    render(Sidebar);
    await userEvent.dblClick(items()[1]!);
    await whenIdle();
    expect(repo.tabs).toHaveLength(2);
    expect(activeSession.current.info?.workdir).toBe(login.path);
    expect(fake.callsOf('repo_close')).toHaveLength(0);
  });
});

describe('branches checked out elsewhere', () => {
  it('are marked with the worktree that holds them, and only those', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), login] });
    render(Sidebar);
    const marks = screen.getAllByTestId('sidebar-branch-worktree');
    expect(marks).toHaveLength(1);
    expect(marks[0]).toHaveAccessibleName(`Checked out in gitmini-demo-login: ${login.path}`);
    expect(marks[0]).toHaveAttribute('title', `Checked out in gitmini-demo-login: ${login.path}`);
    const row = marks[0]!.closest('[data-testid="sidebar-branch-item"]');
    expect(row).toHaveAttribute('data-ref', 'refs/heads/feature/login');
    // the current branch is held by this worktree itself: never marked
    expect(refs.worktreeOfBranch('main')).toBeNull();
    expect(refs.worktreeOfBranch('feature/login')?.path).toBe(login.path);
  });

  it('a detached worktree holds no branch', async () => {
    await openTestRepo({ worktree_list: () => [makeMainWorktree(), makeWorktree({ head: { branch: null, oid: oid(55), detached: true, unborn: false } })] });
    render(Sidebar);
    expect(screen.queryAllByTestId('sidebar-branch-worktree')).toHaveLength(0);
  });

  it('a double-click goes to that worktree, in place of the tab on screen, instead of a checkout git would refuse', async () => {
    const fake = await openTestRepo({
      worktree_list: () => [makeMainWorktree(), login],
      repo_open: (a) => makeRepoInfo({ id: 2, workdir: String(a.path), gitDir: `${String(a.path)}/.git`, name: 'gitmini-demo-login' }),
      repo_close: () => null,
    });
    render(Sidebar);
    const row = screen.getAllByTestId('sidebar-branch-item').find((e) => e.dataset.ref === 'refs/heads/feature/login')!;
    await userEvent.dblClick(row);
    await whenIdle();
    expect(fake.callsOf('repo_open').map((c) => c.args)).toEqual([{ path: login.path }]);
    await waitFor(() => expect(repo.tabs.map((tab) => tab.info?.workdir)).toEqual([login.path])); // in place of the tab on screen, like the worktree row
    expect(fake.callsOf('branch_checkout')).toHaveLength(0);
  });
});

describe('refresh', () => {
  it('the list is read again when refs change, and the marks follow', async () => {
    let list = [makeMainWorktree(), login];
    const fake = await openTestRepo({ worktree_list: () => list });
    wireEvents();
    render(Sidebar);
    expect(screen.getAllByTestId('sidebar-branch-worktree')).toHaveLength(1);
    const before = fake.callsOf('worktree_list').length;
    list = [makeMainWorktree()];
    fake.emit('repo:changed', { repoId: 1, kinds: ['refs'] });
    await whenIdle();
    await waitFor(() => expect(fake.callsOf('worktree_list').length).toBeGreaterThan(before));
    await waitFor(() => expect(screen.queryAllByTestId('sidebar-branch-worktree')).toHaveLength(0));
    expect(screen.queryByTestId('sidebar-worktrees-section')).toBeNull();
  });
});
