// Pull request of a branch (10 §GitHub): `github-pr-dialog`, its entries (branch menu, `github.createPr`) and the pure checks.
import { render, screen, waitFor } from '@testing-library/svelte';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { whenIdle } from '$lib/activity';
import { actionContext, actionDisabledReason, getAction, runAction } from '$lib/actions/registry';
import DialogHost from '$lib/components/dialogs-base/DialogHost.svelte';
import '$lib/components/dialogs-base/register';
import ToastContainer from '$lib/components/toast/ToastContainer.svelte';
import '$lib/register-core';
import type { GithubPrDefaults } from '$lib/ipc/commands';
import type { AppError, BranchInfo, RefsSnapshot } from '$lib/ipc/types';
import { resolveMenu } from '$lib/menus/registry';
import { github } from '$lib/stores/github.svelte';
import { refs } from '$lib/stores/refs.svelte';
import { makeRefs, makeRemotes } from '$lib/test/fixtures';
import { resetAll } from '$lib/test/reset';
import { openTestRepo } from '../test-support';
import '../remotes/register';
import './register';
import { MAX_TITLE, titleProblem } from './pr';

vi.mock('$lib/feature-flags', () => ({ featureFlags: { githubLogin: true } }));

const tid = (id: string) => screen.getByTestId(id);
const maybe = (id: string) => screen.queryByTestId(id);
const BRANCH = 'feature/login';
const PR_URL = 'https://github.com/demo/gitmini-demo/pull/7';

const DEFAULTS: GithubPrDefaults = { slug: 'demo/gitmini-demo', base: 'main', title: 'Add the login form', body: 'Why it exists.', existing: null };
const err = (code: AppError['code'], details: Record<string, unknown> = {}, message: string = code): AppError => ({ code, message, details });

beforeEach(() => {
  resetAll({ keepRegistrations: true });
  vi.restoreAllMocks();
});

async function setup(handlers: Record<string, () => unknown> = {}, snapshot: RefsSnapshot = makeRefs(), loggedIn = true) {
  const fake = await openTestRepo({
    refs_list: () => snapshot,
    remote_list: () => makeRemotes(),
    github_status: () => (loggedIn ? { loggedIn: true, login: 'octo-test' } : { loggedIn: false, login: null }),
    github_pr_defaults: () => DEFAULTS,
    github_create_pr: () => ({ number: 7, url: PR_URL }),
    github_open_pr: () => ({ url: 'https://github.com/demo/gitmini-demo/compare/feature/login?expand=1' }),
    open_external: () => null,
    ...handlers,
  });
  render(DialogHost);
  render(ToastContainer);
  await whenIdle();
  return fake;
}

const branch = (name: string) => refs.snapshot?.local.find((b) => b.name === name) as BranchInfo;
const menuItem = (name: string, id = 'create-pr') => resolveMenu({ menu: 'branch', branch: branch(name) }).find((i) => i.id === id);

/** Opens the dialog the way the branch menu does and waits for the form (or whatever state it settles in). */
async function openFromMenu(name = BRANCH): Promise<void> {
  void menuItem(name)!.run();
  await screen.findByTestId('github-pr-dialog');
}

describe('title check', () => {
  it('matches the backend: 1 to 256 characters once trimmed, counted as characters', () => {
    expect(titleProblem('')).toBe('empty');
    expect(titleProblem('   ')).toBe('empty');
    expect(titleProblem('Fix it')).toBeNull();
    expect(titleProblem('é'.repeat(MAX_TITLE))).toBeNull();
    expect(titleProblem('a'.repeat(MAX_TITLE + 1))).toBe('long');
    expect(titleProblem(`  ${'a'.repeat(MAX_TITLE)}  `)).toBeNull();
  });
});

describe('entries', () => {
  it('the branch menu offers the dialog next to the browser entry, on branches whose remote is GitHub', async () => {
    await setup();
    expect(menuItem(BRANCH)).toBeDefined();
    expect(menuItem(BRANCH, 'open-pr')).toBeDefined();
    expect(menuItem(BRANCH)!.label).toBe('Create a pull request...');
    expect(menuItem(BRANCH, 'pull')).toBeDefined();
  });

  it('is hidden when the branch goes to a remote that is not GitHub', async () => {
    const snap = makeRefs();
    snap.local = snap.local.map((b) => (b.name === BRANCH ? { ...b, upstream: { ref: 'gitlab/x', remote: 'gitlab', ahead: 0, behind: 0, gone: false } } : b));
    await setup({}, snap);
    expect(menuItem(BRANCH)).toBeUndefined();
  });

  it('the action is disabled when the current branch has no GitHub remote', async () => {
    await setup({ remote_list: () => [] });
    expect(actionDisabledReason(getAction('github.createPr')!, actionContext())).toBe('This branch has no GitHub remote.');
  });

  it('the action opens the dialog for the current branch', async () => {
    await setup();
    expect(actionDisabledReason(getAction('github.createPr')!, actionContext())).toBeNull();
    void runAction('github.createPr');
    await screen.findByTestId('github-pr-dialog');
    await waitFor(() => expect(tid('github-pr-title-input')).toBeInTheDocument());
    expect(tid('github-pr-summary')).toHaveTextContent('main into demo/gitmini-demo');
  });
});

