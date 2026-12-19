// Tabs of one repository: a repository opened at several worktrees has one tab each, which sit together and say which
// branch they are on (two folders can share a name, and the folder alone tells little).
import type { HeadInfo, RepoInfo } from '../ipc/types';

/**
 * Two open repositories are worktrees of the same one: they share `commonDir`, and at least one is a linked worktree
 * (two main worktrees never share it, so a fixture or a copy that only repeats the path is not a sibling).
 */
export function sameRepository(a: RepoInfo | null, b: RepoInfo | null): boolean {
  if (!a || !b || a.workdir === b.workdir || a.commonDir !== b.commonDir) return false;
  return a.gitDir !== a.commonDir || b.gitDir !== b.commonDir;
}

/** Where a new tab goes: right after the last tab of its repository, else at the end. */
export function insertionIndex(open: readonly (RepoInfo | null)[], added: RepoInfo): number {
  for (let i = open.length - 1; i >= 0; i--) if (sameRepository(open[i]!, added)) return i + 1;
  return open.length;
}

/**
 * Worktree folders are usually named after the repository (`app`, `app-login`, `app-fix`): once that prefix is
 * dropped, what is left (`login`, `fix`) tells them apart in a narrow list. The full path stays in the tooltip.
 */
export function worktreeLabel(
  w: { name: string; isMain: boolean }, all: readonly { name: string; isMain: boolean }[],
): string {
  const main = all.find((other) => other.isMain);
  if (w.isMain || !main) return w.name;
  const rest = w.name.startsWith(main.name) ? w.name.slice(main.name.length) : '';
  const stripped = rest.replace(/^[-_.]+/, '');
  // Only a real separator counts (`app-login`, not `application`), and something must be left.
  return rest !== stripped && stripped !== '' ? stripped : w.name;
}

/** What a tab says about its HEAD: the branch, or `detached <short oid>`; nothing while unknown or unborn. */
export function headLabel(head: HeadInfo | null | undefined, detached: (shortOid: string) => string): string | null {
  if (!head) return null;
  if (head.branch) return head.branch;
  return head.detached && head.oid ? detached(head.oid.slice(0, 7)) : null;
}
