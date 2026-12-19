import { activeSession, type Session } from '$lib/stores/session.svelte';
import { captureStores } from '$lib/stores/context';
// Fetch, pull and push (10): IU decisions and calls IPC [L]. Replaces `git.push`, `git.pull`, `git.pullFfOnly`,
// `git.pullRebase` of the base (same id). Errors are routed by `handleError` (`runWrite`) to dedicated dialogs:
// `push-rejected-dialog`, `pull-diverged-dialog`, `pull-autostash-dialog`, `auth-required-dialog`.
import { t } from '$i18n/index';
import { fetchRemote } from '$lib/actions/builtin';
import { actionContext, type ActionContext } from '$lib/actions/registry';
import { confirmAction } from '$lib/dialogs/confirm';
import { hasDialog } from '$lib/dialogs/registry';
import { commands, type PullMode } from '$lib/ipc/commands';
import type { BranchInfo, RefsSnapshot } from '$lib/ipc/types';

import { autoFetch } from '$lib/stores/auto-fetch';
import { toast } from '$lib/stores/toast.svelte';
import { offerUndo } from '../undo/offer-undo';
import { decidePush, forcePushMessage, type PushDecision } from './remote-logic';

export interface PushArgs {
  remote: string;
  branch: string;
  remoteBranch?: string;
  setUpstream: boolean;
  forceWithLease: boolean;
  /** `--follow-tags`: also pushes the annotated tags reachable from the branch (`push-follow-tags-toggle`). */
  followTags?: boolean;
  /** `Everything up-to-date` does not see itself in the answer (`void`): the caller knows if the branch was already
   * published. */
  expectUpToDate?: boolean;
}

/** `remote_push` [L]. `data` accompanies the error up to `push-rejected-dialog` (remote and branch concerned). */
export async function pushRun(args: PushArgs, owner: Session = activeSession.current): Promise<boolean> {
  const { runWrite, session } = captureStores(owner);
  const repoId = session.repoId;
  if (repoId === null) return false;
  const { expectUpToDate, ...rest } = args;
  const res = await runWrite(
    t('remotes.op.push'),
    ({ opId }) => commands.remotePush({ repoId, opId: opId!, ...rest }),
    {
      long: true,
      command: 'remote_push',
      data: { remote: args.remote, branch: args.branch, remoteBranch: args.remoteBranch ?? args.branch },
    },
  );
  if (!res.ok) return false;
  toast.success(t(expectUpToDate ? 'remotes.toast.upToDate' : 'remotes.toast.pushDone'));
  return true;
}

/** The local branch called `name` in the refs snapshot, if there is one. */
function findLocalBranch(refs: { snapshot: RefsSnapshot | null }, name: string): BranchInfo | undefined {
  return refs.snapshot?.local.find((b) => b.name === name);
}

/** The branch a push is about: the one named, else the current one (`name` is `null` when HEAD is detached). */
function pushedBranch(
  ctx: ActionContext,
  branchName?: string,
): { name: string | null; branch: Pick<BranchInfo, 'name' | 'upstream'> | null } {
  const name = branchName ?? ctx.repo.head?.branch ?? null;
  if (!name) return { name, branch: null };
  return { name, branch: findLocalBranch(ctx.refs, name) ?? { name, upstream: null } };
}

/**
 * From the toolbar the button is disabled; here: toast `DETACHED_HEAD` 10 §Cas error, with `branch-create-here-btn`.
 */
function refuseDetachedPush(owner: Session): void {
  const { openDialog } = captureStores(owner);
  toast.error(t('remotes.toast.detached'), {
    title: t('error.title.DETACHED_HEAD'),
    actions: [
      {
        testid: 'branch-create-here-btn',
        label: t('error.createBranchHere'),
        run: () => void openDialog('branch-create-dialog', { startPoint: 'HEAD', checkout: true }),
      },
    ],
  });
}

/** A push with no remote to go to: the dialog that adds one, when the build has it. */
async function offerRemoteAdd(owner: Session): Promise<void> {
  const { openDialog } = captureStores(owner);
  if (hasDialog('remote-add-dialog')) await openDialog('remote-add-dialog', {});
  else toast.error(t('toast.noRemote'));
}

/** Only one confirmation dialog, with the number of commits replaced (: danger, focus on Cancel). */
async function confirmForcePush(
  decision: Extract<PushDecision, { kind: 'force' }>,
  branch: string,
  owner: Session,
): Promise<void> {
  const ok = await confirmAction(
    {
      action: 'force-push',
      danger: true,
      title: t('remotes.forcePush.title'),
      message: forcePushMessage(decision.ref, decision.replaced),
      confirmLabel: t('remotes.forcePush.confirm'),
    },
    owner,
  );
  if (!ok) return;
  const { remote, remoteBranch } = decision;
  await pushRun({ remote, branch, remoteBranch, setUpstream: false, forceWithLease: true }, owner);
}

/**
 * Push of `branchName` (default: current branch) according to 10 § Push table: detached → refusal, no remote →
 * `remote-add-dialog`, no upstream → `push-dialog`, `behind = 0` → push direct, `behind > 0 && ahead > 0` → UN
 * `confirm-dialog[data-action=force-push]` (N = `behind`) then `--force-with-lease`, `behind > 0 && ahead = 0` →
 * toast "make a Pull".
 */
