// Front side of the log pages: PURE functions on `LogPage[]` (the `graph` store holds at most 6 of them).
// A page covers the rows from `start` up to `start + rows.length` (excluded), and two pages never overlap: the most
// recent one wins. The next page is preloaded by `cursor` when the window comes within 200 rows of the end of the
// loaded data. A freed page (the one furthest from the scroll position) is reloaded by `startRow`, and a hole (after
// a jump or a freed page) is filled by `startRow` aligned on the 500-row grid.
import type { GraphRow, LogPage } from '$lib/ipc/types';
import { MAX_PAGES, PAGE_LIMIT, PREFETCH_ROWS } from './geometry';

export const pageEnd = (p: LogPage): number => p.start + p.rows.length;

export function sortPages(pages: readonly LogPage[]): LogPage[] {
  return [...pages].sort((a, b) => a.start - b.start);
}

/** Page that contains the row `row`, or `null`. */
export function findPage(pages: readonly LogPage[], row: number): LogPage | null {
  for (const p of pages) if (row >= p.start && row < p.start + p.rows.length) return p;
  return null;
}

/** End (exclusive) of loaded data, all holes combined. */
export function loadedEnd(pages: readonly LogPage[]): number {
  let end = 0;
  for (const p of pages) end = Math.max(end, pageEnd(p));
  return end;
}

/** End of history if it is known by pages (the last page has no cursor), otherwise `Infinity`. */
export function historyEnd(pages: readonly LogPage[]): number {
  const last = sortPages(pages).at(-1);
  return last && last.nextCursor === null && last.rows.length > 0 ? pageEnd(last) : Number.POSITIVE_INFINITY;
}

/** First unloaded row of `[from, to]` (both ends included, `to` bounded by `limit - 1`), or `null`. */
export function firstMissing(
  pages: readonly LogPage[],
  from: number,
  to: number,
  limit = Number.POSITIVE_INFINITY,
): number | null {
  let r = Math.max(0, from);
  const end = Math.min(to, limit - 1);
  while (r <= end) {
    const p = findPage(pages, r);
    if (!p) return r;
    r = pageEnd(p);
  }
  return null;
}

/** Subpage `[from, to)` (global rows); the cursor is kept only if the end of the original page is kept. */
export function slicePage(p: LogPage, from: number, to: number): LogPage {
  const a = Math.max(from, p.start);
  const b = Math.min(to, pageEnd(p));
  const nextCursor = b === pageEnd(p) ? p.nextCursor : null;
  return { ...p, start: a, rows: p.rows.slice(a - p.start, b - p.start), nextCursor };
}

/** Adds `incoming`: it prevails over the rows it covers (the pages it covers are trimmed). Sorted by `start`. */
export function mergePage(pages: readonly LogPage[], incoming: LogPage): LogPage[] {
  if (incoming.rows.length === 0) return sortPages(pages);
  const s = incoming.start;
  const e = pageEnd(incoming);
  const out: LogPage[] = [];
  for (const p of pages) {
    const ps = p.start;
    const pe = pageEnd(p);
    if (pe <= s || ps >= e) out.push(p);
    else {
      if (ps < s) out.push(slicePage(p, ps, s));
      if (pe > e) out.push(slicePage(p, e, pe));
    }
  }
  out.push(incoming);
  return sortPages(out);
}

function distance(p: LogPage, row: number): number {
  const s = p.start;
  const e = pageEnd(p) - 1;
  if (row < s) return s - row;
  if (row > e) return row - e;
  return 0;
}

/** Frees the pages furthest from `centerRow` to keep only `max` of them (6 by default). */
export function evictFarthest(pages: readonly LogPage[], centerRow: number, max = MAX_PAGES): LogPage[] {
  const out = sortPages(pages);
  while (out.length > max) {
    let worst = 0;
    let worstD = -1;
    for (let i = 0; i < out.length; i++) {
      const d = distance(out[i]!, centerRow);
      if (d > worstD) {
        worstD = d;
        worst = i;
      }
    }
    out.splice(worst, 1);
  }
  return out;
}

/** A page to ask for: the next one by cursor, or an arbitrary one by its first row. */
export type LoadRequest =
  | { kind: 'cursor'; cursor: string; start: number }
  | { kind: 'startRow'; startRow: number; limit: number };

