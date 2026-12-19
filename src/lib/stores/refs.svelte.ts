// Store `refs`: `RefsSnapshot`, remotes and stashes (sidebar, toolbar, menus).
import { commands } from '../ipc/commands';
import type {
  BranchInfo, HeadInfo, RefsSnapshot, RemoteInfo, StashEntry, WorktreeChanges, WorktreeInfo,
} from '../ipc/types';
import { reportError } from '../errors/report';
import { createCoalescer } from './schedule';
import { scopedStore, type Session } from './session.svelte';

export function headFromRefs(s: RefsSnapshot): HeadInfo {
  switch (s.head.kind) {
    case 'branch':
      return { branch: s.head.name, oid: s.local.find((b) => b.isHead)?.oid ?? null, detached: false, unborn: false };
    case 'detached':
      return { branch: null, oid: s.head.oid, detached: true, unborn: false };
    case 'unborn':
      return { branch: s.head.name, oid: null, detached: false, unborn: true };
  }
}

export class RefsStore {
  constructor(readonly owner: Session) {}
  snapshot = $state.raw<RefsSnapshot | null>(null);
  remotes = $state.raw<RemoteInfo[]>([]);
  stashes = $state.raw<StashEntry[]>([]);
  /** The main worktree, then the linked ones; the sidebar shows them once there is more than one. */
  worktrees = $state.raw<WorktreeInfo[]>([]);
  /**
   * How many files the other worktrees have changed, by root path, as the backend counts them (at most 32 are asked).
   * A worktree that has a tab is read from that tab's live status instead (`wipCounts`); one that left the list, or
   * whose folder is gone, has no entry.
   */
  worktreeChanges = $state.raw<Record<string, WorktreeChanges>>({});

  readonly #refs = createCoalescer(async () => {
    const repoId = this.owner.repoId;
    if (repoId === null) return;
    const gen = this.owner.gen;
    try {
      const s = await commands.refsList({ repoId });
      if (this.owner.isCurrent(gen)) this.snapshot = s;
    } catch (e) {
      if (!this.owner.isCurrent(gen)) return;
      reportError(e, { repoId: this.owner.repoId, command: 'refs_list', quiet: true });
    }
  });

  readonly #remotes = createCoalescer(async () => {
    const repoId = this.owner.repoId;
    if (repoId === null) return;
    const gen = this.owner.gen;
    try {
      const r = await commands.remoteList({ repoId });
      if (this.owner.isCurrent(gen)) this.remotes = r;
    } catch (e) {
      if (!this.owner.isCurrent(gen)) return;
      reportError(e, { repoId: this.owner.repoId, command: 'remote_list', quiet: true });
    }
  });

  readonly #stashes = createCoalescer(async () => {
    const repoId = this.owner.repoId;
    if (repoId === null) return;
    const gen = this.owner.gen;
    try {
      const s = await commands.stashList({ repoId });
      if (this.owner.isCurrent(gen)) this.stashes = s;
    } catch (e) {
      if (!this.owner.isCurrent(gen)) return;
      reportError(e, { repoId: this.owner.repoId, command: 'stash_list', quiet: true });
    }
  });

  readonly #worktrees = createCoalescer(async () => {
    const repoId = this.owner.repoId;
    if (repoId === null) return;
    const gen = this.owner.gen;
    try {
      const w = await commands.worktreeList({ repoId });
      if (!this.owner.isCurrent(gen)) return;
      this.worktrees = w;
      // The list moved (added, removed, switched branch): the counters may have too.
      if (w.length > 1) void this.#changes.trigger();
      else if (Object.keys(this.worktreeChanges).length) this.worktreeChanges = {};
    } catch (e) {
      if (!this.owner.isCurrent(gen)) return;
      reportError(e, { repoId: this.owner.repoId, command: 'worktree_list', quiet: true });
    }
  });

  readonly #changes = createCoalescer(async () => {
    const repoId = this.owner.repoId;
    if (repoId === null) return;
    const gen = this.owner.gen;
    const paths = this.worktrees.filter((w) => !w.isCurrent && !w.missing).map((w) => w.path);
    if (paths.length === 0) {
      if (Object.keys(this.worktreeChanges).length) this.worktreeChanges = {};
      return;
    }
    try {
      const got = await commands.worktreeChanges({ repoId, paths });
      if (!this.owner.isCurrent(gen)) return;
      this.worktreeChanges = Object.fromEntries(got.map((c) => [c.path, c]));
    } catch (e) {
      if (!this.owner.isCurrent(gen)) return;
      reportError(e, { repoId: this.owner.repoId, command: 'worktree_changes', quiet: true });
    }
  });

  reloadRefs(): Promise<void> {
    return this.#refs.trigger();
  }
  reloadRemotes(): Promise<void> {
    return this.#remotes.trigger();
  }
  reloadStashes(): Promise<void> {
    return this.#stashes.trigger();
  }
  reloadWorktrees(): Promise<void> {
    return this.#worktrees.trigger();
  }
  /** Reread the changed-file counters of the other worktrees (window focus, a timer, a changed list). */
  reloadWorktreeChanges(): Promise<void> {
    return this.#changes.trigger();
  }

  /** Branch commands return the new `RefsSnapshot`: to apply as is. */
  apply(snapshot: RefsSnapshot): void {
    this.snapshot = snapshot;
  }
  /** The commands of stash return the new list. */
  applyStashes(list: StashEntry[]): void {
    this.stashes = list;
  }

  reset(): void {
    this.snapshot = null;
    this.remotes = [];
    this.stashes = [];
    this.worktrees = [];
    this.worktreeChanges = {};
  }

  get head(): HeadInfo | null {
    return this.snapshot ? headFromRefs(this.snapshot) : null;
  }
  get currentBranch(): BranchInfo | null {
    return this.snapshot?.local.find((b) => b.isHead) ?? null;
  }
  /** Another worktree exists: the sidebar section and the "checked out in" marks only appear then. */
  get hasLinkedWorktrees(): boolean {
    return this.worktrees.length > 1;
  }
  /** The other worktree that has local branch `name` checked out (git allows each branch in one worktree only). */
  worktreeOfBranch(name: string): WorktreeInfo | null {
    return this.worktrees.find((w) => !w.isCurrent && w.head.branch === name && !w.head.detached) ?? null;
  }
  get hasGithubRemote(): boolean {
    return this.remotes.some((r) => r.isGithub);
  }
}

const binding = scopedStore('refs', (owner) => new RefsStore(owner));
export const refs = binding.current;
export const refsFor = binding.for;
