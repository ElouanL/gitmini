// Refusal of cherry_pick / revert_commit backend (09 "Preconditions"). `DIRTY_WORKTREE` and
// `UNTRACKED_WOULD_BE_OVERWRITTEN` keep the toasts of the base ("Stasher and try again").
// The base resets the managers between two tests (`resetErrorHandlers`), the tests register them again.
import { t, tp } from '$i18n/index';
import { registerErrorHandler } from '$lib/errors';
import { toast } from '$lib/stores/toast.svelte';
import { headBranchName } from '../branches/common';

/** Text of the refusals the backend explains through `details`; `null` for any other one. */
function refusalMessage(details: Record<string, unknown>): string | null {
  if (details.field === 'head') return t('pick.error.noHead');
  if (details.field !== 'oids') return null;
  if (details.reason === 'already-in-head') {
    const n = Array.isArray(details.oids) ? details.oids.length : 1;
    return tp('pick.error.alreadyInHead', n, { branch: headBranchName() ?? 'HEAD' });
  }
  return details.reason === 'not-in-head' ? t('pick.error.notInHead') : null;
}

export function registerPickErrorHandlers(): void {
  registerErrorHandler('INVALID_ARGUMENT', (e, ctx) => {
    if (ctx.command !== 'cherry_pick' && ctx.command !== 'revert_commit') return false;
    const message = refusalMessage(e.details ?? {});
    if (message === null) return false;
    toast.error(message, { title: t('error.title.INVALID_ARGUMENT') });
    return true;
  });
}
