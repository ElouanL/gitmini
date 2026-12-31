// After a commit: the central diff of a change the commit took is closed, so the graph shows again (05 "Commit").
// A failed commit closes nothing; a file that still has changes, another view and another tab keep theirs.
import { screen } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it } from 'vitest';
import { whenIdle } from '$lib/activity';
import type { DiffSource } from '$lib/ipc/types';
import { activeSession } from '$lib/stores/session.svelte';
import { repo } from '$lib/stores/repo.svelte';
import { status, statusFor } from '$lib/stores/status.svelte';
import { ui, uiFor } from '$lib/stores/ui.svelte';
import { makeRepoInfo, oid } from '$lib/test/fixtures';
import '$lib/register-core';
import '../../dialogs-base/register';
import '../../wt/register';
import WtPanel from '../../wt/WtPanel.svelte';
import { file, mountWithDialogs, setup, snapshot } from '../../wt/__tests__/helpers';
import { openTestRepo } from '../../flows/test-support';
import { commitForm, commitFormFor } from '../form-state.svelte';
import type { FakeTransport } from '$lib/test/fake-transport';

let fake: FakeTransport;
const tid = (id: string) => screen.getByTestId(id);
const STAGED: DiffSource = { kind: 'staged' };
const UNSTAGED: DiffSource = { kind: 'unstaged' };
const staged = (p = 'a.txt') => file(p, { staged: 'modified' });
const done = (files = [] as ReturnType<typeof file>[]) => ({ oid: oid(99), status: snapshot(files) });
const view = (path: string, source: DiffSource) => ({ path, source });

async function commit(summary = 'feat: x'): Promise<void> {
  commitForm.summary = summary;
  await userEvent.click(tid('commit-submit-btn'));
  await whenIdle();
}

beforeEach(() => {
  fake = setup();
});

describe('a successful commit closes the diff of what it took', () => {
  it('the staged diff of the committed file: back to the graph', async () => {
    fake = setup({ commit_create: () => done() }, [staged()]);
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('a.txt', STAGED));
    await commit();
    expect(fake.callsOf('commit_create')).toHaveLength(1);
    expect(ui.centerIsGraph).toBe(true);
  });

  it('amend with the staged change: the same', async () => {
    fake = setup({ commit_create: () => done() }, [staged()]);
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('a.txt', STAGED));
    commitForm.amend = true;
    await commit('feat: reworded');
    expect(fake.callsOf('commit_create')[0]!.args).toMatchObject({ amend: true });
    expect(ui.centerIsGraph).toBe(true);
  });

  it('a file that has no change left on the unstaged side: its unstaged diff is closed as well', async () => {
    fake = setup({ commit_create: () => done() }, [staged()]);
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('a.txt', UNSTAGED));
    await commit();
    expect(ui.centerIsGraph).toBe(true);
  });
});

describe('what stays open', () => {
  it('a file still modified after the commit keeps its diff (the part that was not staged)', async () => {
    fake = setup({ commit_create: () => done([file('a.txt', { unstaged: 'modified' })]) }, [file('a.txt', { staged: 'modified', unstaged: 'modified' })]);
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('a.txt', UNSTAGED));
    await commit();
    expect(ui.centerView).toEqual({ id: 'diff', props: view('a.txt', UNSTAGED) });
  });

  it('a diff of another file stays', async () => {
    fake = setup({ commit_create: () => done([file('b.txt', { unstaged: 'modified' })]) }, [staged(), file('b.txt', { unstaged: 'modified' })]);
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('b.txt', UNSTAGED));
    await commit();
    expect(ui.centerView.id).toBe('diff');
  });

  it('the diff of a commit, a stash and another view are not touched', async () => {
    fake = setup({ commit_create: () => done() }, [staged()]);
    mountWithDialogs(WtPanel);
    for (const open of [
      () => ui.openCenter('diff', view('a.txt', { kind: 'commit', oid: oid(5), parent: null })),
      () => ui.openCenter('diff', view('a.txt', { kind: 'stash', oid: oid(6), part: 'worktree' })),
      () => ui.openCenter('file-history', { path: 'a.txt' }),
    ]) {
      open();
      const before = ui.centerView;
      fake.on('commit_create', () => done());
      await commit();
      expect(ui.centerView).toBe(before);
      status.apply(snapshot([staged()]));
    }
  });

  it('a commit that fails (hook) closes nothing and keeps the message', async () => {
    fake = setup({}, [staged()]);
    fake.reject('commit_create', { code: 'GIT_FAILED', message: 'git failed', details: { exitCode: 1, stderr: 'lint ko\n', args: [] } });
    mountWithDialogs(WtPanel);
    ui.openCenter('diff', view('a.txt', STAGED));
    await commit('feat: refused');
    expect(ui.centerView).toEqual({ id: 'diff', props: view('a.txt', STAGED) });
    expect(commitForm.summary).toBe('feat: refused');
  });
});

describe('several tabs', () => {
  it('closes the view of the tab that committed, not the one of another tab', async () => {
    fake = await openTestRepo({ commit_create: () => done() });
    const tabA = activeSession.current;
    repo.adopt(makeRepoInfo({ id: 2, workdir: '/r2' }));
    await whenIdle();
    const tabB = activeSession.current;
    expect(tabB).not.toBe(tabA);

    // Same path in both tabs; the commit is made from the form of tab A while tab B is the one on screen.
    for (const owner of [tabA, tabB]) {
      statusFor(owner).apply(snapshot([staged()]));
      uiFor(owner).openCenter('diff', view('a.txt', STAGED));
    }
    const form = commitFormFor(tabA);
    form.summary = 'feat: from A';
    expect(await form.submit()).toBe(true);
    await whenIdle();

    expect(uiFor(tabA).centerIsGraph).toBe(true);
    expect(uiFor(tabB).centerView).toEqual({ id: 'diff', props: view('a.txt', STAGED) });
    expect(fake.callsOf('commit_create')[0]!.args).toMatchObject({ repoId: 1 });
  });
});
