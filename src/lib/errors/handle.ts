import { captureStores } from '../stores/context';
import { activeSession, type Session } from '../stores/session.svelte';
import { repo as workspace } from '../stores/repo.svelte';
// `handleError`: route each `AppError` according to the column "Action UI" of and titles of 03.
// Each rejection of `invoke` passes through here: an error is never swallowed.
//
// Order: 1. `ctx.onError`; 2. domain registered handlers (`registerErrorHandler`); 3. dedicated dialog
// recorded for this code; 4. behavior of the base (state, toast).
import { commands } from '../ipc/commands';
import type { AppError, ErrorCode, GitError, RepoOpState } from '../ipc/types';
import { toAppError } from '../ipc/transport';
import { hasDialog, openDialog } from '../dialogs/registry';
import { t } from '../../i18n/index';
import { app } from '../stores/app.svelte';
import { github } from '../stores/github.svelte';

import { toast, type ToastAction, type ToastDetails } from '../stores/toast.svelte';

import { setErrorSink, type ErrorContext } from './report';

export type { ErrorContext } from './report';

/** Domain Manager: Returns `true` if the error is supported (synchronous). */
export type ErrorHandler = (error: AppError, ctx: ErrorContext) => boolean;

const handlers = new Map<ErrorCode, ErrorHandler[]>();

/** Adds a manager for one or more codes; the most recent one passes first. Returns the withdrawal. */
export function registerErrorHandler(code: ErrorCode | ErrorCode[], handler: ErrorHandler): () => void {
  const codes = Array.isArray(code) ? code : [code];
  for (const c of codes) handlers.set(c, [handler, ...(handlers.get(c) ?? [])]);
  return () => {
    for (const c of codes) handlers.set(c, (handlers.get(c) ?? []).filter((h) => h !== handler));
  };
}

export function resetErrorHandlers(): void {
  handlers.clear();
}

// ── Utilitaires

function detailString(e: AppError, key: string): string | null {
  const v = e.details?.[key];
  return typeof v === 'string' ? v : null;
}

function detailStrings(e: AppError, key: string): string[] {
  const v = e.details?.[key];
  return Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : [];
}

function toastDetails(e: AppError): ToastDetails | undefined {
  const stderr = detailString(e, 'stderr');
  const args = detailStrings(e, 'args');
  if (!stderr && args.length === 0) return undefined;
  return { ...(stderr ? { stderr } : {}), ...(args.length ? { args } : {}) };
}

function titleOf(e: AppError): string {
  return t(`error.title.${e.code}`);
}

function showError(e: AppError, extra: { title?: string; message?: string; actions?: ToastAction[] } = {}): void {
  const details = toastDetails(e);
  toast.error(extra.message ?? e.message, {
    title: extra.title ?? titleOf(e),
    ...(details ? { details } : {}),
    ...(extra.actions?.length ? { actions: extra.actions } : {}),
  });
}

function retryAction(ctx: ErrorContext): ToastAction[] {
  const retry = ctx.retry;
  return retry ? [{ testid: 'toast-retry-btn', label: t('error.retry'), run: () => void retry() }] : [];
}

type Stores = ReturnType<typeof captureStores>;

/** What every routing step needs, gathered once per error. */
interface Routing {
  e: AppError;
  ctx: ErrorContext;
  owner: Session;
  stores: Stores;
}
type RouteStep = (r: Routing) => void;

/** Dialogue dedicated to this code (if saved): Returns `true` if it has been opened. */
function openDedicated(id: string, { e, ctx, owner }: Routing): boolean {
  if (!hasDialog(id)) return false;
  void openDialog(id, {
    error: e,
    command: ctx.command,
    retry: ctx.retry,
    data: ctx.data,
  }, owner);
  return true;
}

const CHECKOUT_COMMANDS = new Set(['branch_checkout', 'branch_create']);
/** Commands that advance a status operation: `stash_save` is refused (BUSY { op-in-progress }). */
const CONTINUE_COMMANDS = new Set([
  'rebase_continue', 'rebase_skip', 'sequencer_continue', 'sequencer_skip', 'merge_continue',
]);

// ── State routing: applies even to `quiet` errors.

function routeNotFound({ e, ctx, stores }: Routing): void {
  const what = detailString(e, 'what');
  if (what === 'workdir') {
    stores.repo.markMissing(); // dedicated screen, never cascade toasts (ROB-08)
    return;
  }
  if (ctx.quiet) return;
  if (what === 'editor') {
    showError(e, {
      actions: [{
        testid: 'toast-settings-btn',
        label: t('error.openSettings'),
        run: () => void stores.openDialog('settings-dialog'),
      }],
    });
  } else if (what === 'upstream') {
    showError(e, { message: t('error.noUpstream') });
  } else {
    showError(e);
  }
}

