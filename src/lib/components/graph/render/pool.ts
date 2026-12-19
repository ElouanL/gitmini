// Pool of DOM rows of the graph: `ceil(height / 28) + 20` `graph-row` elements recycled by `transform: translateY`.
// No node is created or deleted while scrolling: each row carries every element it may ever need (2 mergeable ref
// labels, the "+n" badge, the author avatar, the WIP counters...), alternately hidden by the `hidden` attribute.
// Text is updated through `Text.data` (never `textContent`, which recreates a node). The pool only grows, and only
// when the viewport is enlarged.
import type { LabelLayout, Pill, PillPart } from '../model/labels';
import { t } from '$i18n/index';
import { ROW_H, laneX } from '../model/geometry';

let idSeq = 0;
const SVG_NS = 'http://www.w3.org/2000/svg';
const TAG_PATH = 'M3 12V4h8l10 10-8 8z M7.5 8.5h.01';

export interface RowDesc {
  kind: 'wip' | 'worktree-wip' | 'commit' | 'stash' | 'skeleton';
  /** Real rang (−1 for WIP; `worktree-wip` lines are above it). */
  index: number;
  oid: string;
  stashIndex: number | null;
  summary: string;
  author: string;
  /** Tablets: 0.7 (basket of lans) and initials. */
  avatar: number;
  initials: string;
  date: string;
  sha: string;
  /** Lane colour of the line (local branch labels). */
  color: number;
  labels: LabelLayout | null;
  /** WIP line meters. */
  wip: { unstaged: number; staged: number; conflicts: number } | null;
  /** `worktree-wip` only: the root of the worktree the line stands for. */
  worktree?: string;
  /** Off line HEAD (opacity 0.75 if `graph.dimUnreachable`). */
  dim: boolean;
  /** A filter is in force and this row does not match it (text much lighter; the graph fades on the canvas). */
  filtered?: boolean;
  /** Accessible text of the line. */
  label: string;
  /** Root of a superficial repository (shallow): `⋯` under the node (`graph-shallow-marker`), in the `lane` lane. */
  shallow: boolean;
  lane: number;
}

interface PartEl {
  el: HTMLSpanElement;
  icon: SVGSVGElement;
  text: Text;
  /** Last `fullRef` writes (avoids unnecessary attribute writings). */
  ref: string;
}

export interface PillEl {
  root: HTMLSpanElement;
  parts: [PartEl, PartEl];
  sep: HTMLSpanElement;
}

export interface Slot {
  el: HTMLDivElement;
  /** Message (infobulle: the complete subject when the column truncates it). */
  msgEl: HTMLSpanElement;
  /** Virtual line represented (−1 = free) and revision of written data. */
  vrow: number;
  rev: number;
  selected: boolean;
  /** Oid / current content index (selection, overview, tests). */
  oid: string;
  index: number;
  kind: RowDesc['kind'] | '';
  pills: [PillEl, PillEl];
  overflow: HTMLSpanElement;
  overflowText: Text;
  msg: Text;
  badges: { box: HTMLSpanElement; unstaged: Text; staged: Text; conflict: HTMLSpanElement; conflictText: Text };
  avatar: HTMLSpanElement;
  avatarText: Text;
  author: Text;
  date: Text;
  sha: Text;
  marker: HTMLDivElement;
  shallow: HTMLSpanElement;
}

const setText = (t: Text, s: string): void => {
  if (t.data !== s) t.data = s;
};

function setAttr(el: Element, name: string, value: string): void {
  if (el.getAttribute(name) !== value) el.setAttribute(name, value);
}

function el<K extends keyof HTMLElementTagNameMap>(doc: Document, tag: K, cls: string): HTMLElementTagNameMap[K] {
  const e = doc.createElement(tag);
  e.className = cls;
  return e;
}

function makePart(doc: Document): PartEl {
  const span = el(doc, 'span', 'gr-ref');
  const icon = doc.createElementNS(SVG_NS, 'svg');
  icon.setAttribute('viewBox', '0 0 24 24');
  icon.setAttribute('class', 'gr-ref-icon');
  icon.setAttribute('aria-hidden', 'true');
  const path = doc.createElementNS(SVG_NS, 'path');
  path.setAttribute('d', TAG_PATH);
  icon.appendChild(path);
  const text = doc.createTextNode('');
  span.append(icon, text);
  span.hidden = true;
  return { el: span, icon, text, ref: '' };
}

