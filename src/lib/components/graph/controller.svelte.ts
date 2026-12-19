import { captureStores } from '$lib/stores/context';
/* eslint-disable svelte/prefer-svelte-reactivity --
   Set / Map used inside the render loop: intentionally non-reactive (read each frame, never by a template). */
// Graph view controller: virtualized viewport, rendering loop (Canvas + DOM pool), pagination, oid scroll anchors,
// search. Only one `requestAnimationFrame` per frame and no layout reading in the loop (the size comes from the
// ResizeObserver, `scrollTop` from the `scroll` event). Markup and events are in GraphView.svelte / interactions.ts.
import { commands } from '$lib/ipc/commands';
import { isAppError } from '$lib/ipc/transport';
import { beginActivity } from '$lib/activity';
import { perfMark } from '$lib/perf';
import { app } from '$lib/stores/app.svelte';
import { createCoalescer, type Coalescer } from '$lib/stores/schedule';
import { otherWips, type OtherWip } from '$lib/stores/worktree-wip';
import type { GraphRow, LogFilter, LogMatch, LogPage } from '$lib/ipc/types';
import { t, tp } from '$i18n/index';
import { captureAnchor, restoreAnchor, type Anchor } from './model/anchor';
import { sameFilter } from './model/filter';
import { formatGraphDate, avatarColor, initials } from './model/format';
import {
  MAX_LANE_COLS, PAGE_LIMIT, ROW_H, columnLayout, estimateRowCount, hiddenLanes, pageStep, poolSize, rowWindow,
  scrollMapping, scrollToVrow, vrowAtY, type ColumnLayout, type RowWindow,
} from './model/geometry';
import { layoutLabels, type LabelLayout } from './model/labels';
import { PageLoader, TotalProbe } from './model/loader';
import { PageView, historyEnd, loadedEnd, findPage, type LoadRequest } from './model/pages';
import { Reachability } from './model/reach';
import type { RowInfo } from './model/selection';
import { SearchEngine } from './model/search.svelte';
import { draw, type DrawParams, type OtherWipDraw } from './render/renderer';
import { FALLBACK_PALETTE, readPalette, type Palette } from './render/palette';
import { RowPool, bindRow, clearRow, place, setSelected, type RowDesc, type Slot } from './render/pool';
import { RefStack } from './render/ref-stack';

export interface ControllerEls {
  /** View root: carries column width variables (header and lines share them). */
  root: HTMLElement;
  viewport: HTMLElement;
  sizer: HTMLElement;
  stage: HTMLElement;
  canvas: HTMLCanvasElement;
  rows: HTMLElement;
  /** The list of labels over a line (`+n` badge); absent where no hover exists. */
  stack?: HTMLElement;
}

const DRAW_SAMPLES = 600;
/** Number of rows to draw before setting `gitmini:graph-first-paint` (04 / 02 B2: "First 60 rows"). */
const FIRST_PAINT_ROWS = 60;
/** The relative dates ("3 hours ago") are rewritten every minute. */
const CLOCK_TICK_MS = 60_000;
/** How far below the first visible row to look for a commit to anchor the scroll position on. */
const ANCHOR_SCAN_ROWS = 200;
/** Row `startRow` that is far beyond any log: the backend answers with the total once the index is complete. */
const BEYOND_THE_END_ROW = 1_000_000_000;

let active: GraphController | null = null;
/** Mounted view controller (test deck, external actions). */
export function activeGraph(): GraphController | null {
  return active;
}
function setActive(c: GraphController | null): void {
  active = c;
}

/** Device pixel ratio of the window (1 where there is none). */
function currentDpr(): number {
  return typeof window !== 'undefined' ? window.devicePixelRatio || 1 : 1;
}

/** The 2D context of the canvas; `null` where it cannot draw (jsdom does not implement the Canvas). */
function canvasContext(canvas: HTMLCanvasElement): CanvasRenderingContext2D | null {
  // jsdom logs "Not implemented" on `getContext`: nothing is drawn there.
  if (typeof navigator !== 'undefined' && /jsdom/i.test(navigator.userAgent)) return null;
  try {
    return canvas.getContext('2d');
  } catch {
    return null;
  }
}

/** The parameters of `draw` before the first frame fills them in. */
function initialDrawParams(rows: PageView, selected: ReadonlySet<string>, palette: Palette): DrawParams {
  return {
    w: 0, h: 0, dpr: 1, vTop: 0, first: 0, last: 0, wip: false, others: [], graphX: 0, graphW: 0, maxLanes: 0,
    rows, rowCount: 0, selected, stashSelected: null, wipSelected: false, hoverRow: null,
    matchRows: null, matchUpTo: Infinity, filterActive: false,
    headOid: null, wipLane: 0, wipColor: 0, headRow: -3, palette,
  };
}

/** A row with nothing in it: the starting point of the WIP rows and of the skeleton of a row not loaded yet. */
function blankRow(kind: RowDesc['kind'], index: number): RowDesc {
  return {
    kind, index, oid: '', stashIndex: null, summary: '', author: '', avatar: 0, initials: '', date: '', sha: '',
    color: 0, labels: null, wip: null, dim: false, label: '', shallow: false, lane: 0,
  };
}

function sameColumns(a: ColumnLayout, b: ColumnLayout): boolean {
  return a.refs === b.refs && a.graph === b.graph && a.author === b.author && a.date === b.date && a.sha === b.sha;
}

function sameOtherWip(a: OtherWip, b: OtherWip): boolean {
  return a.path === b.path && a.name === b.name && a.headOid === b.headOid && a.unstaged === b.unstaged
    && a.staged === b.staged && a.conflicts === b.conflicts && a.files === b.files;
}

/** Sets an attribute only when its value changes (no needless DOM write in the frame). */
function setAttrIfChanged(el: Element, name: string, value: string): void {
  if (el.getAttribute(name) !== value) el.setAttribute(name, value);
}

/** A `log_page` request: what the loader asks for, or a jump to a commit by `aroundOid`. */
type PageRequest = LoadRequest | { kind: 'around'; oid: string };

/** The identifying arguments of the `log_page` call a request stands for. */
function pageArgs(repoId: number, req: PageRequest) {
  switch (req.kind) {
    case 'around':
      return { repoId, cursor: null, aroundOid: req.oid };
    case 'startRow':
      return { repoId, cursor: null, startRow: req.startRow, limit: req.limit };
    case 'cursor':
      return { repoId, cursor: req.cursor };
  }
}

