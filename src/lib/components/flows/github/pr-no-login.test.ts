// Build without GitHub login (the default): no pull request form, the branch menu keeps the browser entry only.
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { whenIdle } from '$lib/activity';
import { hasDialog } from '$lib/dialogs/registry';
import '$lib/register-core';
import { resolveMenu } from '$lib/menus/registry';
import { refs } from '$lib/stores/refs.svelte';
import { makeRemotes } from '$lib/test/fixtures';
import { resetAll } from '$lib/test/reset';
import { openTestRepo } from '../test-support';
import '../remotes/register';
import './register';
import { createPullRequest } from './pr';

vi.mock('$lib/feature-flags', () => ({ featureFlags: { githubLogin: false } }));

beforeEach(() => {
  resetAll({ keepRegistrations: true });
});

describe('pull request without GitHub login in the build', () => {
  it('has no form: the menu keeps the browser entry and createPullRequest falls back on it', async () => {
    const fake = await openTestRepo({
      remote_list: () => makeRemotes(),
      github_open_pr: () => ({ url: 'https://github.com/demo/gitmini-demo/compare/feature/login?expand=1' }),
    });
    await whenIdle();
    expect(hasDialog('github-pr-dialog')).toBe(false);
    const target = refs.snapshot!.local.find((b) => b.name === 'feature/login')!;
    const ids = resolveMenu({ menu: 'branch', branch: target }).map((i) => i.id);
    expect(ids).toContain('open-pr');
    expect(ids).not.toContain('create-pr');

    await createPullRequest('feature/login');
    expect(fake.callsOf('github_open_pr')[0]!.args).toEqual({ repoId: 1, branch: 'feature/login' });
    expect(fake.callsOf('github_pr_defaults')).toHaveLength(0);
  });
});