export function makePill(doc: Document): PillEl {
  const root = el(doc, 'span', 'gr-pill');
  const a = makePart(doc);
  const sep = el(doc, 'span', 'gr-pill-sep');
  sep.textContent = '⇅'; // created once: creating the pool is not a scroll mutation
  sep.hidden = true;
  const b = makePart(doc);
  root.append(a.el, sep, b.el);
  root.hidden = true;
  return { root, parts: [a, b], sep };
}

interface RefsCell {
  cell: HTMLDivElement;
  pills: [PillEl, PillEl];
  overflow: HTMLSpanElement;
  overflowText: Text;
}

function makeRefsCell(doc: Document): RefsCell {
  const cell = el(doc, 'div', 'gr-c gr-c-refs');
  const pills: [PillEl, PillEl] = [makePill(doc), makePill(doc)];
  const overflow = el(doc, 'span', 'gr-overflow');
  overflow.setAttribute('data-testid', 'graph-ref-overflow');
  const overflowText = doc.createTextNode('');
  overflow.appendChild(overflowText);
  overflow.hidden = true;
  cell.append(pills[0].root, pills[1].root, overflow);
  return { cell, pills, overflow, overflowText };
}

interface MsgCell {
  cell: HTMLDivElement;
  span: HTMLSpanElement;
  msg: Text;
  badges: Slot['badges'];
}

function makeMsgCell(doc: Document): MsgCell {
  const cell = el(doc, 'div', 'gr-c gr-c-msg');
  const span = el(doc, 'span', 'gr-msg');
  const msg = doc.createTextNode('');
  span.appendChild(msg);
  const box = el(doc, 'span', 'gr-badges');
  const unstaged = el(doc, 'span', 'gr-badge');
  const unstagedText = doc.createTextNode('');
  unstaged.appendChild(unstagedText);
  const staged = el(doc, 'span', 'gr-badge');
  const stagedText = doc.createTextNode('');
  staged.appendChild(stagedText);
  const conflict = el(doc, 'span', 'gr-badge gr-badge-danger');
  const conflictText = doc.createTextNode('');
  conflict.appendChild(conflictText);
  conflict.hidden = true;
  box.append(unstaged, staged, conflict);
  box.hidden = true;
  cell.append(span, box);
  return { cell, span, msg, badges: { box, unstaged: unstagedText, staged: stagedText, conflict, conflictText } };
}

interface AuthorCell {
  cell: HTMLDivElement;
  avatar: HTMLSpanElement;
  avatarText: Text;
  author: Text;
}

function makeAuthorCell(doc: Document): AuthorCell {
  const cell = el(doc, 'div', 'gr-c gr-c-author');
  const avatar = el(doc, 'span', 'gr-avatar');
  const avatarText = doc.createTextNode('');
  avatar.appendChild(avatarText);
  const authorSpan = el(doc, 'span', 'gr-author');
  const author = doc.createTextNode('');
  authorSpan.appendChild(author);
  cell.append(avatar, authorSpan);
  return { cell, avatar, avatarText, author };
}

/** A cell holding a single text node (date, sha). */
function makeTextCell(doc: Document, cls: string): { cell: HTMLDivElement; text: Text } {
  const cell = el(doc, 'div', cls);
  const text = doc.createTextNode('');
  cell.appendChild(text);
  return { cell, text };
}

function createSlot(doc: Document): Slot {
  const row = el(doc, 'div', 'gr-row');
  row.setAttribute('role', 'option');
  row.id = `gr-row-${idSeq++}`; // target of aria-activedescendant (focus remains on viewport)
  row.hidden = true;

  const refs = makeRefsCell(doc);
  const lanes = el(doc, 'div', 'gr-c gr-c-graph');
  const shallow = el(doc, 'span', 'gr-shallow');
  shallow.textContent = '⋯';
  shallow.hidden = true;
  lanes.appendChild(shallow);
  const msgCell = makeMsgCell(doc);
  const authorCell = makeAuthorCell(doc);
  const dateCell = makeTextCell(doc, 'gr-c gr-c-date');
  const shaCell = makeTextCell(doc, 'gr-c gr-c-sha');

  // Covers the WIP / stash row: carries `graph-wip-row` / `graph-stash-row` (04) and receives the clicks.
  const marker = el(doc, 'div', 'gr-marker');
  marker.hidden = true;

  row.append(refs.cell, lanes, msgCell.cell, authorCell.cell, dateCell.cell, shaCell.cell, marker);
  return {
    el: row, msgEl: msgCell.span, vrow: -1, rev: -1, selected: false, oid: '', index: -2, kind: '',
    pills: refs.pills, overflow: refs.overflow, overflowText: refs.overflowText,
    msg: msgCell.msg, badges: msgCell.badges,
    avatar: authorCell.avatar, avatarText: authorCell.avatarText, author: authorCell.author,
    date: dateCell.text, sha: shaCell.text, marker, shallow,
  };
}