export class GraphController {
  readonly #scope = captureStores();
  // "Reactive state (gabarit)
  columns = $state.raw<ColumnLayout>(columnLayout(1000, 1));
  /** repository without commit (`graph-empty-state`). */
  empty = $state(false);
  /** Unloaded visible lines + flight page (`graph-loading`). */
  missingVisible = $state(false);
  pagesLoading = $state(false);
  /** Lanes beyond 12: number of masked columns (degraded + infobulle). */
  hiddenLaneCount = $state(0);

  readonly search: SearchEngine;

  // ── DOM
  #els: ControllerEls | null = null;
  #ctx: CanvasRenderingContext2D | null = null;
  #pool: RowPool | null = null;
  #ro: ResizeObserver | null = null;
  #gen = 0;
  #mounted = false;

  // Viewport geometry.
  #w = 0;
  #h = 0;
  #dpr = 1;
  #scrollTop = 0;
  #restoreScroll = true;
  #vTop = 0;
  #scale = 1;
  #physH = -1;
  #rowsTransform = '';
  #win: RowWindow = { firstVisible: 0, lastVisible: 0, first: 0, last: 0 };
  #raf = 0;
  #rev = 0;
  #off = 0;
  #rowCount = 0;

  // Cached graph data.
  /** Cache view pages (`#pv`), and pages seen by the last frame (detects a change to be reported on the DOM). */
  #pages: readonly LogPage[] = [];
  #framePages: readonly LogPage[] | null = null;
  #view = new PageView([]);
  #reach = new Reachability();
  #palette: Palette = FALLBACK_PALETTE;
  #sel = new Set<string>();
  #stashSel: string | null = null;
  #wipSel = false;
  #matchRows: Set<number> | null = null;
  /** Past this row a truncated list of results says nothing (more may exist beyond it): `Infinity` when complete. */
  #matchUpTo = Infinity;
  /** The filter the pages in the store were asked with (a different one in the store means asking again). */
  #askedFilter: LogFilter | null = null;
  #hover: number | null = null;
  /** Reagent: `graph-empty-state` is placed under the line WIP when it appears or disappears after mounting. */
  #wip = $state(false);
  #wipCounts = { unstaged: 0, staged: 0, conflicts: 0 };
  /**
   * WIP lines of the other worktrees that have changes. They sit above this worktree's own WIP line, so `#off` counts
   * both; row −1 is this worktree's WIP when it has one, and the others' lines are the rows above it.
   */
  #others = $state.raw<readonly OtherWip[]>([]);
  #otherDraw: OtherWipDraw[] = [];
  #othersDirty = false;
  #dim = true;
  #headOid: string | null = null;
  /** HEAD as published by stores (read by `onRepo`, never in the rendering loop). */
  #headTarget: string | null = null;
  #headRow = -3;
  #headLane = 0;
  #headColor = 0;
  #upstreams = new Map<string, string>();
  #shallow = false;
  #now = Date.now();
  #firstPaint = false;
  /** Frame durations (`DRAW_SAMPLES` ring measures): `draw` + pool writing (B5). */
  #dt = new Float64Array(DRAW_SAMPLES);
  #dtCount = 0;
  #lastLanes = -1;
  /** The `total` probe failed (already reported error): it does not loop. */
  #probeFailed = false;
  #clock: ReturnType<typeof setInterval> | null = null;
  #lastEnsureKey = '';
  #activeId = '';
  /** `log_page` requests issued by the graph, by origin (test deck: "only the necessary pages", GRAPH-04). */
  readonly #requests = { cursor: 0, startRow: 0, around: 0, refresh: 0, probe: 0 };

  // Keyboard cursor and selection anchor.
  cursorRow: number | null = null;
  anchorRow: number | null = null;

  readonly #loader: PageLoader;
  readonly #probe: TotalProbe;
  readonly #refreshing: Coalescer;
  #params: DrawParams;

  constructor() {
    this.#params = initialDrawParams(this.#view, this.#sel, this.#palette);
    this.search = this.#createSearch();
    this.#loader = this.#createLoader();
    this.#probe = this.#createProbe();
    this.#refreshing = createCoalescer(() => this.#doRefresh());
  }

