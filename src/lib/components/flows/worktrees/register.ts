// Domain "worktree": creation, removal and cleanup dialogs, and the menu entries that open them. Opening a worktree and
// copying its path are plain entries. Dialogs load lazily (initial JS budget, src/README.md).
import { t } from '$i18n/index';
import { copyText } from '$lib/clipboard';
import { registerDialog, openDialog } from '$lib/dialogs/registry';
import { registerMenuItems } from '$lib/menus/registry';
import { repo as tabs } from '$lib/stores/repo.svelte';
import { headBranchName, headOnBranch } from '../branches/common';
import { staleWorktrees } from './worktree-logic';

registerDialog('worktree-add-dialog', () => import('./WorktreeAddDialog.svelte'));
registerDialog('worktree-remove-dialog', () => import('./WorktreeRemoveDialog.svelte'));
registerDialog('worktree-prune-dialog', () => import('./WorktreePruneDialog.svelte'));

registerMenuItems('branch', [
  {
    id: 'worktree-add',
    label: () => t('worktrees.menu.add'),
    order: 15,
    // Git keeps a branch in one worktree only: the one that is out already, here or elsewhere, has nothing to add.
    visible: (ctx) => !ctx.target.branch.isHead && ctx.refs.worktreeOfBranch(ctx.target.branch.name) === null,
    enabled: (ctx) => ctx.op.blockReason('write') === null,
    run: async (ctx) => {
      await openDialog('worktree-add-dialog', { branch: ctx.target.branch.name });
    },
  },
]);

registerMenuItems('remote-branch', [
  {
    id: 'worktree-add',
    label: () => t('worktrees.menu.add'),
    order: 15,
    enabled: (ctx) => ctx.op.blockReason('write') === null,
    run: async (ctx) => {
      const { remote, name } = ctx.target.branch;
      // A new local branch that follows it, like checking the remote branch out.
      await openDialog('worktree-add-dialog', { name, startPoint: `${remote}/${name}` });
    },
  },
]);

registerMenuItems('worktree', [
  {
    id: 'worktree-open',
    label: () => t('worktrees.menu.open'),
    order: 10,
    visible: (ctx) => !ctx.target.worktree.isCurrent && !ctx.target.worktree.missing,
    run: (ctx) => void tabs.open(ctx.target.worktree.path),
  },
  {
    id: 'worktree-merge',
    // The merge dialog of a branch, opened on the branch this worktree has out: what it has not committed is not part
    // of it (the dialog says so). Nothing to merge from a detached or unborn HEAD, a folder that is gone, or this very
    // worktree.
    label: (ctx) => {
      const { head } = ctx.target.worktree;
      return t('merge.menu.merge', { name: head.branch ?? '', head: headBranchName(ctx.session) ?? 'HEAD' });
    },
    order: 20,
    visible: (ctx) => {
      const w = ctx.target.worktree;
      const { head } = w;
      const mergeable = head.branch !== null && !head.detached && !head.unborn;
      return !w.isCurrent && !w.missing && mergeable && headOnBranch(ctx.session);
    },
    // Its branch is mid-flight while an operation runs there: merging it now would take the tip it has not moved yet.
    enabled: (ctx) => ctx.op.blockReason('write') === null && ctx.target.worktree.op === null,
    run: async (ctx) => {
      const { branch } = ctx.target.worktree.head;
      if (branch !== null) await openDialog('merge-dialog', { ref: branch });
    },
  },
  {
    id: 'copy-path',
    label: () => t('worktrees.menu.copyPath'),
    order: 90,
    run: (ctx) => void copyText(ctx.target.worktree.path),
  },
  {
    id: 'worktree-remove',
    label: () => t('worktrees.menu.remove'),
    danger: true,
    order: 100,
    visible: (ctx) => !ctx.target.worktree.isMain && !ctx.target.worktree.isCurrent && !ctx.target.worktree.missing,
    // A locked worktree is protected on purpose: git needs it unlocked first (the dialog says so too).
    enabled: (ctx) => ctx.op.blockReason('write') === null && ctx.target.worktree.locked === null,
    run: async (ctx) => {
      await openDialog('worktree-remove-dialog', { path: ctx.target.worktree.path });
    },
  },
  {
    id: 'worktree-prune',
    label: () => t('worktrees.menu.prune'),
    danger: true,
    order: 110,
    visible: (ctx) => staleWorktrees([ctx.target.worktree]).length > 0,
    enabled: (ctx) => ctx.op.blockReason('write') === null,
    run: async () => {
      await openDialog('worktree-prune-dialog', {});
    },
  },
]);
