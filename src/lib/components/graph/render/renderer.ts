// Canvas 2D rendering of the graph: lanes, nodes, edges, selection and hover bands, search results.
// `draw` is PURE with respect to the DOM: it reads no layout (everything comes from `DrawParams`) and receives a 2D
// context, which lets it be tested on a simulated context.
//
// `Path2D` cache: the geometry of the lanes and nodes is built once per "chunk" of 32 rows of a page, so a frame only
// positions the context (`setTransform`) and draws the cached paths: one `stroke` per colour and per visible chunk
// (8 colours at most, 3 or 4 chunks on screen) and one `fill` per colour for the nodes. Colours are applied only when
// painting: a change of theme or of `devicePixelRatio` therefore invalidates nothing (the geometry is in CSS pixels,
// the pixel ratio is in the transform). A chunk is rebuilt when its page is replaced (new `LogPage` object) or when
// HEAD changes (accent ring).
import type { GraphRow, LogPage } from '$lib/ipc/types';
import { MAX_LANE_COLS, ROW_H, laneX } from '../model/geometry';
import { pageEnd, type PageView } from '../model/pages';
import type { Palette } from './palette';

const EDGE_WIDTH = 2;
/** Rows per cached chunk of paths. */
export const CHUNK_ROWS = 32;
const HALF = ROW_H / 2;
const TAU = Math.PI * 2;
/** Dash pattern of the dotted edges and nodes (WIP lines, stash edges). */
const DASH_PATTERN = [3, 3];
const NO_DASH: number[] = [];
const COLOR_COUNT = 8;
/** Width (px) of the gradient that fades the lanes out at the right edge of the graph column. */
const FADE_W = 24;

/** The WIP line of another worktree: a dotted node in the lane of its HEAD commit, joined to it by a dotted edge. */
export interface OtherWipDraw {
  lane: number;
  color: number;
  /** Real row of its HEAD commit (−2 = not loaded, −3 = none). */
  headRow: number;
}

export interface DrawParams {
  /** Size CSS of the canvas and pixels ratio of the screen. */
  w: number;
  h: number;
  dpr: number;
  /** Virtual scrolling position (px) rounded to the physical pixel. */
  vTop: number;
  /** Virtual rows to draw (both ends included). The WIP rows come first: the other worktrees', then this one. */
  first: number;
  last: number;
  wip: boolean;
  /** WIP lines of the other worktrees, from the top: virtual rows `0..others.length-1`. */
  others: readonly OtherWipDraw[];
  graphX: number;
  graphW: number;
  maxLanes: number;
  rows: PageView;
  /** Number of lines of log (known or estimated): Beyond, nothing is drawn. */
  rowCount: number;
  /** Oids of selected commits, oid of selected stash, line WIP selected. */
  selected: ReadonlySet<string>;
  stashSelected: string | null;
  wipSelected: boolean;
  /** Real-life-range over (−1 = WIP), `null` off the list. */
  hoverRow: number | null;
  /** Rows a search found (`null`: none): the other loaded rows fade, like those a filter rejects. */
  matchRows: ReadonlySet<number> | null;
  /** Last row the results speak for: a truncated list says nothing past its last result (`Infinity` when complete). */
  matchUpTo: number;
  /** A filter is in force: the rows its pages report as not matching fade (lanes and nodes; not the text). */
  filterActive: boolean;
  headOid: string | null;
  /** WIP node (present if `wip`): lane and colour of the HEAD row, and its real row (−2 = not loaded, −3 = no HEAD). */
  wipLane: number;
  wipColor: number;
  headRow: number;
  palette: Palette;
}

export interface DrawStats {
  /** Lines with data in the visible area (measurement of "first image": first 60 lines drawn). */
  rows: number;
}

/** Manufacture of `Path2D` (injectable: jsdom does not have one). */
export type PathFactory = () => Path2D;

type PerColor = (Path2D | null)[];

interface Chunk {
  /** HEAD at the time of construction: the accent ring depends on it. */
  headOid: string | null;
  solid: PerColor;
  dashed: PerColor;
  nodes: PerColor;
  rings: PerColor;
  headRing: Path2D | null;
  squares: Path2D | null;
}

let cache = new WeakMap<LogPage, Map<number, Chunk>>();
/** Number of chunks built since the last `resetRenderCache` (tests: "a chunk is only built once"). */
export const renderCacheStats = { builds: 0 };

/** Empty the path cache (tests; useless to change theme or dpr, see header). */
export function resetRenderCache(): void {
  cache = new WeakMap();
  renderCacheStats.builds = 0;
}