describe('github-pr-dialog', () => {
  it('prefills title, description and base from github_pr_defaults', async () => {
    const fake = await setup();
    await openFromMenu();
    expect((await screen.findByTestId('github-pr-title-input')) as HTMLInputElement).toHaveValue('Add the login form');
    expect(tid('github-pr-body-input')).toHaveValue('Why it exists.');
    expect(tid('github-pr-base-input')).toHaveValue('main');
    expect(tid('github-pr-summary')).toHaveTextContent('feature/login into demo/gitmini-demo');
    expect(tid('github-pr-draft-checkbox')).not.toBeChecked();
    expect(fake.callsOf('github_pr_defaults')[0]!.args).toEqual({ repoId: 1, branch: BRANCH });
  });

  it('creates the pull request with the edited fields, closes, and the toast opens it in the browser', async () => {
    const fake = await setup();
    await openFromMenu();
    const title = await screen.findByTestId('github-pr-title-input');
    await userEvent.clear(title);
    await userEvent.type(title, '  Login form  ');
    await userEvent.clear(tid('github-pr-base-input'));
    await userEvent.type(tid('github-pr-base-input'), 'develop');
    await userEvent.click(tid('github-pr-draft-checkbox'));
    await userEvent.click(tid('github-pr-submit-btn'));
    await waitFor(() => expect(maybe('github-pr-dialog')).toBeNull());

    expect(fake.callsOf('github_create_pr')).toHaveLength(1);
    expect(fake.callsOf('github_create_pr')[0]!.args).toEqual({
      repoId: 1, branch: BRANCH, base: 'develop', title: 'Login form', body: 'Why it exists.', draft: true,
    });
    expect(await screen.findByText('Pull request #7 created')).toBeInTheDocument();
    await userEvent.click(tid('toast-open-pr-btn'));
    expect(fake.callsOf('open_external').at(-1)!.args).toEqual({ target: { kind: 'url', url: PR_URL } });
  });

  it('an empty title or base is refused on the spot', async () => {
    const fake = await setup();
    await openFromMenu();
    await userEvent.clear(await screen.findByTestId('github-pr-title-input'));
    await userEvent.click(tid('github-pr-submit-btn'));
    expect(tid('github-pr-error')).toHaveTextContent('Enter a title.');
    expect(tid('github-pr-title-input')).toHaveAttribute('aria-invalid', 'true');
    await userEvent.type(tid('github-pr-title-input'), 'Ok');
    expect(maybe('github-pr-error')).toBeNull();
    await userEvent.clear(tid('github-pr-base-input'));
    await userEvent.click(tid('github-pr-submit-btn'));
    expect(tid('github-pr-error')).toHaveTextContent('Enter the base branch.');
    expect(fake.callsOf('github_create_pr')).toHaveLength(0);
  });

  it("GitHub's complaint about a field stays under that field and the dialog stays open", async () => {
    const fake = await setup();
    await openFromMenu();
    await screen.findByTestId('github-pr-title-input');
    fake.reject('github_create_pr', err('INVALID_ARGUMENT', { field: 'base' }, 'The branch nope does not exist on GitHub.'));
    await userEvent.click(tid('github-pr-submit-btn'));
    expect(await screen.findByTestId('github-pr-error')).toHaveTextContent('The branch nope does not exist on GitHub.');
    expect(tid('github-pr-base-input')).toHaveAttribute('aria-invalid', 'true');
    expect(tid('github-pr-dialog')).toBeInTheDocument();

    fake.reject('github_create_pr', err('INVALID_ARGUMENT', { field: 'branch', reason: 'no-commits' }, 'No commits between main and feature/login'));
    await userEvent.click(tid('github-pr-submit-btn'));
    await waitFor(() => expect(tid('github-pr-error')).toHaveTextContent('No commits between main and feature/login'));
  });

  it('a branch that already has an open pull request only offers to open it', async () => {
    const fake = await setup({ github_pr_defaults: () => ({ ...DEFAULTS, existing: { number: 3, url: 'https://github.com/demo/gitmini-demo/pull/3' } }) });
    await openFromMenu();
    expect(await screen.findByTestId('github-pr-existing')).toHaveTextContent('feature/login already has an open pull request: #3.');
    expect(maybe('github-pr-title-input')).toBeNull();
    expect(maybe('github-pr-submit-btn')).toBeNull();
    await userEvent.click(tid('github-pr-existing-open-btn'));
    expect(fake.callsOf('open_external')[0]!.args).toEqual({ target: { kind: 'url', url: 'https://github.com/demo/gitmini-demo/pull/3' } });
    await waitFor(() => expect(maybe('github-pr-dialog')).toBeNull());
  });

  it('a pull request opened in the meantime (ALREADY_EXISTS) replaces the form with that pull request', async () => {
    const fake = await setup();
    await openFromMenu();
    await screen.findByTestId('github-pr-title-input');
    fake.on('github_pr_defaults', () => ({ ...DEFAULTS, existing: { number: 9, url: 'https://github.com/demo/gitmini-demo/pull/9' } }));
    fake.reject('github_create_pr', err('ALREADY_EXISTS', { what: 'github-pr' }, 'A pull request already exists for demo:feature/login.'));
    await userEvent.click(tid('github-pr-submit-btn'));
    expect(await screen.findByTestId('github-pr-existing')).toHaveTextContent('#9');
    expect(fake.callsOf('github_pr_defaults')).toHaveLength(2);
  });

  it('a branch that cannot be read (not published) shows the backend message and can be retried', async () => {
    const fake = await setup();
    fake.reject('github_pr_defaults', err('NOT_FOUND', { what: 'remote-branch' }, 'The feature/login branch is not published on origin. Push it first.'));
    await openFromMenu();
    expect(await screen.findByTestId('github-pr-load-error')).toHaveTextContent('is not published on origin. Push it first.');
    expect(maybe('github-pr-submit-btn')).toBeNull();
    await userEvent.click(tid('github-pr-retry-btn'));
    expect(await screen.findByTestId('github-pr-title-input')).toBeInTheDocument();
  });

  it('warns that unpushed commits are not part of the pull request', async () => {
    const snap = makeRefs();
    snap.local = snap.local.map((b) => (b.name === BRANCH ? { ...b, upstream: { ref: 'origin/feature/login', remote: 'origin', ahead: 2, behind: 0, gone: false } } : b));
    await setup({}, snap);
    await openFromMenu();
    expect(await screen.findByTestId('github-pr-unpushed')).toHaveTextContent('2 commits of feature/login are not pushed yet');
  });

  it('a revoked token during creation sends the dialog back to its logged-out state, without the authentication dialog', async () => {
    const fake = await setup();
    await openFromMenu();
    await screen.findByTestId('github-pr-title-input');
    fake.reject('github_create_pr', err('AUTH_REQUIRED', { github: true }, 'Your GitHub session has expired.'));
    await userEvent.click(tid('github-pr-submit-btn'));
    expect(await screen.findByTestId('github-pr-logged-out')).toBeInTheDocument();
    expect(github.loggedIn).toBe(false);
    expect(maybe('auth-required-dialog')).toBeNull();
  });
});

