// What another worktree has changed, from the best source there is: its own tab when one is open on it (that status is
// live), else the counters the backend gave for it (`worktree_changes`, reread on focus and every 15 s).
import type { FileStatus, WorktreeInfo } from '../ipc/types';
import { worktreeLabel } from './worktree-tabs';
import type { RefsStore } from './refs.svelte';
import { repo as tabs } from './repo.svelte';
import { statusFor } from './status.svelte';

export interface WipCounts {
  /** Files with any change. */
  files: number;
  staged: number;
  unstaged: number;
  conflicts: number;
}

/** Counters of a live status: how many files have something staged, unstaged or in conflict. */
function countFiles(files: readonly FileStatus[]): WipCounts {
  let staged = 0;
  let unstaged = 0;
  let conflicts = 0;
  for (const f of files) {
    if (f.staged !== null) staged++;
    if (f.unstaged !== null) unstaged++;
    if (f.conflict !== null) conflicts++;
  }
  return { files: files.length, staged, unstaged, conflicts };
}

/** `null` when the worktree is the current one (its status is the WIP line itself), gone, or not known yet. */
export function wipCounts(w: WorktreeInfo, refs: Pick<RefsStore, 'worktreeChanges'>): WipCounts | null {
  if (w.isCurrent || w.missing) return null;
  const tab = tabs.tabs.find((owner) => owner.info?.workdir === w.path);
  if (tab) return countFiles(statusFor(tab).files);
  const c = refs.worktreeChanges[w.path];
  return c ? { files: c.files, staged: c.staged, unstaged: c.unstaged, conflicts: c.conflicts } : null;
}

/** A line of the graph for another worktree that has changes: where it hangs (its HEAD) and what it shows. */
export interface OtherWip {
  path: string;
  /** Shown name: the folder without the repository prefix the worktrees share. */
  name: string;
  /** Its checked-out commit: the line hangs from it. `null` for an unborn branch. */
  headOid: string | null;
  unstaged: number;
  staged: number;
  conflicts: number;
  files: number;
}

/**
 * The other worktrees with changes, in the order of the Worktrees list (main first), for the graph's WIP lines. A
 * worktree whose counters are not known yet, or that has none, has no line.
 */
export function otherWips(refs: Pick<RefsStore, 'worktrees' | 'worktreeChanges'>): OtherWip[] {
  const out: OtherWip[] = [];
  for (const w of refs.worktrees) {
    const c = wipCounts(w, refs);
    if (!c || c.files === 0) continue;
    out.push({ path: w.path, name: worktreeLabel(w, refs.worktrees), headOid: w.head.oid, ...c });
  }
  return out;
}
