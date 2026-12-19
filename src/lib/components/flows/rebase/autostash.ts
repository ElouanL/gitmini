import { activeSession, type Session } from '$lib/stores/session.svelte';

// Autostash of a rebase (07 "Warning" 4, "Returns"): if the reapplication of the changes conflicts, git keeps the
// stash and gitmini says it with an information toast ("Your changes have been kept in a stash (stash@{0})").
// The front deduces it from the list of stashes before and after the operation.
import { t } from '$i18n/index';
import { toast } from '$lib/stores/toast.svelte';
import { reloadStashCount } from '../branches/ops';

/**
 * Is the stash of the autostash still on the list?
 * - `held = false`: the operation has just created it (launch), so it is kept if the list has grown.
 * - `held = true`: it already existed during the break (`RepoOpState.autostash`, Continue / Skip). A successful
 *   reapplication drops it, so it is kept if the list has not shrunk.
 */
export function autostashRetained(before: number, after: number, held: boolean): boolean {
  return held ? after >= before : after > before;
}

/** Rereads stashes after a rebase that has been completed and warns if changes have remained in a stash. */
export async function noteRebaseAutostash(
  stashesBefore: number,
  held: boolean,
  owner: Session = activeSession.current,
): Promise<void> {
  const after = await reloadStashCount(owner);
  if (after !== null && autostashRetained(stashesBefore, after, held)) toast.info(t('rebase.autostashKept'));
}