function routeConflict({ e, stores }: Routing): void {
  const state = (e.details?.state ?? null) as RepoOpState | null;
  if (state) stores.op.setState(state);
  stores.graph.selectWip();
  void stores.status.refresh();
  // No hook (no path in conflict): the error is also displayed.
  if (state && state.conflictedPaths.length === 0 && state.stopReason !== 'empty') {
    const details = toastDetails(e);
    toast.error(e.message, { title: t('error.title.CONFLICT'), ...(details ? { details } : {}) });
  }
}

function routeStale({ e, ctx, stores }: Routing): void {
  const what = detailString(e, 'what');
  // cursor, diff, todo: silent charging by caller (`ctx.onError`); never toast.
  if (what !== 'head' && what !== 'undo') return;
  void stores.undo.peekNow();
  if (!ctx.quiet) showError(e, { message: what === 'undo' ? t('error.stale.undo') : t('error.stale.head') });
}

const routeGitUnavailable = (gitError: GitError): RouteStep => () => {
  if (app.info && !app.info.gitError) app.info = { ...app.info, gitError };
};

const STATE_ROUTES: Partial<Record<ErrorCode, RouteStep>> = {
  NOT_FOUND: routeNotFound,
  CONFLICT: routeConflict,
  STALE: routeStale,
  GIT_MISSING: routeGitUnavailable('GIT_MISSING'),
  GIT_TOO_OLD: routeGitUnavailable('GIT_TOO_OLD'),
};

// ── Presentation routing: dedicated dialog or toast, skipped for `quiet` errors.

/** "Stash and try again": stash everything (untracked files included), then run the command again. */
function stashAndRetry({ session, runWrite }: Stores, retry: () => unknown): ToastAction {
  return {
    testid: 'toast-stash-retry-btn',
    label: t('error.stashAndRetry'),
    run: async () => {
      const repoId = session.repoId;
      if (repoId === null) return;
      const r = await runWrite(
        t('error.stashLabel'),
        () => commands.stashSave({ repoId, includeUntracked: true, keepIndex: false }),
        { command: 'stash_save' },
      );
      if (r.ok) await retry();
    },
  };
}

/**
 * The dialog dedicated to a dirty worktree for this command (checkout, pull), if it exists. Returns `true` if opened.
 */
function openDirtyWorktreeDialog(r: Routing): boolean {
  const { command } = r.ctx;
  if (command && CHECKOUT_COMMANDS.has(command) && openDedicated('checkout-dirty-dialog', r)) return true;
  return command === 'remote_pull' && openDedicated('pull-autostash-dialog', r);
}

function routeDirtyWorktree(r: Routing): void {
  const { e, ctx, stores } = r;
  if (openDirtyWorktreeDialog(r)) return;
  const retry = ctx.retry;
  // "Stash and try again" makes sense only out of operation in state: `stash_save` is refused during a rebase, a merge,
  // a cherry-pick or a revert (BUSY { op-in-progress }), and this is precisely the case of Continue / Skip.
  const canStash = retry !== undefined && stores.op.state === null
    && !(ctx.command && CONTINUE_COMMANDS.has(ctx.command));
  const actions = retry && canStash ? [stashAndRetry(stores, retry)] : [];
  const lines = [e.message, ...detailStrings(e, 'paths'), ...(canStash ? [] : [t('error.stageOrDiscard')])];
  showError(e, { message: lines.join('\n'), actions });
}

function routeUntrackedOverwritten({ e }: Routing): void {
  const paths = detailStrings(e, 'paths');
  showError(e, { message: paths.length ? `${e.message}\n${paths.join('\n')}` : e.message });
}

function routeIdentityMissing({ e, ctx, stores }: Routing): void {
  if (!hasDialog('identity-dialog')) {
    showError(e);
    return;
  }
  const props = { error: e, command: ctx.command, retry: ctx.retry, data: ctx.data };
  void stores.openDialog<boolean>('identity-dialog', props)
    .then((saved) => {
      // Automatically restarting the order after the identity registration.
      if (saved) void ctx.retry?.();
    })
    .catch((inner) => console.error("[gitmini] identity dialog failed", inner));
}

function routeAuthRequired(r: Routing): void {
  if (r.e.details?.github) github.setLoggedOut();
  if (!openDedicated('auth-required-dialog', r)) showError(r.e);
}

function routeRejectedNonFf(r: Routing): void {
  const operation = detailString(r.e, 'operation');
  if (operation === 'push' && openDedicated('push-rejected-dialog', r)) return;
  if (operation === 'pull' && openDedicated('pull-diverged-dialog', r)) return;
  showError(r.e);
}

function routeNotMerged(r: Routing): void {
  if (!openDedicated('branch-delete-force-dialog', r)) showError(r.e);
}

function routeBusy({ e, ctx, stores }: Routing): void {
  const reason = detailString(e, 'reason');
  if (reason === 'op-in-progress') {
    const kind = (e.details?.state as RepoOpState | undefined)?.kind ?? stores.op.state?.kind;
    showError(e, { message: kind ? t('error.busy.opInProgress', { kind: t(`op.kind.${kind}`) }) : e.message });
  } else if (reason === 'lock') {
    showError(e, {
      message: t('error.busy.lock', { file: detailString(e, 'lockFile') ?? '' }),
      actions: retryAction(ctx),
    });
  } else {
    showError(e);
  }
}