function bindPart(part: PartEl, p: PillPart | null, color: number): void {
  if (!p) {
    part.el.hidden = true;
    if (part.ref !== '') {
      part.el.removeAttribute('data-testid');
      part.ref = '';
    }
    return;
  }
  part.el.hidden = false;
  if (part.ref !== p.ref) {
    part.ref = p.ref;
    setAttr(part.el, 'data-testid', 'graph-ref-label');
    setAttr(part.el, 'data-ref', p.ref);
  }
  setAttr(part.el, 'data-ref-kind', p.kind);
  setAttr(part.el, 'data-color', String(color));
  setAttr(part.el, 'data-head', p.isHead ? 'true' : 'false');
  // `data-drag-source` replaces the HTML5 `draggable` attribute (spec 04): that one would trigger the native Drag and
  // Drop API, which cancels Pointer Events and which WebDriver does not drive. See dnd-controller.ts.
  setAttr(part.el, 'data-drag-source', p.branch ? 'true' : 'false');
  part.icon.style.display = p.kind === 'tag' ? '' : 'none';
  setText(part.text, p.text);
}

export function bindPill(pill: PillEl, p: Pill | null, color: number): void {
  if (!p) {
    pill.root.hidden = true;
    bindPart(pill.parts[0], null, color);
    bindPart(pill.parts[1], null, color);
    return;
  }
  pill.root.hidden = false;
  setAttr(pill.root, 'data-merged', p.merged ? 'true' : 'false');
  setAttr(pill.root, 'data-head', p.isHead ? 'true' : 'false');
  bindPart(pill.parts[0], p.parts[0] ?? null, color);
  pill.sep.hidden = !p.merged;
  bindPart(pill.parts[1], p.merged ? (p.parts[1] ?? null) : null, color);
}

/** The WIP / stash marker covering the row: which `data-*` attributes it carries depends on the kind of row. */
function bindMarker(m: HTMLDivElement, d: RowDesc): void {
  if (d.kind === 'wip') {
    m.hidden = false;
    setAttr(m, 'data-testid', 'graph-wip-row');
    setAttr(m, 'data-kind', 'wip');
    m.removeAttribute('data-stash-index');
    m.removeAttribute('data-oid');
    m.removeAttribute('data-worktree');
  } else if (d.kind === 'worktree-wip') {
    m.hidden = false;
    setAttr(m, 'data-testid', 'graph-worktree-wip-row');
    setAttr(m, 'data-kind', 'worktree-wip');
    setAttr(m, 'data-worktree', d.worktree ?? '');
    m.removeAttribute('data-stash-index');
    m.removeAttribute('data-oid');
  } else if (d.kind === 'stash') {
    m.hidden = false;
    setAttr(m, 'data-testid', 'graph-stash-row');
    setAttr(m, 'data-stash-index', String(d.stashIndex ?? 0));
    setAttr(m, 'data-oid', d.oid);
    m.removeAttribute('data-kind');
    m.removeAttribute('data-worktree');
  } else {
    m.hidden = true;
    m.removeAttribute('data-testid');
    m.removeAttribute('data-stash-index');
    m.removeAttribute('data-oid');
    m.removeAttribute('data-kind');
    m.removeAttribute('data-worktree');
  }
}

/** The ref labels (two pills) and the "+n" badge for those that do not fit. */
function bindLabels(s: Slot, d: RowDesc): void {
  const color = d.color & 7;
  const l = d.labels;
  bindPill(s.pills[0], l?.shown[0] ?? null, color);
  bindPill(s.pills[1], l?.shown[1] ?? null, color);
  if (!l || l.hidden <= 0) {
    s.overflow.hidden = true;
    return;
  }
  s.overflow.hidden = false;
  setText(s.overflowText, `+${l.hidden}`);
  // No native tooltip: the list opens over the row (render/ref-stack.ts); every label name stays available to readers.
  setAttr(s.overflow, 'aria-label', t('graph.refs.more', { n: l.hidden, list: l.tooltip.split('\n').join(', ') }));
}