describe('github-pr-dialog logged out', () => {
  it('offers the login and the browser page, and reads nothing on GitHub meanwhile', async () => {
    const fake = await setup({}, makeRefs(), false);
    await openFromMenu();
    expect(await screen.findByTestId('github-pr-logged-out')).toBeInTheDocument();
    expect(tid('github-pr-login-btn')).toBeInTheDocument();
    expect(maybe('github-pr-submit-btn')).toBeNull();
    expect(fake.callsOf('github_pr_defaults')).toHaveLength(0);

    await userEvent.click(tid('github-pr-browser-btn'));
    await waitFor(() => expect(maybe('github-pr-dialog')).toBeNull());
    // The handler loads `remote-ops` lazily after closing the dialog: not tracked by `whenIdle`.
    await waitFor(() => expect(fake.callsOf('github_open_pr')).toHaveLength(1));
    expect(fake.callsOf('github_open_pr')[0]!.args).toEqual({ repoId: 1, branch: BRANCH });
  });

  it('logging in from the dialog loads the form', async () => {
    const fake = await setup(
      {
        github_login_start: () => ({ loginId: 'l1', userCode: 'ABCD-1234', verificationUri: 'http://127.0.0.1:5000/login/device', expiresIn: 900, interval: 1 }),
        github_login_poll: () => ({ status: 'success', interval: 1, login: 'octo-test' }),
      },
      makeRefs(),
      false,
    );
    await openFromMenu();
    await userEvent.click(await screen.findByTestId('github-pr-login-btn'));
    await waitFor(() => expect(github.loggedIn).toBe(true), { timeout: 4000 });
    expect(await screen.findByTestId('github-pr-title-input', {}, { timeout: 4000 })).toHaveValue('Add the login form');
    expect(fake.callsOf('github_pr_defaults')).toHaveLength(1);
  }, 10_000);
});
