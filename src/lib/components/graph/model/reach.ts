// Commits not reachable from HEAD (04 "Overview and Selection": text at 0.75 opacity, `graph.dimUnreachable` setting).
// The log is topological (child before parent), so a single pass from top to bottom is enough. We keep the
// "frontier": the oids expected because a reachable commit has them as a parent. A commit is reachable if it is HEAD
// or on the frontier.
//
// The pass can only start from row 0: only the pages adjacent to the top are classified. The others (after a distant
// jump) are "unknown" and are not faded. Flags are carried by the row object (WeakMap): they disappear with the
// freed pages.
import type { GraphRow, LogPage } from '$lib/ipc/types';
import { pageEnd } from './pages';

export class Reachability {
  #flags = new WeakMap<GraphRow, boolean>();
  #frontier = new Set<string>();
  #end = 0;
  #epoch = -1;
  #head: string | null = null;

  /** Classifies the adjacent pages from row 0 (resumes where the last pass stopped); a new epoch or HEAD restarts. */
  feed(pages: readonly LogPage[], headOid: string | null, epoch: number): void {
    if (epoch !== this.#epoch || headOid !== this.#head) {
      this.#epoch = epoch;
      this.#head = headOid;
      this.#frontier = new Set(headOid ? [headOid] : []);
      this.#end = 0;
    }
    if (!headOid) return;
    for (;;) {
      const page = pages.find((p) => p.start <= this.#end && pageEnd(p) > this.#end);
      if (!page) return;
      for (let r = this.#end; r < pageEnd(page); r++) this.#classify(page.rows[r - page.start]!);
      this.#end = pageEnd(page);
    }
  }

  #classify(row: GraphRow): void {
    if (row.kind === 'stash') {
      this.#flags.set(row, true); // pseudo-commit: Never faded, doesn't propagate anything
      return;
    }
    const reachable = this.#frontier.delete(row.oid);
    this.#flags.set(row, reachable);
    if (reachable) for (const p of row.parents) this.#frontier.add(p);
  }

  /** `false` only if the line is classified "out of line HEAD"; an unknown line is never blurred. */
  isReachable(row: GraphRow): boolean {
    return this.#flags.get(row) ?? true;
  }

  /** Number of lines classified from the top (diagnosis, tests). */
  get classifiedEnd(): number {
    return this.#end;
  }
}