/** Root of a shallow repository: the `⋯` marker under the node. */
function bindShallow(s: Slot, d: RowDesc): void {
  if (!d.shallow) {
    s.shallow.hidden = true;
    s.shallow.removeAttribute('data-testid');
    return;
  }
  s.shallow.hidden = false;
  setAttr(s.shallow, 'data-testid', 'graph-shallow-marker');
  setAttr(s.shallow, 'data-oid', d.oid);
  s.shallow.style.left = `${laneX(d.lane) - 4}px`;
}

/** WIP counters (`d.wip`), hidden for any other row. */
function bindBadges(s: Slot, wip: RowDesc['wip']): void {
  if (!wip) {
    s.badges.box.hidden = true;
    return;
  }
  s.badges.box.hidden = false;
  setText(s.badges.unstaged, `✎ ${wip.unstaged}`);
  setText(s.badges.staged, `+ ${wip.staged}`);
  s.badges.conflict.hidden = wip.conflicts === 0;
  setText(s.badges.conflictText, wip.conflicts > 0 ? t('graph.wip.conflicts', { n: wip.conflicts }) : '');
}

/** Writes the content of a row (except its position and its selection status). */
export function bindRow(s: Slot, d: RowDesc): void {
  const row = s.el;
  row.hidden = false;
  s.kind = d.kind;
  s.oid = d.oid;
  s.index = d.index;
  setAttr(row, 'data-testid', 'graph-row');
  setAttr(row, 'data-index', String(d.index));
  setAttr(row, 'data-oid', d.oid);
  if (d.worktree !== undefined) setAttr(row, 'data-worktree', d.worktree);
  else row.removeAttribute('data-worktree');
  setAttr(row, 'data-kind', d.kind === 'skeleton' ? 'commit' : d.kind);
  setAttr(row, 'data-loaded', d.kind === 'skeleton' ? 'false' : 'true');
  setAttr(row, 'data-dim', d.dim ? 'true' : 'false');
  setAttr(row, 'data-filtered', d.filtered ? 'true' : 'false');
  setAttr(row, 'aria-label', d.label);
  bindMarker(s.marker, d);
  bindLabels(s, d);
  bindShallow(s, d);

  // Text columns.
  setText(s.msg, d.summary);
  setAttr(s.msgEl, 'title', d.summary);
  bindBadges(s, d.wip);
  setText(s.author, d.author);
  s.avatar.hidden = d.author === '';
  setText(s.avatarText, d.initials);
  setAttr(s.avatar, 'data-color', String(d.avatar));
  setText(s.date, d.date);
  setText(s.sha, d.sha);
}

/** Release the line (no data to display): hidden, no more test ID (pool keeps its knots). */
export function clearRow(s: Slot): void {
  s.el.hidden = true;
  s.el.removeAttribute('data-testid');
  s.kind = '';
  s.oid = '';
  s.index = -2;
  s.el.removeAttribute('data-worktree');
  s.marker.removeAttribute('data-testid');
  s.shallow.removeAttribute('data-testid');
  s.shallow.hidden = true;
  for (const pill of s.pills) {
    for (const part of pill.parts) part.el.removeAttribute('data-testid');
  }
  s.overflow.hidden = true;
  for (const pill of s.pills) pill.parts.forEach((p) => (p.ref = ''));
}

export function setSelected(s: Slot, selected: boolean): void {
  s.selected = selected;
  setAttr(s.el, 'data-selected', selected ? 'true' : 'false');
  setAttr(s.el, 'aria-selected', selected ? 'true' : 'false');
}

export function place(s: Slot, vrow: number): void {
  s.vrow = vrow;
  s.el.style.transform = `translateY(${vrow * ROW_H}px)`;
}

export class RowPool {
  readonly slots: Slot[] = [];
  readonly #doc: Document;
  readonly #host: HTMLElement;

  constructor(host: HTMLElement) {
    this.#host = host;
    this.#doc = host.ownerDocument;
  }

  get size(): number {
    return this.slots.length;
  }

  /** Expands the pool to `n` locations (viewport resize only: never during scrolling). */
  grow(n: number): boolean {
    if (n <= this.slots.length) return false;
    const frag = this.#doc.createDocumentFragment();
    while (this.slots.length < n) {
      const s = createSlot(this.#doc);
      this.slots.push(s);
      frag.appendChild(s.el);
    }
    this.#host.appendChild(frag);
    return true;
  }

  /** Location of the `vrow` virtual line (`vrow mod taille` bijection). */
  slotFor(vrow: number): Slot {
    return this.slots[vrow % this.slots.length]!;
  }
}