const newPerColor = (): PerColor => new Array<Path2D | null>(COLOR_COUNT).fill(null);

function pathOf(arr: PerColor, c: number, mk: PathFactory): Path2D {
  return (arr[c] ??= mk());
}

/** An edge segment between two points of a chunk (CSS px). */
interface Segment {
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

/** Edge segment over half a row: straight within a lane, cubic Bezier curve between two lanes. */
function segment(p: Path2D, s: Segment): void {
  p.moveTo(s.x1, s.y1);
  if (s.x1 === s.x2) p.lineTo(s.x2, s.y2);
  else {
    const dy = (s.y2 - s.y1) / 2;
    p.bezierCurveTo(s.x1, s.y1 + dy, s.x2, s.y2 - dy, s.x2, s.y2);
  }
}

/** The edges of one row (`[from lane, to lane, colour, flags]` quadruplets) into the chunk's solid / dashed paths. */
function addEdges(ch: Chunk, e: readonly number[], y: number, mk: PathFactory): void {
  const cy = y + HALF;
  for (let j = 0; j + 3 < e.length; j += 4) {
    // Keep crossings into the visible graph and the clipped boundary lane.
    // Fully hidden lanes need no native Path2D geometry (hundreds in wide repos).
    if (e[j]! > MAX_LANE_COLS && e[j + 1]! > MAX_LANE_COLS) continue;
    const flags = e[j + 3]!;
    const bottom = (flags & 1) !== 0;
    const path = pathOf((flags & 2) !== 0 ? ch.dashed : ch.solid, e[j + 2]! & 7, mk);
    segment(path, { x1: laneX(e[j]!), y1: bottom ? cy : y, x2: laneX(e[j + 1]!), y2: bottom ? y + ROW_H : cy });
  }
}

/** The node of the row `r`, whose top is at `y`: stash square, HEAD ring, merge ring or plain dot. */
function addNode(ch: Chunk, r: GraphRow, y: number, mk: PathFactory): void {
  const x = laneX(r.lane);
  const cy = y + HALF;
  const c = r.color & 7;
  if (r.kind === 'stash') {
    (ch.squares ??= mk()).rect(x - 4, cy - 4, 8, 8);
  } else if (ch.headOid !== null && r.oid === ch.headOid) {
    (ch.headRing ??= mk()).moveTo(x + 5, cy);
    ch.headRing.arc(x, cy, 5, 0, TAU);
    const np = pathOf(ch.nodes, c, mk);
    np.moveTo(x + 3, cy);
    np.arc(x, cy, 3, 0, TAU);
  } else if (r.parents.length >= 2) {
    // Merge commit: 8 px circle, 2 px edge, `--bg` inside.
    const rp = pathOf(ch.rings, c, mk);
    rp.moveTo(x + 3, cy);
    rp.arc(x, cy, 3, 0, TAU);
  } else {
    const np = pathOf(ch.nodes, c, mk);
    np.moveTo(x + 4, cy);
    np.arc(x, cy, 4, 0, TAU);
  }
}

function buildChunk(page: LogPage, k: number, headOid: string | null, mk: PathFactory): Chunk {
  renderCacheStats.builds++;
  const ch: Chunk = {
    headOid, solid: newPerColor(), dashed: newPerColor(), nodes: newPerColor(), rings: newPerColor(),
    headRing: null, squares: null,
  };
  const from = k * CHUNK_ROWS;
  const to = Math.min(page.rows.length, from + CHUNK_ROWS);
  for (let i = from; i < to; i++) {
    const r: GraphRow = page.rows[i]!;
    const y = (i - from) * ROW_H;
    addEdges(ch, r.edges, y, mk);
    if (r.lane <= MAX_LANE_COLS) addNode(ch, r, y, mk);
  }
  return ch;
}

function chunkFor(page: LogPage, k: number, headOid: string | null, mk: PathFactory): Chunk {
  let byIndex = cache.get(page);
  if (!byIndex) cache.set(page, (byIndex = new Map()));
  let ch = byIndex.get(k);
  if (!ch || ch.headOid !== headOid) byIndex.set(k, (ch = buildChunk(page, k, headOid, mk)));
  return ch;
}

/** Strokes the paths of each colour; with `dashed`, sets the dash pattern before the first stroke, resets it after. */
function strokePaths(ctx: CanvasRenderingContext2D, paths: PerColor, lanes: readonly string[], dashed: boolean): void {
  let dashOn = false;
  for (let c = 0; c < COLOR_COUNT; c++) {
    const path = paths[c];
    if (!path) continue;
    if (dashed && !dashOn) {
      ctx.setLineDash(DASH_PATTERN);
      dashOn = true;
    }
    ctx.strokeStyle = lanes[c]!;
    ctx.stroke(path);
  }
  if (dashOn) ctx.setLineDash(NO_DASH);
}

function paintChunk(ctx: CanvasRenderingContext2D, ch: Chunk, p: DrawParams, y0: number): void {
  const { palette } = p;
  ctx.setTransform(p.dpr, 0, 0, p.dpr, p.graphX * p.dpr, y0 * p.dpr);
  strokePaths(ctx, ch.solid, palette.lanes, false);
  strokePaths(ctx, ch.dashed, palette.lanes, true);
  for (let c = 0; c < COLOR_COUNT; c++) {
    const ring = ch.rings[c];
    if (ring) {
      ctx.fillStyle = palette.bg;
      ctx.fill(ring);
      ctx.strokeStyle = palette.lanes[c]!;
      ctx.stroke(ring);
    }
    const node = ch.nodes[c];
    if (node) {
      ctx.fillStyle = palette.lanes[c]!;
      ctx.fill(node);
    }
  }
  if (ch.headRing) {
    ctx.strokeStyle = palette.accent;
    ctx.stroke(ch.headRing);
  }
  if (ch.squares) {
    ctx.fillStyle = palette.fgMuted;
    ctx.fill(ch.squares);
  }
}

/** How much of the lanes and knots of a row the filter erases. */
const FILTER_FADE = 0.7;

/** What the drawing steps of one frame share. `off` is the number of WIP rows above the first commit. */
interface Frame {
  ctx: CanvasRenderingContext2D;
  p: DrawParams;
  mk: PathFactory;
  off: number;
}

/** Cached chunks of lanes and nodes, translated to the rows they stand for. */
function drawChunks(f: Frame): void {
  const { ctx, p, mk, off } = f;
  const lastRow = Math.min(p.last - off, p.rowCount - 1);
  for (let r = Math.max(0, p.first - off); r <= lastRow; ) {
    const page = p.rows.page(r);
    if (!page) {
      r++;
      continue;
    }
    const k = Math.floor((r - page.start) / CHUNK_ROWS);
    const row0 = page.start + k * CHUNK_ROWS;
    const end = Math.min(pageEnd(page), row0 + CHUNK_ROWS);
    const y0 = (row0 + off) * ROW_H - p.vTop;
    if (y0 + (end - row0) * ROW_H >= 0 && y0 <= p.h) paintChunk(ctx, chunkFor(page, k, p.headOid, mk), p, y0);
    r = end;
  }
}

/**
 * A WIP line: dotted node in the lane of the commit it hangs from, connected to it by a dotted edge (dynamic: never
 * cached). `vrow` is its virtual row; `line.headRow` is the real row of the commit (−3 = none, −2 = not loaded).
 */
function drawWipLine(f: Frame, vrow: number, line: OtherWipDraw): void {
  const { ctx, p, mk, off } = f;
  const { h, dpr, vTop, graphX, palette } = p;
  const y = vrow * ROW_H - vTop;
  if (y + ROW_H < 0 || y > h) return;
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  const x = graphX + laneX(line.lane);
  const cy = y + HALF;
  const circle = mk();
  circle.moveTo(x + 5, cy);
  circle.arc(x, cy, 5, 0, TAU);
  ctx.setLineDash(DASH_PATTERN);
  if (line.headRow !== -3) {
    const edge = mk();
    const toY = line.headRow >= 0 ? (line.headRow + off) * ROW_H - vTop + HALF : h + ROW_H;
    segment(edge, { x1: x, y1: cy + 5, x2: x, y2: toY });
    ctx.strokeStyle = palette.lanes[line.color & 7]!;
    ctx.stroke(edge);
  }
  ctx.strokeStyle = palette.fgMuted;
  ctx.stroke(circle);
  ctx.setLineDash(NO_DASH);
}

/**
 * Lanes and nodes, clipped to the graph column (beyond 12 lanes the column is truncated); the clip is set once, in
 * canvas coordinates, and stays valid when `setTransform` changes from chunk to chunk. Then the WIP lines: the other
 * worktrees' first, this worktree's right above the commits.
 */
function drawLanes(f: Frame): void {
  const { ctx, p } = f;
  ctx.save();
  ctx.beginPath();
  ctx.rect(p.graphX, 0, p.graphW, p.h);
  ctx.clip();
  ctx.lineWidth = EDGE_WIDTH;
  ctx.lineCap = 'butt';
  ctx.lineJoin = 'round';
  drawChunks(f);
  p.others.forEach((o, i) => drawWipLine(f, i, o));
  if (p.wip) drawWipLine(f, p.others.length, { lane: p.wipLane, color: p.wipColor, headRow: p.headRow });
  ctx.restore();
}

/** Degraded right edge when the column is truncated: the lanes fade out (destination-out). */
function fadeRightEdge(f: Frame): void {
  const { ctx, p } = f;
  const { graphX, graphW } = p;
  const g = ctx.createLinearGradient(graphX + graphW - FADE_W, 0, graphX + graphW, 0);
  g.addColorStop(0, 'rgba(0,0,0,0)');
  g.addColorStop(1, 'rgba(0,0,0,1)');
  ctx.globalCompositeOperation = 'destination-out';
  ctx.fillStyle = g;
  ctx.fillRect(graphX + graphW - FADE_W, 0, FADE_W, p.h);
}

/** The row is rejected by the filter, or a search has results and did not find it. */
function isFadedRow(p: DrawParams, row: number): boolean {
  const filtered = p.filterActive && p.rows.isUnmatched(row);
  const unfound = p.matchRows !== null && row <= p.matchUpTo && !p.matchRows.has(row);
  return filtered || unfound;
}

/**
 * Rows the filter does not match, and (while a search has results) the rows it did not find: what was drawn on them
 * fades (destination-out), once however many reasons a row has; the backgrounds come after, untouched.
 */
function fadeUnmatchedRows(f: Frame): void {
  const { ctx, p, off } = f;
  const { h, vTop, graphX, graphW } = p;
  ctx.globalCompositeOperation = 'destination-out';
  ctx.fillStyle = `rgba(0, 0, 0, ${FILTER_FADE})`;
  for (let v = p.first; v <= p.last; v++) {
    const y = v * ROW_H - vTop;
    const row = v - off;
    if (y + ROW_H < 0 || y > h || row < 0 || row >= p.rowCount) continue;
    if (isFadedRow(p, row)) ctx.fillRect(graphX, y, graphW, ROW_H);
  }
  ctx.globalCompositeOperation = 'source-over';
}

/** Whether the real row `row` (−1 = WIP) is selected; `r` is its data (`null` for WIP rows and unloaded rows). */
function isRowSelected(p: DrawParams, row: number, r: GraphRow | null): boolean {
  // This worktree's WIP row is the last one of the block (row −1); the other worktrees' rows are never selected.
  if (row < 0) return p.wip && row === -1 && p.wipSelected;
  if (r === null) return false;
  return r.kind === 'stash' ? r.oid === p.stashSelected : p.selected.has(r.oid);
}

/**
 * Backgrounds UNDER the lanes (destination-over): selection, hover. (Search results have no band of their own: they
 * stay in full while the rest fades, above.) Returns the number of rows that have data in the visible area.
 */
function paintBackgrounds(f: Frame): number {
  const { ctx, p, off } = f;
  const { h, w, vTop, palette } = p;
  let drawn = 0;
  for (let v = p.first; v <= p.last; v++) {
    const y = v * ROW_H - vTop;
    if (y + ROW_H < 0 || y > h) continue;
    const row = v - off;
    if (row >= p.rowCount) continue;
    const r = row < 0 ? null : p.rows.row(row);
    if (row < 0 || r !== null) drawn++;
    if (isRowSelected(p, row, r)) {
      ctx.fillStyle = palette.selected;
      ctx.fillRect(0, y, w, ROW_H);
    } else if (p.hoverRow === row) {
      ctx.fillStyle = palette.hover;
      ctx.fillRect(0, y, w, ROW_H);
    }
  }
  return drawn;
}

export function draw(ctx: CanvasRenderingContext2D, p: DrawParams, mk: PathFactory): DrawStats {
  const f: Frame = { ctx, p, mk, off: p.others.length + (p.wip ? 1 : 0) };
  ctx.setTransform(p.dpr, 0, 0, p.dpr, 0, 0);
  ctx.globalCompositeOperation = 'source-over';
  ctx.clearRect(0, 0, p.w, p.h);
  drawLanes(f);
  ctx.setTransform(p.dpr, 0, 0, p.dpr, 0, 0);
  if (p.maxLanes > MAX_LANE_COLS) fadeRightEdge(f);
  if (p.filterActive || p.matchRows !== null) fadeUnmatchedRows(f);
  ctx.globalCompositeOperation = 'destination-over';
  const drawn = paintBackgrounds(f);
  ctx.globalCompositeOperation = 'source-over';
  return { rows: drawn };
}
