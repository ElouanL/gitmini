// Connect backend events to stores (03 "Refreshment"). Any refresh is targeted.
//
// A `refs` or `head` event reloads `refs_list` and then the visible page of the graph (roundOid, retained selection),
// plus `remote_list` for `refs`, and `worktree_list` (what is checked out where) followed by `worktree_changes`
// (also on window focus and every 15 s, because nothing watches the other worktrees).
// An `index` or `worktree` event reloads `status_get`. A `stash` event reloads `stash_list` and then the visible page
// of the graph. Every event schedules `undo_peek` (debounced by 50 ms).
//
// Only one request per type is in flight: an event received during the request restarts it once at the end
// (coalescence).
import { onEvent } from '../ipc/events';
import { lifecycle } from '../lifecycle.svelte';
import type { ChangeKindEv, RepoChanged } from '../ipc/types';
import { captureStores } from './context';
import { repo } from './repo.svelte';
import { activeSession, type Session } from './session.svelte';
import { opFor } from './op.svelte';
import { graph } from './graph.svelte';
import { ui } from './ui.svelte';

function findSession(repoId: number): Session | undefined {
  return repo.tabs.find((tab) => tab.repoId === repoId)
    ?? (activeSession.current.repoId === repoId ? activeSession.current : undefined);
}

/**
 * Reload the refs, remotes, worktrees and stashes that `refs` / `head` / `stash` events invalidate, then the visible
 * graph page.
 */
function reloadRefState(owner: Session, kinds: ReadonlySet<ChangeKindEv>): void {
  const { graph, refs } = captureStores(owner);
  const gen = owner.gen;
  const refsChanged = kinds.has('refs') || kinds.has('head');
  const stashChanged = kinds.has('stash');
  if (!refsChanged && !stashChanged) return;
  const reloads: Promise<void>[] = [];
  if (refsChanged) reloads.push(refs.reloadRefs());
  if (kinds.has('refs')) void refs.reloadRemotes();
  // Another worktree appearing, going, being locked or moving onto a branch is reported as `refs`.
  if (refsChanged) void refs.reloadWorktrees();
  if (stashChanged) reloads.push(refs.reloadStashes());
  void Promise.all(reloads)
    .then(() => {
      if (owner.isCurrent(gen)) void graph.refreshVisible();
    })
    .catch((e) => console.error("[gitmini] graph refresh after a refs change failed", e));
}

/** Kinds of event after which the file status may have changed. */
const STATUS_KINDS: readonly ChangeKindEv[] = ['index', 'worktree', 'head', 'refs'];

export function handleRepoChanged(ev: RepoChanged): void {
  if (lifecycle.updating) return;
  const owner = findSession(ev.repoId);
  if (!owner || owner.missing) return;
  const { status, undo } = captureStores(owner);
  const kinds = new Set(ev.kinds);
  reloadRefState(owner, kinds);
  if (STATUS_KINDS.some((kind) => kinds.has(kind))) void status.refresh();
  undo.peekSoon();
}

/**
 * How often the changed-file counters of the other worktrees are reread while the window is visible: nothing watches
 * their folders (an editor or an agent working there raises no event here), so this and the window focus are what keep
 * the Worktrees list and the graph's WIP lines honest.
 */
export const WORKTREE_CHANGES_POLL_MS = 15_000;

function pollWorktreeChanges(): void {
  if (lifecycle.updating || (typeof document !== 'undefined' && document.visibilityState === 'hidden')) return;
  const owner = activeSession.current;
  if (owner.missing || owner.repoId === null) return;
  const { refs } = captureStores(owner);
  if (refs.hasLinkedWorktrees) void refs.reloadWorktreeChanges();
}

let unsubscribe: (() => void)[] = [];
export function wireEvents(): void {
  unwireEvents();
  const initial = captureStores();
  initial.graph.onIndexComplete(() => {
    if (initial.session.repoId === null || initial.repo.missing) return;
    void initial.refs.reloadRefs();
    void initial.status.refresh();
  });
  unsubscribe = [
    onEvent('repo:changed', handleRepoChanged),
    onEvent('op:progress', (progress) => {
      for (const owner of new Set([...repo.tabs, activeSession.current])) opFor(owner).progress(progress);
    }),
    onEvent('op:state', (event) => {
      const owner = findSession(event.repoId);
      if (!owner) return;
      const { op, status, undo } = captureStores(owner);
      op.setState(event.state);
      if (owner !== activeSession.current && event.state && event.state.phase !== 'running') owner.attention = true;
      void status.refresh();
      undo.peekSoon();
    }),
  ];
  if (typeof window !== 'undefined') {
    window.addEventListener('focus', pollWorktreeChanges);
    const timer = setInterval(pollWorktreeChanges, WORKTREE_CHANGES_POLL_MS);
    unsubscribe.push(() => {
      window.removeEventListener('focus', pollWorktreeChanges);
      clearInterval(timer);
    });
  }
}
export function unwireEvents(): void {
  for (const off of unsubscribe) off();
  unsubscribe = [];
}

/** commit-graph tip: more than 50,000 commits in a repository without commit-graph. */
export function updateCommitGraphHint(): void {
  const total = graph.total;
  if (repo.info && !repo.info.hasCommitGraph && total !== null && total > 50_000) ui.showHint('commit-graph');
}
