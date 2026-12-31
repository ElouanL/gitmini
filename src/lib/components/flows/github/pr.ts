// Pull requests (10 §GitHub): pure checks and the entry point shared by the branch menu, the palette and the dialog.
import { captureStores } from '$lib/stores/context';
import { hasDialog } from '$lib/dialogs/registry';
import { commands } from '$lib/ipc/commands';
import { reportError } from '$lib/errors/report';
import { activeSession, type Session } from '$lib/stores/session.svelte';

/** GitHub's limit on the title of a pull request (counted in characters, like the backend). */
export const MAX_TITLE = 256;

export type TitleProblem = 'empty' | 'long';

export function titleProblem(title: string): TitleProblem | null {
  const n = [...title.trim()].length;
  if (n === 0) return 'empty';
  return n > MAX_TITLE ? 'long' : null;
}

/** Opens `url` in the browser (`open_external`); a failure is reported, never thrown. */
export function openUrl(url: string): void {
  commands
    .openExternal({ target: { kind: 'url', url } })
    .catch((e: unknown) => reportError(e, { command: 'open_external' }));
}

/**
 * Starts a pull request for the published branch `branchName`: the form when GitHub login is available in this build,
 * otherwise the pre-filled "compare" page of GitHub in the browser (`github_open_pr`).
 */
export async function createPullRequest(branchName: string, owner: Session = activeSession.current): Promise<void> {
  if (hasDialog('github-pr-dialog')) {
    await captureStores(owner).openDialog('github-pr-dialog', { branch: branchName });
    return;
  }
  await (await import('../remotes/remote-ops')).openPullRequest(branchName, owner);
}
