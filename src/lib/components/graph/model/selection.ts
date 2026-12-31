// Graphic selection: PURE logic of click, `Mod`+click, `Shift`+click and keyboard navigation.
// The selection is stored by oid (never by row); only commits are included in a multiple selection.
import type { Selection } from '$lib/stores/graph.svelte';

export interface RowInfo {
  /** Real rang (−1 = line WIP of the opened worktree; below, the WIP lines of the other worktrees). */
  index: number;
  /** `worktree-wip`: another worktree's WIP line. It is never selected: it opens that worktree (`path`). */
  kind: 'wip' | 'commit' | 'stash' | 'worktree-wip';
  oid: string;
  stashIndex: number | null;
  path?: string;
}

export interface Mods {
  mod: boolean;
  shift: boolean;
}

/** Line at the real row `index` (`null` if it is not loaded). */
export type RowGetter = (index: number) => RowInfo | null;

export interface Picked {
  selection: Selection;
  /** Rank of the anchor of the beaches (`Shift`) and rank of the keyboard cursor after the gesture. */
  anchorRow: number;
  cursorRow: number;
}

/** Commits between two rows (both ends included), from `from` to `to`, without WIP or stash; unloaded rows skipped. */
export function commitsBetween(from: number, to: number, getRow: RowGetter): RowInfo[] {
  const step = from <= to ? 1 : -1;
  const out: RowInfo[] = [];
  for (let i = from; step > 0 ? i <= to : i >= to; i += step) {
    const r = getRow(i);
    if (r && r.kind === 'commit') out.push(r);
  }
  return out;
}

function single(row: RowInfo): Selection {
  if (row.kind === 'wip') return { kind: 'wip' };
  if (row.kind === 'stash') return { kind: 'stash', oid: row.oid, index: row.stashIndex ?? 0 };
  return { kind: 'commits', oids: [row.oid], anchor: row.oid };
}

/** The anchor of ranges and the way to read the rows: what a click or a key press needs besides the selection. */
export interface PickContext {
  /** Row of the current anchor of ranges (`null` if unknown). */
  anchorRow: number | null;
  getRow: RowGetter;
}

type CommitsSelection = Extract<Selection, { kind: 'commits' }>;

/** `Shift`+click: the range from the anchor row to `row`; `null` when the anchor is not part of it (not loaded). */
function pickRange(cur: CommitsSelection, row: RowInfo, anchorRow: number, getRow: RowGetter): Picked | null {
  const range = commitsBetween(anchorRow, row.index, getRow);
  // The anchor must be part of the range (outside the loaded pages it is not: fall back on a plain click).
  if (range[0]?.oid !== cur.anchor) return null;
  const selection: Selection = { kind: 'commits', oids: range.map((r) => r.oid), anchor: cur.anchor };
  return { selection, anchorRow, cursorRow: row.index };
}

/** `Mod`+click on a commit: adds it to the selection, or removes it when it is already part of it. */
function pickToggle(cur: CommitsSelection, row: RowInfo, anchorRow: number | null): Picked {
  const here = row.index;
  if (!cur.oids.includes(row.oid)) {
    const added: Selection = { kind: 'commits', oids: [...cur.oids, row.oid], anchor: row.oid };
    return { selection: added, anchorRow: here, cursorRow: here };
  }
  const oids = cur.oids.filter((o) => o !== row.oid);
  if (oids.length === 0) return { selection: { kind: 'none' }, anchorRow: here, cursorRow: here };
  const anchor = cur.anchor === row.oid ? oids[0]! : cur.anchor;
  const keepAnchorRow = anchor === cur.anchor && anchorRow !== null;
  return { selection: { kind: 'commits', oids, anchor }, anchorRow: keepAnchorRow ? anchorRow : here, cursorRow: here };
}

/** Click on a row. */
export function pick(cur: Selection, row: RowInfo, mods: Mods, ctx: PickContext): Picked {
  const plain: Picked = { selection: single(row), anchorRow: row.index, cursorRow: row.index };
  if (row.kind !== 'commit' || cur.kind !== 'commits') return plain;
  if (mods.shift && ctx.anchorRow !== null) return pickRange(cur, row, ctx.anchorRow, ctx.getRow) ?? plain;
  if (mods.mod) return pickToggle(cur, row, ctx.anchorRow);
  return plain;
}

export type NavKey = 'ArrowUp' | 'ArrowDown' | 'PageUp' | 'PageDown' | 'Home' | 'End';

export const NAV_KEYS: ReadonlySet<string> = new Set<NavKey>(
  ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End'],
);

/** Rows a key moves the cursor by (the arrows of a cursor-less selection land on `fallback` without moving). */
function navDelta(key: Exclude<NavKey, 'Home' | 'End'>, cursor: number | null, step: number): number {
  switch (key) {
    case 'ArrowDown':
      return cursor === null ? 0 : 1;
    case 'ArrowUp':
      return cursor === null ? 0 : -1;
    case 'PageDown':
      return step;
    case 'PageUp':
      return -step;
  }
}

/**
 * Row a navigation key leads to. `cursor`: cursor row (`null` = nothing selected: the arrows then aim at
 * `fallback`); `rowCount`: number of rows in the log (known or estimated); `End` is the last row.
 */
export function navTarget(
  key: NavKey,
  cursor: number | null,
  o: { rowCount: number; wip: boolean; fallback: number; step: number },
): number {
  const min = o.wip ? -1 : 0;
  const max = Math.max(min, o.rowCount - 1);
  if (key === 'Home') return min;
  if (key === 'End') return max;
  const target = (cursor ?? o.fallback) + navDelta(key, cursor, o.step);
  return Math.min(max, Math.max(min, target));
}

/** Applies a keyboard move: `extend` (Shift) extends the range from the anchor when the target is a commit. */
export function navigate(cur: Selection, target: RowInfo, extend: boolean, ctx: PickContext): Picked {
  return pick(cur, target, { mod: false, shift: extend }, ctx);
}