function routeCancelled({ e }: Routing): void {
  toast.info(t('error.cancelled'), { title: titleOf(e) });
}

function routeDetachedHead({ e, stores }: Routing): void {
  showError(e, {
    actions: [
      {
        testid: 'branch-create-here-btn',
        label: t('error.createBranchHere'),
        run: () => void stores.openDialog('branch-create-dialog', { startPoint: 'HEAD', checkout: true }),
      },
    ],
  });
}

function routeUndoUnavailable({ e, stores }: Routing): void {
  const reason = detailString(e, 'reason');
  showError(e, { message: reason ? stores.undo.reasonText({ reason, entry: stores.undo.entry }) : e.message });
}

/**
 * The other codes are just shown: UNRESOLVED_CONFLICTS, NOT_A_REPO and UNSUPPORTED_REPO_FORMAT (off-opening from the
 * reception, e.g. clone, the error remains visible), then NETWORK, GIT_FAILED, ALREADY_EXISTS, INVALID_ARGUMENT,
 * INDEX_CONFLICT, UNSUPPORTED_MERGES…
 */
const routeOther: RouteStep = ({ e }) => showError(e);


const PRESENT_ROUTES: Partial<Record<ErrorCode, RouteStep>> = {
  DIRTY_WORKTREE: routeDirtyWorktree,
  UNTRACKED_WOULD_BE_OVERWRITTEN: routeUntrackedOverwritten,
  IDENTITY_MISSING: routeIdentityMissing,
  AUTH_REQUIRED: routeAuthRequired,
  REJECTED_NON_FF: routeRejectedNonFf,
  NOT_MERGED: routeNotMerged,
  BUSY: routeBusy,
  CANCELLED: routeCancelled,
  DETACHED_HEAD: routeDetachedHead,
  UNDO_UNAVAILABLE: routeUndoUnavailable,
};

// ── Routage

function route(e: AppError, ctx: ErrorContext, owner: Session): void {
  const routing: Routing = { e, ctx, owner, stores: captureStores(owner) };
  // 1. Supported by the caller (error under a field...).
  if (ctx.onError?.(e)) return;

  // 2. Gestionnaires de domaine.
  for (const h of handlers.get(e.code) ?? []) if (h(e, ctx)) return;

  // 3 + 4. Socle.
  const stateStep = STATE_ROUTES[e.code];
  if (stateStep) {
    stateStep(routing);
    return;
  }
  if (ctx.quiet) return;
  (PRESENT_ROUTES[e.code] ?? routeOther)(routing);
}

/**
 * The session an error belongs to: the tab of `ctx.repoId`, the active one without it, `null` if that tab is closed.
 */
function ownerOf(ctx: ErrorContext): Session | null {
  const { repoId } = ctx;
  if (repoId === null || repoId === undefined) return activeSession.current;
  const tab = workspace.tabs.find((candidate) => candidate.repoId === repoId);
  if (tab) return tab;
  return activeSession.current.repoId === repoId ? activeSession.current : null;
}

/**
 * An error of a background tab: flag the tab, apply state updates now, and offer a toast that brings the tab forward.
 */
function deferToTab(e: AppError, ctx: ErrorContext, owner: Session): void {
  owner.attention = true;
  // State updates remain immediate; interactive errors wait until their tab is active.
  const stateOnly = e.code === 'CONFLICT' || e.code === 'STALE' ||
    (e.code === 'NOT_FOUND' && e.details?.what === 'workdir');
  if (stateOnly) route(e, { ...ctx, quiet: true }, owner);
  const cancel = () => toast.dismiss(notification);
  const notification = toast.error(e.message, {
    title: owner.info?.name,
    actions: [{ testid: 'toast-view-repo-btn', label: t('tabs.view'), run: () => {
      if (!workspace.activate(owner)) return;
      owner.cancellations.delete(cancel);
      toast.dismiss(notification);
      if (!stateOnly) handleError(e, ctx);
    } }],
  });
  owner.cancellations.add(cancel);
}

/**
 * Single input point for presenting an error. Normalizes to `AppError`, route, and returns it.
 * To call in the `catch` of any commands that are not passed by `runWrite`; `runWrite` already calls it.
 */
export function handleError(err: unknown, ctx: ErrorContext = {}): AppError {
  const e = toAppError(err);
  try {
    const owner = ownerOf(ctx);
    if (!owner) return e; // A closed tab cannot mutate or prompt in the active repository.
    if (owner !== activeSession.current && !ctx.quiet) deferToTab(e, ctx, owner);
    else route(e, ctx, owner);
  } catch (inner) {
    console.error("[gitmini] error routing failed", inner, e);
    toast.error(e.message, { title: titleOf(e) });
  }
  return e;
}

/** Connect the complete router to `reportError` (called once on startup, and by testing). */
export function installErrorRouting(): void {
  setErrorSink((e, ctx) => {
    handleError(e, ctx);
  });
}