export async function pushBranch(ctx: ActionContext, branchName?: string): Promise<void> {
  const owner = ctx.session;
  const { openDialog } = captureStores(owner);
  if (ctx.repoId === null) return;
  const { name, branch } = pushedBranch(ctx, branchName);
  const decision = decidePush({ branch, remotes: ctx.refs.remotes });
  switch (decision.kind) {
    case 'detached':
      refuseDetachedPush(owner);
      return;
    case 'no-remote':
      await offerRemoteAdd(owner);
      return;
    case 'dialog':
      await openDialog('push-dialog', { branch: name });
      return;
    case 'behind':
      toast.info(t('remotes.toast.behind', { ref: decision.ref }));
      return;
    case 'force':
      await confirmForcePush(decision, name!, owner);
      return;
    case 'direct':
      await pushRun(
        {
          remote: decision.remote,
          branch: name!,
          remoteBranch: decision.remoteBranch,
          setUpstream: false,
          forceWithLease: false,
          expectUpToDate: decision.upToDate,
        },
        owner,
      );
      return;
  }
}

export interface PullOptions {
  mode?: PullMode;
  autostash?: boolean;
}

/**
 * `remote_pull` [L]. Without `mode`, the backend solves it (`pull.rebase` local, otherwise the `pull.mode` setting).
 * A pull that advanced the branch is cancelable (`offerUndo`, Kind `pull`); an autostash stored in the stash is
 * reported (10 §Pull 5).
 */
export async function pullRun(opts: PullOptions = {}, owner: Session = activeSession.current): Promise<boolean> {
  const { refs, repo, runWrite, session } = captureStores(owner);
  const repoId = session.repoId;
  if (repoId === null) return false;
  const before = repo.head?.oid ?? null;
  const stashBefore = opts.autostash ? (refs.stashes[0]?.oid ?? null) : null;
  const res = await runWrite(
    t('remotes.op.pull'),
    ({ opId }) =>
      commands.remotePull({
        repoId,
        opId: opId!,
        ...(opts.mode ? { mode: opts.mode } : {}),
        ...(opts.autostash ? { autostash: true } : {}),
      }),
    { long: true, command: 'remote_pull', data: { mode: opts.mode ?? null, autostash: opts.autostash ?? false } },
  );
  if (!res.ok) return false;
  autoFetch.noteFetched(owner);
  if (opts.autostash) await announceKeptAutostash(repoId, stashBefore, owner);
  if (res.value.head.oid === before) toast.info(t('remotes.toast.upToDate'));
  else await offerUndo(t('remotes.toast.pullDone'), 'pull', owner);
  return true;
}

/** If the autostash did not reapply properly, git the guard: a new entry of stash appeared. */
async function announceKeptAutostash(
  repoId: number,
  stashBefore: string | null,
  owner: Session = activeSession.current,
): Promise<void> {
  const { refs, reportError } = captureStores(owner);
  try {
    const list = await commands.stashList({ repoId });
    refs.applyStashes(list);
    if (list[0] && list[0].oid !== stashBefore) toast.info(t('remotes.toast.stashKept'));
  } catch (e) {
    // Comfort reading: `repo:changed { stash }` will refresh the list, so the failure is reported quietly (no toast).
    reportError(e, { command: 'stash_list', quiet: true });
  }
}

/**
 * `remote_pull { branch }` [L] for a local branch HEAD is not on: fetches its upstream and fast-forwards the branch
 * in place, with no checkout (HEAD, index and worktree stay as they are). Only a fast-forward is possible there: a
 * diverged branch is reported, not rebased. Not undoable (`undo` moves the branch HEAD is on). The answer carries
 * HEAD, so whether the branch moved is read back from the refs.
 */
async function pullBranchRun(branchName: string, owner: Session = activeSession.current): Promise<boolean> {
  const { refs, runWrite, session } = captureStores(owner);
  const repoId = session.repoId;
  if (repoId === null) return false;
  const tipOf = () => findLocalBranch(refs, branchName)?.oid ?? null;
  const before = tipOf();
  const res = await runWrite(
    t('remotes.op.pullBranch', { branch: branchName }),
    ({ opId }) => commands.remotePull({ repoId, opId: opId!, branch: branchName }),
    {
      long: true,
      command: 'remote_pull',
      // `name`: read by the "checked out in another worktree" toast of the branches domain.
      data: { name: branchName, branch: branchName },
      onError: (e) => {
        // The dedicated dialog offers a rebase, which needs a checkout: say so instead.
        if (e.code !== 'REJECTED_NON_FF' || e.details?.operation !== 'pull') return false;
        const upstream = findLocalBranch(refs, branchName)?.upstream?.ref ?? t('remotes.pull.upstreamFallback');
        toast.error(t('remotes.toast.pullBranchDiverged', { branch: branchName, upstream }), {
          title: t('remotes.toast.pullBranchDivergedTitle'),
        });
        return true;
      },
    },
  );
  if (!res.ok) return false;
  autoFetch.noteFetched(owner);
  await refs.reloadRefs();
  const after = tipOf();
  if (before !== null && after === before) toast.info(t('remotes.toast.pullBranchUpToDate', { branch: branchName }));
  else toast.success(t('remotes.toast.pullBranchDone', { branch: branchName }));
  return true;
}

/**
 * Pulls `branchName`: the regular pull (modes, autostash, undo) when HEAD is on it, otherwise an in-place fast-forward.
 */
export function pullBranch(ctx: ActionContext, branchName: string): Promise<boolean> {
  const owner = ctx.session;
  if (ctx.repo.head?.branch === branchName) return pullCurrent(ctx);
  return pullBranchRun(branchName, owner);
}

export function pullCurrent(ctx: ActionContext, mode?: PullMode): Promise<boolean> {
  return pullRun(mode ? { mode } : {}, ctx.session);
}

/** Fetch of a remote by its name (`push-rejected-fetch-btn`, adding a remote). Reuses the action of the base. */
export function fetchNamed(remote: string | null, owner: Session = activeSession.current): Promise<void> {
  return fetchRemote(actionContext(undefined, owner), remote);
}