export interface PlanInput {
  pages: readonly LogPage[];
  /** Visible real rows (the margin of 10 rows included). */
  firstRow: number;
  lastRow: number;
  /** `total` when the index is complete. */
  total: number | null;
  /** Row from which the backend answered "nothing" (guard against an endless loop of requests). */
  exhaustedAt?: number | null;
}

/**
 * Next page to ask, or `null` if everything that is visible (and then preloaded to 200 rows) is loaded.
 * The visible rows come before the preloading. The missing row that touches the end of a loaded page is loaded by its
 * cursor; otherwise by `startRow`, aligned to 500 and bounded by the next page already loaded.
 */
export function planLoad(inp: PlanInput): LoadRequest | null {
  const pages = sortPages(inp.pages);
  const limit = Math.min(
    inp.total ?? Number.POSITIVE_INFINITY,
    inp.exhaustedAt ?? Number.POSITIVE_INFINITY,
    historyEnd(pages),
  );
  const regions: [number, number][] = [
    [inp.firstRow, inp.lastRow],
    [inp.firstRow - PREFETCH_ROWS, inp.lastRow + PREFETCH_ROWS],
  ];
  for (const [a, b] of regions) {
    const m = firstMissing(pages, a, b, limit);
    if (m !== null) return requestFor(pages, m, limit);
  }
  return null;
}

function requestFor(pages: readonly LogPage[], m: number, rowLimit: number): LoadRequest {
  const prev = pages.find((p) => pageEnd(p) === m);
  if (prev && prev.nextCursor) return { kind: 'cursor', cursor: prev.nextCursor, start: m };
  const start = Math.floor(m / PAGE_LIMIT) * PAGE_LIMIT;
  const next = pages.find((p) => p.start > m);
  const gapEnd = next ? next.start : Number.POSITIVE_INFINITY;
  const limit = Math.max(1, Math.min(PAGE_LIMIT, gapEnd - start, rowLimit - start));
  return { kind: 'startRow', startRow: start, limit };
}

const matchedSets = new WeakMap<LogPage, ReadonlySet<number>>();

/** The rows a page reports as matching the filter, as a set (built once per page); `null` if asked without filter. */
function matchedOf(p: LogPage): ReadonlySet<number> | null {
  if (!p.matched) return null;
  let set = matchedSets.get(p);
  if (!set) {
    set = new Set(p.matched);
    matchedSets.set(p, set);
  }
  return set;
}

/** View on a set of pages: `row(i)` is O(1) when walking consecutive rows (the last page is remembered). */
export class PageView {
  readonly pages: readonly LogPage[];
  #last: LogPage | null = null;

  constructor(pages: readonly LogPage[]) {
    this.pages = pages;
  }

  page(row: number): LogPage | null {
    const l = this.#last;
    if (l && row >= l.start && row < l.start + l.rows.length) return l;
    const p = findPage(this.pages, row);
    if (p) this.#last = p;
    return p;
  }

  row(row: number): GraphRow | null {
    const p = this.page(row);
    return p ? (p.rows[row - p.start] ?? null) : null;
  }

  /** A loaded row that the filter in force does not match (false: matches, not loaded, or no filter on its page). */
  isUnmatched(row: number): boolean {
    const p = this.page(row);
    const set = p ? matchedOf(p) : null;
    return set !== null && !set.has(row);
  }

  authorName(row: number): string {
    const p = this.page(row);
    const r = p?.rows[row - p.start];
    return p && r ? (p.authors[r.author]?.name ?? '') : '';
  }

  authorEmail(row: number): string {
    const p = this.page(row);
    const r = p?.rows[row - p.start];
    return p && r ? (p.authors[r.author]?.email ?? '') : '';
  }

  /** Row of an oid among the loaded rows, or -1. */
  rowOf(oid: string): number {
    return this.#rowOfKind(oid, 'commit');
  }

  /** Row of a stash entry among the loaded rows, or -1. */
  rowOfStash(oid: string): number {
    return this.#rowOfKind(oid, 'stash');
  }

  #rowOfKind(oid: string, kind: GraphRow['kind']): number {
    for (const p of this.pages) {
      for (let i = 0; i < p.rows.length; i++) {
        const r = p.rows[i]!;
        if (r.oid === oid && r.kind === kind) return p.start + i;
      }
    }
    return -1;
  }
}