  #createSearch(): SearchEngine {
    return new SearchEngine({
      search: (query, limit) => {
        const repoId = this.#scope.session.repoId;
        if (repoId === null) return Promise.reject(new Error('No repository open'));
        return commands.logSearch({ repoId, query, limit });
      },
      go: (m) => void this.goToMatch(m),
      currentOid: () => this.#scope.graph.singleCommitOid,
      onError: (e) => this.#scope.reportError(e, { command: 'log_search' }),
    });
  }

  #createLoader(): PageLoader {
    return new PageLoader({
      fetch: (req) => this.#fetchPage(req),
      getPages: () => this.#scope.graph.pages,
      getTotal: () => this.#scope.graph.total,
      getView: () => this.#loaderView(),
      apply: (page, center) => this.#scope.graph.addPage(page, center),
      noteMeta: (page) => this.#scope.graph.noteMeta(page),
      onStale: () => void this.refresh(),
      onError: (e) => this.#scope.reportError(e, { command: 'log_page' }),
      isCurrent: () => this.#mounted && this.#scope.session.isCurrent(this.#gen),
      onLoading: (l) => {
        this.pagesLoading = l;
        this.#updateMissing();
      },
      isStaleCursor: (e) => isAppError(e) && e.code === 'STALE' && e.details?.what === 'cursor',
    });
  }

  /** The window the loader must guarantee, as real rows (`null` while the view is not mounted or not measured). */
  #loaderView(): { firstRow: number; lastRow: number; center: number } | null {
    if (!this.#mounted || this.#h <= 0) return null;
    return {
      firstRow: Math.max(0, this.#win.first - this.#off),
      lastRow: this.#win.last - this.#off,
      center: this.#centerRow(),
    };
  }

  #createProbe(): TotalProbe {
    return new TotalProbe(
      () => this.#probeTotal(),
      () => !this.#mounted || this.#scope.graph.total !== null || this.#probeFailed,
    );
  }

  /** One probe of `total`: a page of a single row, whose metadata tells whether the index is complete. */
  async #probeTotal(): Promise<void> {
    const repoId = this.#scope.session.repoId;
    if (repoId === null || !this.#mounted) return;
    const gen = this.#gen;
    try {
      this.#requests.probe++;
      const page = await commands.logPage({ repoId, cursor: null, startRow: 0, limit: 1 });
      if (!this.#scope.session.isCurrent(gen)) return;
      if (page.epoch > this.#scope.graph.epoch) void this.refresh();
      else this.#scope.graph.noteMeta(page);
    } catch (e) {
      // The error is reported through handleError, so it is not swallowed. A failed probe stops (one toast per turn
      // would be harassment); the next reread (new epoch) restarts it, and `End` gets `total` by `resolveTotal`.
      this.#probeFailed = true;
      this.#scope.reportError(e, { command: 'log_page' });
    }
  }

  // ── Lifecycle

  mount(els: ControllerEls): void {
    this.#els = els;
    this.#mounted = true;
    this.#restoreFromStores();
    setActive(this);
    this.#ctx = canvasContext(els.canvas);
    this.#pool = new RowPool(els.rows);
    this.refStack = els.stack ? new RefStack(els.stack) : null;
    this.#palette = readPalette();
    this.#dim = app.get('graph.dimUnreachable');
    const { repo } = this.#scope;
    this.#headTarget = repo.head?.oid ?? null;
    this.#dpr = currentDpr();
    this.#observeResize(els.viewport);
    this.#scope.graph.registerRefresher(() => this.refresh());
    this.#scope.graph.registerRevealer((oid) => this.reveal(oid));
    this.#startProbe();
    this.#clock = setInterval(() => {
      this.#now = Date.now();
      this.touch();
    }, CLOCK_TICK_MS);
    this.invalidate();
  }

  /** Picks up what the stores already know when the view mounts: saved scroll, WIP rows, search, filter. */
  #restoreFromStores(): void {
    const scope = this.#scope;
    this.#gen = scope.session.gen;
    this.#scrollTop = scope.graph.scrollTop;
    // The saved offset already includes WIP. Establish its baseline before status effects
    // run, so returning to a tab does not compensate by another row on every mount.
    this.#wip = scope.status.files.length > 0;
    this.#others = otherWips(scope.refs);
    this.#othersDirty = true;
    this.#off = this.#others.length + (this.#wip ? 1 : 0);
    this.search.query = scope.graph.searchQuery;
    if (scope.graph.searchOpen && this.search.query) this.search.restart();
    this.#askedFilter = scope.graph.filter;
  }

  #observeResize(viewport: HTMLElement): void {
    if (typeof ResizeObserver === 'undefined') return;
    this.#ro = new ResizeObserver((entries) => {
      const r = entries[entries.length - 1]?.contentRect;
      if (r) this.resize(r.width, r.height);
    });
    this.#ro.observe(viewport);
  }

  unmount(): void {
    this.#mounted = false;
    this.refStack = null;
    if (this.#raf) cancelAnimationFrame(this.#raf);
    this.#raf = 0;
    this.#ro?.disconnect();
    this.#ro = null;
    this.#probe.stop();
    if (this.#clock !== null) clearInterval(this.#clock);
    this.#clock = null;
    this.search.close();
    this.#scope.graph.registerRefresher(null);
    this.#scope.graph.registerRevealer(null);
    if (active === this) setActive(null);
    this.#els = null;
    this.#pool = null;
    this.#ctx = null;
  }

  // - - - Inputs (viewport events, reactive effects)
  /** Viewport size (CSS px). Redraws immediately: the resized canvas would otherwise be empty until the next frame. */
  resize(w: number, h: number): void {
    const els = this.#els;
    if (!els || (w === this.#w && h === this.#h)) return;
    this.#w = w;
    this.#h = h;
    this.#dpr = currentDpr();
    els.canvas.width = Math.max(1, Math.round(w * this.#dpr));
    els.canvas.height = Math.max(1, Math.round(h * this.#dpr));
    els.canvas.style.width = `${w}px`;
    els.canvas.style.height = `${h}px`;
    els.stage.style.height = `${h}px`;
    this.#pool?.grow(poolSize(h));
    this.#applyColumns();
    this.#rev++;
    // Immediate drawing (the resized canvas would stay empty for a frame) without touching the container height:
    // that would make the scroll bar appear / disappear and so change the observed width in the same ResizeObserver
    // pass ("loop completed with undelivered notifications"). The height is updated on the next frame.
    this.#drawNow(false);
    this.invalidate();
  }

  onScroll(): void {
    const els = this.#els;
    if (!els) return;
    this.refStack?.close();
    this.#scrollTop = els.viewport.scrollTop;
    this.#scope.graph.scrollTop = this.#scrollTop;
    this.invalidate();
  }

  /** Displayed data has changed (pages, status, refs, setting, selection...): redraw on the next frame. */
  invalidate(): void {
    if (this.#raf || !this.#mounted || typeof requestAnimationFrame === 'undefined') return;
    this.#raf = requestAnimationFrame(() => this.#frame());
  }

  /** The DOM rows and the Canvas are rewritten (page received, labels, WIP, HEAD...). */
  touch(): void {
    this.#rev++;
    this.invalidate();
  }

  onTheme(): void {
    this.#palette = readPalette();
    this.invalidate();
  }

  onSettings(): void {
    const dim = app.get('graph.dimUnreachable');
    if (dim !== this.#dim) {
      this.#dim = dim;
      this.touch();
    }
  }

  onSelection(): void {
    const s = this.#scope.graph.selection;
    this.#sel = s.kind === 'commits' ? new Set(s.oids) : new Set();
    this.#stashSel = s.kind === 'stash' ? s.oid : null;
    this.#wipSel = s.kind === 'wip';
    // The keyboard cursor follows a selection placed elsewhere (sidebar, search).
    if (s.kind === 'commits' && s.oids.length === 1) {
      const r = this.#pv().rowOf(s.oids[0]!);
      if (r >= 0 && this.cursorRow !== r) {
        this.cursorRow = r;
        this.anchorRow = r;
      }
    } else if (s.kind === 'none') {
      this.cursorRow = null;
      this.anchorRow = null;
    }
    this.invalidate();
  }

  onRefs(): void {
    const { refs } = this.#scope;
    const m = new Map<string, string>();
    for (const b of refs.snapshot?.local ?? []) if (b.upstream) m.set(b.name, b.upstream.ref);
    this.#upstreams = m;
    this.touch();
  }

  /** Repository and HEAD: shallow root, oid of HEAD (sampling, WIP node, accent ring). */
  onRepo(): void {
    const { repo } = this.#scope;
    this.#shallow = repo.info?.isShallow ?? false;
    this.#headTarget = repo.head?.oid ?? null;
    this.touch();
  }

  /** The status snapshot: presence and counters of the WIP row; scrolling is compensated so rows do not shift. */
  onStatus(): void {
    const { status, graph } = this.#scope;
    const files = status.snapshot?.files ?? [];
    const wip = files.length > 0;
    let unstaged = 0;
    let staged = 0;
    let conflicts = 0;
    for (const f of files) {
      if (f.unstaged !== null) unstaged++;
      if (f.staged !== null) staged++;
      if (f.conflict !== null) conflicts++;
    }
    this.#wipCounts = { unstaged, staged, conflicts };
    if (wip !== this.#wip) {
      this.#wip = wip;
      if (!wip && graph.selection.kind === 'wip') graph.clearSelection();
      this.#applyOff();
    }
    this.touch();
  }

  /**
   * The filter in the store changed: the pages loaded so far were asked without it, so they are asked again (around
   * the first visible row; the old ones stay on screen until the new ones are there). Nothing is hidden: rows that
   * do not match are dimmed.
   */
  onFilter(): void {
    const f = this.#scope.graph.filter;
    if (sameFilter(f, this.#askedFilter)) return;
    this.#askedFilter = f;
    void this.refresh();
  }

  /** The `filter` argument of a `log_page` request: the one in the store, absent when there is none. */
  #filterArg(): { filter?: LogFilter } {
    const f = this.#scope.graph.filter;
    return f ? { filter: f } : {};
  }

  /** The other worktrees' WIP rows changed (list, counters, a tab's status): rows appear or go above the commits. */
  setOthers(next: readonly OtherWip[]): void {
    const same = next.length === this.#others.length && next.every((o, i) => sameOtherWip(o, this.#others[i]!));
    if (same) return;
    this.#others = next;
    this.#othersDirty = true;
    this.#applyOff();
    this.touch();
  }

  /** Rows above the first commit: the other worktrees' WIP lines, then this worktree's. */
  #applyOff(): void {
    const off = this.#others.length + (this.#wip ? 1 : 0);
    if (off === this.#off) return;
    const delta = off - this.#off;
    this.#off = off;
    // The lines keep their place on the screen, except at the top where the WIP lines appear / disappear above HEAD.
    const els = this.#els;
    if (els && this.#scrollTop > 0) this.#setScrollTop(Math.max(0, this.#scrollTop + delta * ROW_H));
  }

  /** Where each other worktree's WIP line hangs: the lane and colour of its HEAD commit, when that is loaded. */
  #syncOtherDraw(): void {
    this.#otherDraw = this.#others.map((o) => {
      const r = o.headOid ? this.#view.rowOf(o.headOid) : -3;
      const row = r >= 0 ? this.#view.row(r) : null;
      return { lane: row?.lane ?? 0, color: row?.color ?? 0, headRow: o.headOid && r < 0 ? -2 : r };
    });
  }

  /**
   * Search results → what is in full and what fades. While there are results, every row the search did not find
   * fades like a row the filter does not match (canvas lanes and the row's text); the results keep their look, and
   * the selected one is the current result. The rows are rewritten (`touch`): their `data-filtered` follows.
   */
  onMatches(): void {
    const m = this.search.matches;
    this.#matchRows = m.length ? new Set(m.map((x) => x.row)) : null;
    this.#matchUpTo = m.length && this.search.truncated ? m.reduce((last, x) => Math.max(last, x.row), 0) : Infinity;
    this.touch();
  }

  /**
   * A loaded row the search left out. Fading rule, for the text (`data-filtered`) and the lanes alike: a row is in
   * full only if it passes the filter (when one is in force) AND, while a search has results, is one of them. A
   * truncated list of results fades nothing past its last result.
   */
  #searchFaded(row: number): boolean {
    return this.#matchRows !== null && row <= this.#matchUpTo && !this.#matchRows.has(row);
  }

  setHover(row: number | null): void {
    if (row === this.#hover) return;
    this.#hover = row;
    this.invalidate();
  }

  // - - Reading (test deck, interactions)
  get viewHeight(): number {
    return this.#h;
  }
  get viewWidth(): number {
    return this.#w;
  }
  /** This worktree has a WIP line (row −1). */
  get wipVisible(): boolean {
    return this.#wip;
  }
  /** Lines above the first commit: the other worktrees' WIP lines and this worktree's. */
  get wipRows(): number {
    return this.#others.length + (this.#wip ? 1 : 0);
  }
  get vTop(): number {
    return this.#vTop;
  }
  get poolSize(): number {
    return this.#pool?.size ?? 0;
  }
  get dpr(): number {
    return this.#dpr;
  }
  /** List of the labels of a line that do not fit (see render/ref-stack.ts). */
  refStack: RefStack | null = null;

  /** Labels of the commit at content index `index`, and the colour of its lane, for the list over the row. */
  labelsFor(index: number): { layout: LabelLayout; color: number } | null {
    const r = this.#view.row(index);
    const layout = r ? this.#layoutOf(r) : null;
    return r && layout ? { layout, color: r.color & 7 } : null;
  }

  /** The labels of a row laid out for display (`null` when it has none). */
  #layoutOf(r: GraphRow): LabelLayout | null {
    return r.refs.length ? layoutLabels(r.refs, (n) => this.#upstreams.get(n) ?? null) : null;
  }

  get els(): ControllerEls | null {
    return this.#els;
  }
  get headRow(): number {
    return this.#headRow;
  }
  get palette(): Palette {
    return this.#palette;
  }
  get requests(): { cursor: number; startRow: number; around: number; refresh: number; probe: number; total: number } {
    const r = this.#requests;
    return { ...r, total: r.cursor + r.startRow + r.around + r.refresh + r.probe };
  }
  /** Last frame durations (ms), from the oldest to the most recent. */
  drawTimes(): number[] {
    const n = Math.min(this.#dtCount, DRAW_SAMPLES);
    const out: number[] = [];
    for (let i = this.#dtCount - n; i < this.#dtCount; i++) out.push(this.#dt[i % DRAW_SAMPLES]!);
    return out;
  }
  resetDrawTimes(): void {
    this.#dtCount = 0;
  }

  /** Number of log lines used for scrolling (known or estimated: known lines + 10%). */
  get rowCount(): number {
    const pages = this.#scope.graph.pages;
    return estimateRowCount(loadedEnd(pages), this.#scope.graph.total, historyEnd(pages) !== Number.POSITIVE_INFINITY);
  }

  #pv(): PageView {
    if (this.#pages !== this.#scope.graph.pages) {
      this.#pages = this.#scope.graph.pages;
      this.#view = new PageView(this.#pages);
    }
    return this.#view;
  }

  /** What the WIP block holds at the negative real row `index`: this worktree's line (−1), or another worktree's. */
  #wipAt(index: number): { own: true } | { own: false; other: OtherWip } | null {
    if (index >= 0) return null;
    const j = index + this.#off;
    if (j < 0) return null;
    const other = this.#others[j];
    if (other) return { own: false, other };
    return this.#wip && index === -1 ? { own: true } : null;
  }

  /** Row at the real index `index` (−1 = WIP; above it, the other worktrees' WIP rows), or `null` if absent. */
  rowInfo(index: number): RowInfo | null {
    if (index < 0) {
      const w = this.#wipAt(index);
      if (!w) return null;
      return w.own
        ? { index: -1, kind: 'wip', oid: '', stashIndex: null }
        : { index, kind: 'worktree-wip', oid: '', stashIndex: null, path: w.other.path };
    }
    const r = this.#pv().row(index);
    return r ? { index, kind: r.kind, oid: r.oid, stashIndex: r.stashIndex } : null;
  }

  rowData(index: number): GraphRow | null {
    return this.#pv().row(index);
  }

  rowOf(oid: string): number {
    return this.#pv().rowOf(oid);
  }

  /** Visible real rangs (without rendering margin): `first` can be −1 (line WIP). */
  visibleRange(): { first: number; last: number } {
    const w = this.#win;
    const lastVisible = Math.min(w.lastVisible, this.#rowCount + this.#off - 1);
    return { first: w.firstVisible - this.#off, last: lastVisible - this.#off };
  }

  /** Real row under the ordinate `y` (px from the top of the viewport): a pure hit test, no layout reading. */
  rowAtY(y: number): number {
    return vrowAtY(y, this.#vTop) - this.#off;
  }

  /** Top (px, in the viewport) of the real row line `row`. */
  rowTop(row: number): number {
    return (row + this.#off) * ROW_H - this.#vTop;
  }

  pageStep(): number {
    return pageStep(this.#h);
  }

  // - - - Scrolling
  /** Sets `scrollTop` (the container height is first updated: otherwise the browser limits the value). */
  #setScrollTop(top: number): void {
    const els = this.#els;
    if (!els) return;
    this.#applySizer();
    els.viewport.scrollTop = Math.max(0, top);
    this.#scrollTop = els.viewport.scrollTop;
    this.#scope.graph.scrollTop = this.#scrollTop;
    this.invalidate();
  }

  #applySizer(write = true): void {
    const els = this.#els;
    if (!els) return;
    this.#rowCount = this.rowCount;
    const map = scrollMapping(this.#rowCount + this.#off);
    this.#scale = map.scale;
    const h = Math.max(map.height, this.#h);
    if (write && h !== this.#physH) {
      this.#physH = h;
      els.sizer.style.height = `${h}px`;
    }
  }

  /** Scrolls to the real row line `row` (loaded). `nearest`: minimum (keyboard); `center`: search, sidebar. */
  scrollToRow(row: number, align: 'nearest' | 'center'): void {
    this.#applySizer();
    const vrows = this.#rowCount + this.#off;
    const target = scrollToVrow(row + this.#off, { vTop: this.#vTop, viewH: this.#h, vrowCount: vrows }, align);
    if (target !== this.#vTop) this.#setScrollTop(target / this.#scale);
  }

  /** Scroll the viewport of `rows` lines (PageUp / PageDown: a page), bounded to content. */
  scrollByRows(rows: number): void {
    this.#applySizer();
    const maxTop = Math.max(0, (this.#rowCount + this.#off) * ROW_H - this.#h);
    const target = Math.min(maxTop, Math.max(0, this.#vTop + rows * ROW_H));
    if (target !== this.#vTop) this.#setScrollTop(target / this.#scale);
  }

  /** Makes the `row` row visible: load its page by `startRow` if it is not, then scroll. */
  async jumpToRow(row: number, align: 'nearest' | 'center' = 'center'): Promise<boolean> {
    if (row >= 0 && !findPage(this.#scope.graph.pages, row)) {
      const startRow = Math.floor(row / PAGE_LIMIT) * PAGE_LIMIT;
      const ok = await this.#loadAt({ kind: 'startRow', startRow, limit: PAGE_LIMIT }, row);
      if (!ok) return false;
    }
    this.scrollToRow(row, align);
    return true;
  }

  /** Loads a page on request (jump) and publishes it; `center`: row to keep in memory during eviction. */
  async #loadAt(req: PageRequest, center: number): Promise<boolean> {
    const repoId = this.#scope.session.repoId;
    if (repoId === null) return false;
    const gen = this.#scope.session.gen;
    this.pagesLoading = true;
    const end = beginActivity('graph:jump');
    this.#requests[req.kind]++;
    try {
      const args = { ...pageArgs(repoId, req), maxVisibleLane: MAX_LANE_COLS, ...this.#filterArg() };
      const page = await commands.logPage(args);
      if (!this.#scope.session.isCurrent(gen) || !this.#mounted) return false;
      return await this.#publishJumped(page, req, center);
    } catch (e) {
      if (isAppError(e) && e.code === 'STALE') {
        await this.refresh();
        return false;
      }
      this.#scope.reportError(e, { command: 'log_page' });
      return false;
    } finally {
      this.pagesLoading = false;
      end();
      this.#updateMissing();
    }
  }

  /** Publishes the page a jump asked for; `false` when it brought nothing usable (empty, stale, a newer epoch). */
  async #publishJumped(page: LogPage, req: PageRequest, center: number): Promise<boolean> {
    const graph = this.#scope.graph;
    if (page.rows.length === 0) {
      graph.noteMeta(page);
      return false;
    }
    let at = center;
    if (req.kind === 'around') at = page.start + Math.max(0, page.rows.findIndex((r) => r.oid === req.oid));
    const res = graph.addPage(page, at);
    if (res === 'newer') {
      await this.refresh();
      return false;
    }
    return res !== 'stale';
  }

  /** Selects `oid` and makes it visible, loading its page (`aroundOid`) if needed. Sidebar: click on a branch. */
  async reveal(oid: string): Promise<void> {
    this.#scope.graph.selectCommit(oid);
    let row = this.#pv().rowOf(oid);
    if (row < 0) {
      const ok = await this.#loadAt({ kind: 'around', oid }, 0);
      if (!ok) {
        // Epoch more recent: the reloaded page may contain the oid.
        row = this.#pv().rowOf(oid);
        if (row < 0) return;
      }
      row = this.#pv().rowOf(oid);
    }
    if (row >= 0) {
      this.#scope.graph.noteRow(oid, row);
      this.cursorRow = row;
      this.anchorRow = row;
      this.scrollToRow(row, 'center');
    }
  }

  /** Makes a commit visible (page loaded by `aroundOid` if needed, centered scroll) without changing the selection. */
  async scrollToOid(oid: string): Promise<void> {
    let row = this.#pv().rowOf(oid);
    if (row < 0) {
      await this.#loadAt({ kind: 'around', oid }, 0);
      row = this.#pv().rowOf(oid);
    }
    if (row >= 0) this.scrollToRow(row, 'center');
  }

  /** Search result: selection + page loaded by `startRow` + centered scrolling. */
  async goToMatch(m: LogMatch): Promise<void> {
    this.#scope.graph.selectCommit(m.oid);
    this.#scope.graph.noteRow(m.oid, m.row);
    this.cursorRow = m.row;
    this.anchorRow = m.row;
    await this.jumpToRow(m.row, 'center');
  }

  /** `End` while `total` is unknown: a very large `startRow` waits for the end of the index and returns the total. */
  async resolveTotal(): Promise<number | null> {
    if (this.#scope.graph.total !== null) return this.#scope.graph.total;
    const repoId = this.#scope.session.repoId;
    if (repoId === null) return null;
    this.pagesLoading = true;
    this.#requests.probe++;
    try {
      const page = await commands.logPage({ repoId, cursor: null, startRow: BEYOND_THE_END_ROW, limit: 1 });
      this.#scope.graph.noteMeta(page);
    } catch (e) {
      this.#scope.reportError(e, { command: 'log_page' });
    } finally {
      this.pagesLoading = false;
    }
    return this.#scope.graph.total;
  }

  #startProbe(): void {
    this.#probeFailed = false;
    this.#probe.start();
  }

  // ── Refresh by oid (new epoch)

  /**
   * `repo:changed { refs | head | stash }`: rereads the visible page (`aroundOid` = first visible row); the old one
   * stays displayed.
   */
  refresh(): Promise<void> {
    return this.#refreshing.trigger();
  }

  #captureAnchor(): Anchor {
    const pv = this.#pv();
    return captureAnchor(this.#vTop, this.#off, (row) => {
      for (let r = row; r < row + ANCHOR_SCAN_ROWS; r++) {
        const x = pv.row(r);
        if (!x) return null;
        if (x.kind === 'commit') return { oid: x.oid, row: r };
      }
      return null;
    });
  }

  async #doRefresh(): Promise<void> {
    const repoId = this.#scope.session.repoId;
    if (repoId === null || !this.#mounted) return;
    const gen = this.#scope.session.gen;
    const wanted = this.#captureAnchor();
    this.#requests.refresh++;
    let fetched: { page: LogPage; anchor: Anchor };
    try {
      fetched = await this.#fetchRefreshPage(repoId, wanted);
    } catch (e) {
      // A failed reread keeps the old page displayed; the error is reported (NOT_FOUND workdir → dedicated screen,
      // without a toast).
      this.#scope.reportError(e, { command: 'log_page' });
      return;
    }
    if (!this.#scope.session.isCurrent(gen) || !this.#mounted) return;
    const { page, anchor } = fetched;
    this.#scope.graph.setPages([page]); // replaces at once: the old page stayed displayed so far (no empty flash)
    this.#loader.reset();
    this.#rev++;
    const v = restoreAnchor(anchor, this.#off, (oid) => this.#pv().rowOf(oid));
    this.#applySizer();
    this.#setScrollTop(v === null ? 0 : v / this.#scale);
    this.#restoreCursorRows();
    if (this.#scope.graph.total === null) this.#startProbe();
    if (this.#scope.graph.searchOpen && this.search.query.trim() !== '') this.search.restart();
    this.invalidate();
  }

  /** The page to show after a refresh, around the anchor commit; an unreachable commit falls back on the top. */
  async #fetchRefreshPage(repoId: number, anchor: Anchor): Promise<{ page: LogPage; anchor: Anchor }> {
    const base = () => ({ repoId, cursor: null, maxVisibleLane: MAX_LANE_COLS, ...this.#filterArg() });
    try {
      const around = anchor.oid && !anchor.top ? { aroundOid: anchor.oid } : {};
      return { page: await commands.logPage({ ...base(), ...around }), anchor };
    } catch (e) {
      if (!(isAppError(e) && e.code === 'NOT_FOUND' && anchor.oid)) throw e;
      // The commit can no longer be reached: first page, empty selection (04 "In error cases").
      this.#scope.graph.clearSelection();
      return { page: await commands.logPage(base()), anchor: { oid: null, offset: 0, top: true } };
    }
  }

  /** After a reload the keyboard cursor and the range anchor get their row back by oid. */
  #restoreCursorRows(): void {
    const graph = this.#scope.graph;
    const s = graph.selection;
    if (s.kind !== 'commits') return;
    const pv = this.#pv();
    const anchor = pv.rowOf(s.anchor);
    this.anchorRow = anchor >= 0 ? anchor : null;
    const last = pv.rowOf(s.oids[s.oids.length - 1]!);
    this.cursorRow = last >= 0 ? last : null;
    for (const oid of s.oids) {
      const r = pv.rowOf(oid);
      if (r >= 0) graph.noteRow(oid, r);
    }
  }

  // ── Loading

  async #fetchPage(req: LoadRequest): Promise<LogPage> {
    const repoId = this.#scope.session.repoId;
    if (repoId === null) throw new Error('No repository open');
    this.#requests[req.kind]++;
    return commands.logPage({ ...pageArgs(repoId, req), maxVisibleLane: MAX_LANE_COLS, ...this.#filterArg() });
  }

  #centerRow(): number {
    return Math.max(0, Math.round((this.#win.firstVisible + this.#win.lastVisible) / 2) - this.#off);
  }

  #updateMissing(): void {
    const w = this.#win;
    const pv = this.#pv();
    let missing = false;
    const first = Math.max(0, w.firstVisible - this.#off);
    const last = Math.min(w.lastVisible - this.#off, this.#rowCount - 1);
    for (let r = first; r <= last; r++) {
      if (!pv.page(r)) {
        missing = true;
        break;
      }
    }
    const v = missing && (this.pagesLoading || this.#scope.graph.loading);
    if (v !== this.missingVisible) this.missingVisible = v;
  }

  // ── Rendu

  #applyColumns(): void {
    const els = this.#els;
    if (!els) return;
    const maxLanes = this.#scope.graph.maxLanes;
    const cols = columnLayout(this.#w, maxLanes);
    this.#params.graphX = cols.graphX;
    this.#params.graphW = cols.graph;
    if (!sameColumns(this.columns, cols)) {
      this.columns = cols;
      const st = els.root.style;
      st.setProperty('--c-refs', `${cols.refs}px`);
      st.setProperty('--c-graph', `${cols.graph}px`);
      st.setProperty('--c-author', `${cols.author}px`);
      st.setProperty('--c-date', `${cols.date}px`);
      st.setProperty('--c-sha', `${cols.sha}px`);
      // Masked column (narrow area): its cell stays in the grid (width 0, no margin) so as not to shift the following.
      els.root.toggleAttribute('data-no-author', cols.author === 0);
      els.root.toggleAttribute('data-no-date', cols.date === 0);
      els.root.toggleAttribute('data-no-sha', cols.sha === 0);
    }
    const hidden = hiddenLanes(maxLanes);
    if (hidden !== this.hiddenLaneCount) this.hiddenLaneCount = hidden;
  }

  #drawNow(writeSizer = true): void {
    if (this.#raf) {
      cancelAnimationFrame(this.#raf);
      this.#raf = 0;
    }
    this.#frame(writeSizer);
  }

  #describe(real: number): RowDesc | null {
    if (real < 0) return this.#describeWip(real);
    const r = this.#view.row(real);
    return r ? this.#describeCommit(real, r) : blankRow('skeleton', real);
  }

  /** The WIP rows above the commits: this worktree's (−1) or another worktree's. */
  #describeWip(real: number): RowDesc | null {
    const w = this.#wipAt(real);
    if (!w) return null;
    if (w.own) {
      const title = t('graph.wip.title');
      return { ...blankRow('wip', -1), summary: title, wip: this.#wipCounts, label: title };
    }
    const o = w.other;
    return {
      ...blankRow('worktree-wip', real),
      summary: t('graph.worktreeWip.title', { name: o.name }),
      wip: { unstaged: o.unstaged, staged: o.staged, conflicts: o.conflicts },
      label: tp('graph.worktreeWip.label', o.files, { name: o.name }),
      worktree: o.path,
    };
  }

  #describeCommit(real: number, r: GraphRow): RowDesc {
    const view = this.#view;
    const author = view.authorName(real);
    const email = view.authorEmail(real);
    const stash = r.kind === 'stash';
    const summary = stash ? `stash@{${r.stashIndex ?? 0}}: ${r.summary}` : r.summary;
    const sha = r.oid.slice(0, 7);
    return {
      kind: stash ? 'stash' : 'commit', index: real, oid: r.oid, stashIndex: r.stashIndex, summary, author,
      avatar: avatarColor(email || author), initials: initials(author), date: formatGraphDate(r.time, this.#now), sha,
      color: r.color, labels: this.#layoutOf(r), wip: null,
      dim: this.#dim && !this.#reach.isReachable(r),
      filtered: view.isUnmatched(real) || this.#searchFaded(real),
      label: `${summary} — ${author} — ${sha}`,
      shallow: this.#shallow && r.parents.length === 0 && !stash, lane: r.lane,
    };
  }

  /**
   * One frame: syncs the data, positions the window, rewrites the DOM rows that entered it, draws the canvas, and
   * asks for the pages that are missing. Only cached values are read (no layout read).
   */
  #frame = (writeSizer = true): void => {
    this.#raf = 0;
    const els = this.#els;
    const pool = this.#pool;
    if (!els || !pool || this.#h <= 0 || pool.size === 0) return;
    const t0 = performance.now();
    this.#syncDensity(els);
    const pages = this.#scope.graph.pages;
    this.#syncData(pages);
    this.#syncLayout();
    this.#applySizer(writeSizer);
    if (writeSizer && this.#restoreScroll) {
      els.viewport.scrollTop = this.#scrollTop;
      this.#restoreScroll = false;
    }
    const vrows = this.#rowCount + this.#off;
    const win = this.#locateWindow(pool.size, vrows);
    this.#writePool(els, pool, win, vrows);
    this.#syncActiveDescendant(els, pool);
    const drawn = this.#paintCanvas(win);
    this.#dt[this.#dtCount++ % DRAW_SAMPLES] = performance.now() - t0;
    this.#markWindow(els, win, vrows, drawn);
    this.#requestMissing(win, pages);
  };

  /** Window moved to a screen of another density: the canvas resolution follows (reads `devicePixelRatio` only). */
  #syncDensity(els: ControllerEls): void {
    const ratio = currentDpr();
    if (ratio === this.#dpr) return;
    this.#dpr = ratio;
    els.canvas.width = Math.max(1, Math.round(this.#w * ratio));
    els.canvas.height = Math.max(1, Math.round(this.#h * ratio));
  }

  /** Data: new page list or HEAD → view, HEAD row, reachability; then where the other worktrees' WIP rows hang. */
  #syncData(pages: readonly LogPage[]): void {
    const head = this.#headTarget;
    if (pages !== this.#framePages || head !== this.#headOid) {
      this.#pv();
      this.#framePages = pages;
      this.#headOid = head;
      this.#now = Date.now();
      this.#reach.feed(pages, head, this.#scope.graph.epoch);
      // -3: no HEAD (empty repository: the WIP node is not connected to anything); -2: HEAD outside the loaded pages.
      const hr = head ? this.#view.rowOf(head) : -3;
      const hrow = hr >= 0 ? this.#view.row(hr) : null;
      this.#headRow = head && hr < 0 ? -2 : hr;
      this.#headLane = hrow?.lane ?? 0;
      this.#headColor = hrow?.color ?? 0;
      this.#othersDirty = true;
      this.#rev++;
    }
    if (this.#othersDirty) {
      this.#othersDirty = false;
      this.#syncOtherDraw();
    }
  }

  /** Width of the graph column follows `maxLanes` (which grows with the index, even through a probe of `total`). */
  #syncLayout(): void {
    const graph = this.#scope.graph;
    if (graph.maxLanes !== this.#lastLanes) {
      this.#lastLanes = graph.maxLanes;
      this.#applyColumns();
    }
    const empty = graph.pages.length > 0 && graph.total === 0;
    if (empty !== this.empty) this.empty = empty;
  }

  /** Computes the virtual scroll position and the window of rows to render, and records both. */
  #locateWindow(poolSize: number, vrows: number): RowWindow {
    const maxTop = Math.max(0, vrows * ROW_H - this.#h);
    const dpr = this.#dpr;
    const vTop = Math.min(maxTop, Math.round(this.#scrollTop * this.#scale * dpr) / dpr);
    this.#vTop = vTop;
    this.#win = rowWindow(vTop, this.#h, poolSize, vrows);
    return this.#win;
  }

  /** DOM pool: row `r` occupies slot `r mod size`; only the rows that entered the window are rewritten. */
  #writePool(els: ControllerEls, pool: RowPool, win: RowWindow, vrows: number): void {
    const tr = `translateY(${-this.#vTop}px)`;
    if (tr !== this.#rowsTransform) {
      this.#rowsTransform = tr;
      els.rows.style.transform = tr;
    }
    const rev = this.#rev;
    for (let v = win.first; v <= win.last; v++) {
      const slot = pool.slotFor(v);
      if (slot.vrow !== v || slot.rev !== rev) this.#rewriteSlot(slot, v, vrows);
      if (v >= vrows) continue;
      const sel = this.#slotSelected(slot);
      if (sel !== slot.selected) setSelected(slot, sel);
    }
  }

  /** Rewrites the slot of virtual row `v` (cleared past the last row). */
  #rewriteSlot(slot: Slot, v: number, vrows: number): void {
    if (slot.vrow !== v) place(slot, v);
    slot.rev = this.#rev;
    const d = v < vrows ? this.#describe(v - this.#off) : null;
    if (d) bindRow(slot, d);
    else clearRow(slot);
    setSelected(slot, false);
  }

  #slotSelected(slot: Slot): boolean {
    switch (slot.kind) {
      case 'wip':
        return this.#wipSel;
      case 'stash':
        return slot.oid === this.#stashSel;
      case 'commit':
        return this.#sel.has(slot.oid);
      default:
        return false;
    }
  }

  /** Accessibility: focus stays on the viewport, the keyboard cursor row is announced by aria-activedescendant. */
  #syncActiveDescendant(els: ControllerEls, pool: RowPool): void {
    let active = '';
    if (this.cursorRow !== null) {
      const vrow = this.cursorRow + this.#off;
      const slot = pool.slotFor(vrow);
      if (slot.vrow === vrow && slot.kind !== '') active = slot.el.id;
    }
    if (active === this.#activeId) return;
    this.#activeId = active;
    if (active) els.viewport.setAttribute('aria-activedescendant', active);
    else els.viewport.removeAttribute('aria-activedescendant');
  }

  /** Canvas: fills the shared parameters and draws; returns the number of rows with data in the visible area. */
  #paintCanvas(win: RowWindow): number {
    const ctx = this.#ctx;
    if (!ctx || typeof Path2D === 'undefined') return 0;
    const p = this.#params;
    p.w = this.#w;
    p.h = this.#h;
    p.dpr = this.#dpr;
    p.vTop = this.#vTop;
    p.first = win.first;
    p.last = win.last;
    p.wip = this.#wip;
    p.others = this.#otherDraw;
    p.maxLanes = this.#scope.graph.maxLanes;
    p.rows = this.#view;
    p.rowCount = this.#rowCount;
    p.selected = this.#sel;
    p.stashSelected = this.#stashSel;
    p.wipSelected = this.#wipSel;
    p.hoverRow = this.#hover;
    p.matchRows = this.#matchRows;
    p.matchUpTo = this.#matchUpTo;
    p.filterActive = this.#scope.graph.filter !== null;
    p.headOid = this.#headOid;
    p.wipLane = this.#headLane;
    p.wipColor = this.#headColor;
    p.headRow = this.#headRow;
    p.palette = this.#palette;
    return draw(ctx, p, () => new Path2D()).rows;
  }

  /** Rendered window (tests) and first display mark (B2). */
  #markWindow(els: ControllerEls, win: RowWindow, vrows: number, drawn: number): void {
    const off = this.#off;
    setAttrIfChanged(els.canvas, 'data-row-start', String(win.first - off));
    setAttrIfChanged(els.canvas, 'data-row-end', String(Math.min(win.last, vrows - 1) - off));
    // B2: "First 60 rows drawn", or every visible row when the viewport shows fewer (or the log is shorter).
    const firstPaintRows = Math.min(FIRST_PAINT_ROWS, Math.ceil(this.#h / ROW_H), Math.max(1, this.#rowCount + off));
    if (!this.#firstPaint && drawn >= firstPaintRows) {
      this.#firstPaint = true;
      perfMark('gitmini:graph-first-paint');
    }
  }

  /** Loading: the visible pages, then the preloaded ones (a single request in flight, replanned at each turn). */
  #requestMissing(win: RowWindow, pages: readonly LogPage[]): void {
    const key = `${win.first}:${win.last}:${pages.length}:${this.#scope.graph.total}`;
    if (key === this.#lastEnsureKey) return;
    this.#lastEnsureKey = key;
    this.#updateMissing();
    this.#loader.ensure();
  }
}
