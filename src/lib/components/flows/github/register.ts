// Domain "GitHub" (10): Device Flow connection (`github-login-dialog`), account menu (`github-menu`), authentication required
// (`auth-required-dialog`, opened by `handleError` on `AUTH_REQUIRED`), publication of the open repository (`github-publish-dialog`, `github.publish`). The repositories selector (`GithubRepoPicker`) is a component
// shared by `remote-add-dialog` and `clone-dialog` (flows/remotes). The `github.login` action of the base opens `github-login-dialog`.
// Everything is sluggish loading (initial JS budget, `pnpm size`).
import { registerAction } from '$lib/actions/registry';
import { openDialog, registerDialog } from '$lib/dialogs/registry';
import { registerMenuItems } from '$lib/menus/registry';
import { registerPopover } from '$lib/popovers/registry';
import { featureFlags } from '$lib/feature-flags';
import { t } from '$i18n/index';
import { githubRemoteFor } from '../remotes/remote-logic';

if (featureFlags.githubLogin) {
  registerDialog('github-login-dialog', () => import('./GithubLoginDialog.svelte'));
  registerPopover('github-menu', () => import('./GithubMenu.svelte'));
  registerDialog('github-publish-dialog', () => import('./GithubPublishDialog.svelte'));
  registerAction({
    id: 'github.publish',
    label: () => t('github.publish.action'),
    disabledReason: (ctx) => (ctx.repoId === null ? t('action.noRepo') : ctx.op.blockReason('write')),
    run: async (ctx) => {
      await openDialog('github-publish-dialog', {}, ctx.session);
    },
  });

  // Pull request of a published branch. Without GitHub login in the build, only the browser entry (`open-pr`, flows/remotes) exists.
  registerDialog('github-pr-dialog', () => import('./GithubPrDialog.svelte'));
  registerAction({
    id: 'github.createPr',
    label: () => t('github.pr.action'),
    disabledReason: (ctx) =>
      ctx.repoId === null
        ? t('action.noRepo')
        : ctx.repo.head?.branch
          ? githubRemoteFor(ctx.refs.currentBranch, ctx.refs.remotes) === null
            ? t('github.pr.noGithubRemote')
            : null
          : t('toolbar.detachedNoSync'),
    run: async (ctx) => {
      const branch = ctx.repo.head?.branch;
      if (branch) await (await import('./pr')).createPullRequest(branch, ctx.session);
    },
  });
  registerMenuItems('branch', [
    {
      id: 'create-pr',
      order: 69,
      label: () => t('github.pr.menu'),
      visible: (ctx) => githubRemoteFor(ctx.target.branch, ctx.refs.remotes) !== null,
      run: async (ctx) => (await import('./pr')).createPullRequest(ctx.target.branch.name, ctx.session),
    },
  ]);
}
registerDialog('auth-required-dialog', () => import('./AuthRequiredDialog.svelte'));
